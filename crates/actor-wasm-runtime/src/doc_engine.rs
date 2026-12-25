//! Pure-Rust, zero-dependency, `#[forbid(unsafe_code)]` Document, Markdown,
//! Reader, and Structured Editor engine executing inside WASM linear memory.
//!
//! Provides exact Wodget wire parity for:
//! - Canonical WireDocument codec (`decode_wire`) + SHA-256 digesting
//! - Bounded Markdown / Plain parser (`document_parse`) & exporter (`document_export`)
//! - Document outline extraction (`document_outline`) & Unicode scalar range
//!   validation / text slicing (`document_range_valid`, `reader_prepare`, `reader_range_text`)
//! - Actor-scoped document & `doc_text` handle retention (`$doc_handle`)
//! - Full persistent structured document editor (`document_editor`, `editor_command`,
//!   `editor_state`), including block/inline/table/task commands, undo/redo history,
//!   caret pending marks, echo/ownership session receipts, and request deduplication.

use crate::value::{FlatMap, FlatSet, IndexedMap, IndexedSet, Value, parse_json, push_u64};
use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

// ---- Bounded Limits (matching Wodget defaults) ----
pub const DOC_NODES: usize = 10_000;
pub const DOC_DEPTH: usize = 32;
pub const DOC_TEXT_BYTES: usize = 400_000;
pub const DOC_WIRE_BYTES: usize = 4_194_304;
pub const DOC_SOURCE_BYTES: usize = 1_048_576;
pub const DOC_MEDIA: usize = 1_000;
pub const DOC_TABLES: usize = 32;
pub const DOC_ROWS: usize = 100;
pub const DOC_COLUMNS: usize = 32;
pub const DOC_KEY_BYTES: usize = 128;
pub const DOC_LABEL_BYTES: usize = 512;
pub const DOC_LINK_BYTES: usize = 4_096;
pub const DOC_LANG_BYTES: usize = 32;
pub const DOC_NODE_ID_BYTES: usize = 64;
pub const DOC_ORDERED_START: u64 = 1_000_000;
pub const DOC_WARNINGS: usize = 64;
pub const DOC_QUOTE_DEPTH: usize = 30;
pub const DOC_LIST_DEPTH: usize = 28;
pub const DOC_TABLE_DEPTH: usize = 27;
pub const READER_REVISION_BYTES: usize = 128;
pub const TEXT_BYTES_LIMIT: usize = 4_096;
pub const LIST_ITEMS_LIMIT: usize = 1_000;
pub const EDITOR_ID_BYTES: usize = 128;
pub const EDITOR_RECEIPTS: usize = 256;
pub const EDITOR_HISTORY_ENTRIES: usize = 100;
pub const EDITOR_HISTORY_BYTES: usize = 8_388_608;
pub const EDITOR_DEDUP_ENTRIES: usize = 256;
pub const DOC_MAX_RETAINED_HANDLES: usize = 1_024;

const MARK_ORDER: [&str; 5] = ["strong", "emphasis", "strike", "code", "link"];

// ============================================================================
// Pure-Rust FIPS 180-4 SHA-256 (zero external deps, zero unsafe)
// ============================================================================

pub fn sha256_bytes(data: &[u8]) -> [u8; 32] {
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
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let pad_len = (data.len() + 9).div_ceil(64) * 64;
    let mut msg = Vec::with_capacity(pad_len);
    msg.extend_from_slice(data);
    msg.push(0x80);
    msg.resize(pad_len - 8, 0);
    msg.extend_from_slice(&bit_len.to_be_bytes());

    let mut w = [0u32; 64];
    let (chunks, _) = msg.as_chunks::<64>();
    for chunk in chunks {
        for (i, word) in w[..16].iter_mut().enumerate() {
            let b = &chunk[i * 4..i * 4 + 4];
            *word = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

pub fn sha256_hex(data: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = sha256_bytes(data);
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

// ============================================================================
// Errors & Link Admission Policy
// ============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocError {
    InvalidInput,
    LimitExceeded,
    LinkRejected,
    Selection,
    UnsupportedContext,
    ReadOnly,
}

impl DocError {
    pub fn rejection_reason(self) -> &'static str {
        match self {
            Self::LimitExceeded => "limit",
            Self::UnsupportedContext => "unsupported_context",
            Self::ReadOnly => "readonly",
            Self::Selection | Self::InvalidInput | Self::LinkRejected => "schema",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RouteRuleSpec {
    pub tag: String,
    pub path: String,
    pub query: Vec<(String, String)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LinkPolicy {
    pub external_hosts: Vec<String>,
    pub routes: Vec<RouteRuleSpec>,
    pub base_path: String,
}

impl LinkPolicy {
    pub fn from_value(v: Option<&Value>) -> Self {
        let Some(v) = v else {
            return Self::default();
        };
        let mut policy = Self::default();
        if let Some(hosts) = v.get_field("external_hosts").and_then(Value::as_list) {
            for h in hosts {
                if let Some(s) = h.as_str() {
                    let trimmed = s.trim().to_ascii_lowercase();
                    if !trimmed.is_empty() && !policy.external_hosts.contains(&trimmed) {
                        policy.external_hosts.push(trimmed);
                    }
                }
            }
        }
        if let Some(bp) = v.get_field("base_path").and_then(Value::as_str) {
            policy.base_path = bp.to_owned();
        }
        if let Some(routes) = v.get_field("routes").and_then(Value::as_list) {
            for r in routes {
                let Some(tag) = r.get_field("tag").and_then(Value::as_str) else {
                    continue;
                };
                let Some(path) = r.get_field("path").and_then(Value::as_str) else {
                    continue;
                };
                let mut query = Vec::new();
                if let Some(Value::Record(qf)) = r.get_field("query") {
                    for (qk, qv) in qf.iter() {
                        if let Some(field) = qv.as_str() {
                            query.push((qk.clone(), field.to_owned()));
                        }
                    }
                }
                policy.routes.push(RouteRuleSpec {
                    tag: tag.to_owned(),
                    path: path.to_owned(),
                    query,
                });
            }
        }
        policy
    }

    pub fn allows_external(&self, href: &str) -> bool {
        if self.external_hosts.is_empty() || href.len() > DOC_LINK_BYTES {
            return false;
        }
        let Some(rest) = href.strip_prefix("https://") else {
            return false;
        };
        if rest.is_empty()
            || href
                .bytes()
                .any(|b| b <= 0x20 || b == 0x7f || b == b'\\' || b == b'<' || b == b'>')
        {
            return false;
        }
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        if authority.is_empty() || authority.contains('@') {
            return false;
        }
        let host = authority
            .split(':')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        !host.is_empty() && self.external_hosts.iter().any(|allowed| allowed == &host)
    }

    pub fn allows_route(&self, name: &str, params: &FlatMap<String, String>) -> bool {
        self.route_href(name, params).is_some()
    }

    pub fn route_href(&self, name: &str, params: &FlatMap<String, String>) -> Option<String> {
        let spec = self.routes.iter().find(|r| r.tag == name)?;
        let mut known = FlatSet::new();
        let mut path = String::new();
        if spec.path == "/" {
            path.push('/');
        } else {
            for seg in spec.path.trim_start_matches('/').split('/') {
                path.push('/');
                if let Some(field) = seg.strip_prefix(':') {
                    known.insert(field.to_owned());
                    let val = params.get(field)?;
                    if val.is_empty() || val == "." || val == ".." || val.contains('/') {
                        return None;
                    }
                    path.push_str(&percent_encode_component(val));
                } else {
                    path.push_str(seg);
                }
            }
        }
        let mut qparts = Vec::new();
        for (qk, field) in &spec.query {
            known.insert(field.clone());
            if let Some(val) = params.get(field.as_str()) {
                qparts.push(format!(
                    "{}={}",
                    percent_encode_component(qk),
                    percent_encode_component(val)
                ));
            }
        }
        for k in params.keys() {
            if !known.contains(k.as_str()) {
                return None;
            }
        }
        let trim_base = self.base_path.trim_end_matches('/');
        let mut out = String::new();
        out.push_str(trim_base);
        out.push_str(&path);
        if !qparts.is_empty() {
            out.push('?');
            out.push_str(&qparts.join("&"));
        }
        (out.len() <= DOC_LINK_BYTES).then_some(out)
    }

    pub fn route_target(&self, href: &str) -> Option<(String, FlatMap<String, String>)> {
        if self.routes.is_empty() || !href.starts_with('/') {
            return None;
        }
        let trim_base = self.base_path.trim_end_matches('/');
        let rel = if !trim_base.is_empty() {
            href.strip_prefix(trim_base)?
        } else {
            href
        };
        let (path_part, query_part) = rel.split_once('?').unwrap_or((rel, ""));
        let segs: Vec<&str> = if path_part == "/" {
            Vec::new()
        } else {
            path_part.trim_start_matches('/').split('/').collect()
        };
        let mut qmap: FlatMap<String, String> = FlatMap::new();
        if !query_part.is_empty() {
            for pair in query_part.split('&') {
                if let Some((k, v)) = pair.split_once('=') {
                    qmap.insert(percent_decode(k)?, percent_decode(v)?);
                }
            }
        }
        for spec in &self.routes {
            let spec_segs: Vec<&str> = if spec.path == "/" {
                Vec::new()
            } else {
                spec.path.trim_start_matches('/').split('/').collect()
            };
            if spec_segs.len() != segs.len() {
                continue;
            }
            let mut params = FlatMap::new();
            let mut matched = true;
            for (s, actual) in spec_segs.iter().zip(segs.iter()) {
                if let Some(field) = s.strip_prefix(':') {
                    let decoded = match percent_decode(actual) {
                        Some(v) if !v.is_empty() => v,
                        _ => {
                            matched = false;
                            break;
                        }
                    };
                    params.insert(field.to_owned(), decoded);
                } else if *s != *actual {
                    matched = false;
                    break;
                }
            }
            if !matched {
                continue;
            }
            for (qk, field) in &spec.query {
                if let Some(val) = qmap.get(qk.as_str()) {
                    params.insert(field.clone(), val.clone());
                }
            }
            if self.route_href(&spec.tag, &params).as_deref() == Some(href) {
                return Some((spec.tag.clone(), params));
            }
        }
        None
    }
}

fn percent_encode_component(s: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
    }
    out
}

fn percent_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = (bytes[i + 1] as char).to_digit(16)?;
            let lo = (bytes[i + 2] as char).to_digit(16)?;
            out.push(((hi << 4) | lo) as u8);
            i += 3;
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

// ============================================================================
// Canonical WireDocument Codec
// ============================================================================

#[derive(Clone, Debug)]
pub struct WireDoc {
    pub canonical: String,
    pub normalized: Value,
    pub digest: [u8; 32],
    pub digest_hex: String,
    pub node_count: usize,
    pub accounting_bytes: usize,
}

impl WireDoc {
    pub fn from_editor(normalized: Value, units: usize) -> Result<Self, DocError> {
        let node_count = normalized
            .get_field("nodes")
            .and_then(Value::as_list)
            .ok_or(DocError::InvalidInput)?
            .len();
        let canonical = normalized.to_json_string();
        if node_count > DOC_NODES || canonical.len() > DOC_WIRE_BYTES {
            return Err(DocError::LimitExceeded);
        }
        let accounting_bytes = canonical
            .len()
            .max(4 * units + 256 * node_count + 64 * node_count.saturating_sub(1));
        let digest = sha256_bytes(canonical.as_bytes());
        let digest_hex = sha256_hex(canonical.as_bytes());
        Ok(Self {
            canonical,
            normalized,
            digest,
            digest_hex,
            node_count,
            accounting_bytes,
        })
    }
}

fn is_block_kind(kind: &str) -> bool {
    matches!(
        kind,
        "paragraph"
            | "heading"
            | "blockquote"
            | "bullet_list"
            | "ordered_list"
            | "task_list"
            | "code_block"
            | "horizontal_rule"
            | "table"
    )
}

pub fn child_allowed(parent: &str, child: &str) -> bool {
    match parent {
        "document" | "blockquote" | "list_item" | "task_item" => is_block_kind(child),
        "paragraph" | "heading" => matches!(child, "text" | "hard_break" | "image" | "reference"),
        "bullet_list" | "ordered_list" => child == "list_item",
        "task_list" => child == "task_item",
        "table" => child == "table_row",
        "table_row" => child == "table_cell",
        "table_cell" => child == "paragraph",
        _ => false,
    }
}

fn is_container_kind(kind: &str) -> bool {
    matches!(
        kind,
        "document"
            | "paragraph"
            | "heading"
            | "blockquote"
            | "bullet_list"
            | "ordered_list"
            | "task_list"
            | "list_item"
            | "task_item"
            | "table"
            | "table_row"
            | "table_cell"
    )
}

fn check_exact_fields(v: &Value, names: &[&str]) -> Result<(), DocError> {
    let Value::Record(fields) = v else {
        return Err(DocError::InvalidInput);
    };
    if fields.len() != names.len() {
        return Err(DocError::InvalidInput);
    }
    for name in names {
        if !fields.iter().any(|(k, _)| k == name) {
            return Err(DocError::InvalidInput);
        }
    }
    Ok(())
}

fn read_bounded_str(v: &Value, max: usize, nonempty: bool) -> Result<String, DocError> {
    let s = v.as_str().ok_or(DocError::InvalidInput)?;
    if nonempty && s.is_empty() {
        return Err(DocError::InvalidInput);
    }
    if s.len() > max {
        return Err(DocError::LimitExceeded);
    }
    Ok(s.to_owned())
}

fn read_pos_int(v: &Value, max: u64) -> Result<u64, DocError> {
    let n = v.as_num().ok_or(DocError::InvalidInput)?;
    if !n.is_finite() || n.fract() != 0.0 || n < 1.0 || n > max as f64 {
        return Err(DocError::InvalidInput);
    }
    Ok(n as u64)
}

#[derive(Default)]
struct WireBudget {
    bytes: usize,
    utf16: usize,
    media: usize,
    tables: usize,
}

impl WireBudget {
    fn text(&mut self, v: &Value, max: usize, nonempty: bool) -> Result<String, DocError> {
        let s = read_bounded_str(v, max, nonempty)?;
        self.bytes += s.len();
        self.utf16 += s.encode_utf16().count();
        if self.bytes > DOC_TEXT_BYTES {
            return Err(DocError::LimitExceeded);
        }
        Ok(s)
    }
}

struct WireNodeRaw {
    id: String,
    kind: String,
    payload: Value,
    children: Vec<String>,
}

fn validate_link(
    v: &mut Value,
    policy: &LinkPolicy,
    budget: &mut WireBudget,
    enforce_policy: bool,
) -> Result<(), DocError> {
    check_exact_fields(v, &["tag", "value"])?;
    let tag = v
        .get_field("tag")
        .and_then(Value::as_str)
        .ok_or(DocError::InvalidInput)?
        .to_owned();
    let val = v.get_field("value").ok_or(DocError::InvalidInput)?.clone();
    match tag.as_str() {
        "Route" => {
            check_exact_fields(&val, &["name", "parameters"])?;
            let name = budget.text(
                val.get_field("name").ok_or(DocError::InvalidInput)?,
                DOC_KEY_BYTES,
                true,
            )?;
            let params_list = val
                .get_field("parameters")
                .and_then(Value::as_list)
                .ok_or(DocError::InvalidInput)?;
            let mut sorted: FlatMap<String, String> = FlatMap::new();
            for p in params_list {
                check_exact_fields(p, &["name", "value"])?;
                let pn = budget.text(
                    p.get_field("name").ok_or(DocError::InvalidInput)?,
                    DOC_KEY_BYTES,
                    true,
                )?;
                let pv = budget.text(
                    p.get_field("value").ok_or(DocError::InvalidInput)?,
                    DOC_LINK_BYTES,
                    false,
                )?;
                if sorted.insert(pn, pv).is_some() {
                    return Err(DocError::InvalidInput);
                }
            }
            if enforce_policy && !policy.allows_route(&name, &sorted) {
                return Err(DocError::LinkRejected);
            }
            let normalized_params: Vec<Value> = sorted
                .into_iter()
                .map(|(k, pv)| {
                    Value::record(vec![
                        ("name".to_owned(), Value::Text(k)),
                        ("value".to_owned(), Value::Text(pv)),
                    ])
                })
                .collect();
            let next_val = Value::record(vec![
                ("name".to_owned(), Value::Text(name)),
                ("parameters".to_owned(), Value::list(normalized_params)),
            ]);
            v.set_field("value", next_val);
            Ok(())
        }
        "External" => {
            check_exact_fields(&val, &["href"])?;
            let href = budget.text(
                val.get_field("href").ok_or(DocError::InvalidInput)?,
                DOC_LINK_BYTES,
                true,
            )?;
            if enforce_policy && !policy.allows_external(&href) {
                return Err(DocError::LinkRejected);
            }
            Ok(())
        }
        _ => Err(DocError::InvalidInput),
    }
}

fn decode_wire_node(
    v: &Value,
    policy: &LinkPolicy,
    budget: &mut WireBudget,
    enforce_policy: bool,
) -> Result<WireNodeRaw, DocError> {
    check_exact_fields(v, &["id", "content"])?;
    let id = read_bounded_str(
        v.get_field("id").ok_or(DocError::InvalidInput)?,
        DOC_NODE_ID_BYTES,
        true,
    )?;
    let content = v.get_field("content").ok_or(DocError::InvalidInput)?;
    check_exact_fields(content, &["tag", "value"])?;
    let kind = read_bounded_str(
        content.get_field("tag").ok_or(DocError::InvalidInput)?,
        32,
        true,
    )?;
    let mut p = content
        .get_field("value")
        .ok_or(DocError::InvalidInput)?
        .clone();
    let mut children = Vec::new();
    match kind.as_str() {
        "document" | "paragraph" | "blockquote" | "bullet_list" | "task_list" | "list_item"
        | "table" | "table_row" | "heading" | "ordered_list" | "task_item" | "table_cell" => {
            match kind.as_str() {
                "heading" => {
                    check_exact_fields(&p, &["children", "level"])?;
                    let lvl = read_pos_int(p.get_field("level").ok_or(DocError::InvalidInput)?, 6)?;
                    p.set_field("level", Value::Num(lvl as f64));
                }
                "ordered_list" => {
                    check_exact_fields(&p, &["children", "start"])?;
                    let st = read_pos_int(
                        p.get_field("start").ok_or(DocError::InvalidInput)?,
                        DOC_ORDERED_START,
                    )?;
                    p.set_field("start", Value::Num(st as f64));
                }
                "task_item" => {
                    check_exact_fields(&p, &["children", "checked"])?;
                    if p.get_field("checked").and_then(Value::as_bool).is_none() {
                        return Err(DocError::InvalidInput);
                    }
                }
                "table_cell" => {
                    check_exact_fields(&p, &["children", "header"])?;
                    if p.get_field("header").and_then(Value::as_bool).is_none() {
                        return Err(DocError::InvalidInput);
                    }
                }
                _ => check_exact_fields(&p, &["children"])?,
            }
            let ch_list = p
                .get_field("children")
                .and_then(Value::as_list)
                .ok_or(DocError::InvalidInput)?;
            for ch in ch_list {
                children.push(read_bounded_str(ch, DOC_NODE_ID_BYTES, true)?);
            }
            if children.is_empty()
                && !matches!(
                    kind.as_str(),
                    "document" | "paragraph" | "heading" | "blockquote"
                )
            {
                return Err(DocError::InvalidInput);
            }
            if kind == "table" {
                budget.tables += 1;
                if budget.tables > DOC_TABLES || children.len() > DOC_ROWS {
                    return Err(DocError::LimitExceeded);
                }
            }
            if kind == "table_row" && children.len() > DOC_COLUMNS {
                return Err(DocError::LimitExceeded);
            }
        }
        "code_block" => {
            check_exact_fields(&p, &["text", "language"])?;
            budget.text(
                p.get_field("text").ok_or(DocError::InvalidInput)?,
                DOC_TEXT_BYTES,
                false,
            )?;
            let lang = p.get_field("language").ok_or(DocError::InvalidInput)?;
            if !lang.is_null() {
                budget.text(lang, DOC_LANG_BYTES, false)?;
            }
        }
        "text" => {
            check_exact_fields(&p, &["text", "marks"])?;
            budget.text(
                p.get_field("text").ok_or(DocError::InvalidInput)?,
                DOC_TEXT_BYTES,
                false,
            )?;
            let mut marks = p
                .get_field("marks")
                .and_then(Value::as_list)
                .ok_or(DocError::InvalidInput)?
                .to_vec();
            if marks.len() > 5 {
                return Err(DocError::LimitExceeded);
            }
            let mut seen = FlatSet::new();
            for mark in &mut marks {
                check_exact_fields(mark, &["tag", "value"])?;
                let mtag = read_bounded_str(
                    mark.get_field("tag").ok_or(DocError::InvalidInput)?,
                    16,
                    true,
                )?;
                if !MARK_ORDER.contains(&mtag.as_str()) || !seen.insert(mtag.clone()) {
                    return Err(DocError::InvalidInput);
                }
                if mtag == "link" {
                    let mut lv = mark
                        .get_field("value")
                        .ok_or(DocError::InvalidInput)?
                        .clone();
                    validate_link(&mut lv, policy, budget, enforce_policy)?;
                    mark.set_field("value", lv);
                } else if !mark
                    .get_field("value")
                    .ok_or(DocError::InvalidInput)?
                    .is_null()
                {
                    return Err(DocError::InvalidInput);
                }
            }
            marks.sort_by_key(|m| {
                let t = m.get_field("tag").and_then(Value::as_str).unwrap_or("");
                MARK_ORDER.iter().position(|&k| k == t).unwrap_or(5)
            });
            p.set_field("marks", Value::list(marks));
        }
        "image" => {
            check_exact_fields(&p, &["resource_key", "alt", "caption"])?;
            budget.text(
                p.get_field("resource_key").ok_or(DocError::InvalidInput)?,
                DOC_KEY_BYTES,
                false,
            )?;
            budget.text(
                p.get_field("alt").ok_or(DocError::InvalidInput)?,
                DOC_TEXT_BYTES,
                false,
            )?;
            let cap = p.get_field("caption").ok_or(DocError::InvalidInput)?;
            if !cap.is_null() {
                budget.text(cap, DOC_TEXT_BYTES, false)?;
            }
            budget.media += 1;
        }
        "reference" => {
            check_exact_fields(&p, &["reference_key", "label"])?;
            budget.text(
                p.get_field("reference_key").ok_or(DocError::InvalidInput)?,
                DOC_KEY_BYTES,
                false,
            )?;
            budget.text(
                p.get_field("label").ok_or(DocError::InvalidInput)?,
                DOC_LABEL_BYTES,
                false,
            )?;
            budget.media += 1;
        }
        "hard_break" | "horizontal_rule" => {
            if !p.is_null() {
                return Err(DocError::InvalidInput);
            }
        }
        _ => return Err(DocError::InvalidInput),
    }
    if budget.media > DOC_MEDIA {
        return Err(DocError::LimitExceeded);
    }
    Ok(WireNodeRaw {
        id,
        kind,
        payload: p,
        children,
    })
}

pub fn decode_wire_value(
    v: &Value,
    policy: &LinkPolicy,
    enforce_policy: bool,
) -> Result<WireDoc, DocError> {
    check_exact_fields(v, &["version", "root", "nodes"])?;
    read_pos_int(v.get_field("version").ok_or(DocError::InvalidInput)?, 1)?;
    let root = read_bounded_str(
        v.get_field("root").ok_or(DocError::InvalidInput)?,
        DOC_NODE_ID_BYTES,
        true,
    )?;
    let input = v
        .get_field("nodes")
        .and_then(Value::as_list)
        .ok_or(DocError::InvalidInput)?;
    if input.is_empty() {
        return Err(DocError::InvalidInput);
    }
    if input.len() > DOC_NODES {
        return Err(DocError::LimitExceeded);
    }
    let mut budget = WireBudget::default();
    let mut nodes = Vec::with_capacity(input.len());
    for item in input {
        nodes.push(decode_wire_node(item, policy, &mut budget, enforce_policy)?);
    }
    let mut index: BTreeMap<String, usize> = BTreeMap::new();
    for (i, n) in nodes.iter().enumerate() {
        if index.insert(n.id.clone(), i).is_some() {
            return Err(DocError::InvalidInput);
        }
    }
    let root_index = *index.get(root.as_str()).ok_or(DocError::InvalidInput)?;
    if nodes[root_index].kind != "document" {
        return Err(DocError::InvalidInput);
    }
    let mut parents = vec![0usize; nodes.len()];
    for n in &nodes {
        for c in &n.children {
            let i = *index.get(c.as_str()).ok_or(DocError::InvalidInput)?;
            if !child_allowed(&n.kind, &nodes[i].kind) {
                return Err(DocError::InvalidInput);
            }
            parents[i] += 1;
            if parents[i] != 1 || i == root_index {
                return Err(DocError::InvalidInput);
            }
        }
        if n.kind == "table" {
            let width = nodes[*index.get(n.children[0].as_str()).unwrap()]
                .children
                .len();
            if n.children
                .iter()
                .any(|c| nodes[*index.get(c.as_str()).unwrap()].children.len() != width)
            {
                return Err(DocError::InvalidInput);
            }
        }
    }
    let mut order = Vec::with_capacity(nodes.len());
    let mut stack = vec![(root_index, 1usize)];
    while let Some((i, depth)) = stack.pop() {
        if depth > DOC_DEPTH {
            return Err(DocError::LimitExceeded);
        }
        order.push(i);
        for c in nodes[i].children.iter().rev() {
            stack.push((*index.get(c.as_str()).unwrap(), depth + 1));
        }
    }
    if order.len() != nodes.len() {
        return Err(DocError::InvalidInput);
    }

    // Merge adjacent identical-mark text nodes in preorder.
    let mut removed = vec![false; nodes.len()];
    for &i in &order {
        let mut children: Vec<String> = Vec::new();
        for id in nodes[i].children.clone() {
            let current = *index.get(id.as_str()).unwrap();
            if let Some(last) = children.last() {
                let previous = *index.get(last.as_str()).unwrap();
                if nodes[previous].kind == "text"
                    && nodes[current].kind == "text"
                    && nodes[previous]
                        .payload
                        .get_field("marks")
                        .zip(nodes[current].payload.get_field("marks"))
                        .is_some_and(|(a, b)| a.structural_eq(b))
                {
                    let suffix = nodes[current]
                        .payload
                        .get_field("text")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                    let prev_text = nodes[previous]
                        .payload
                        .get_field("text")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let mut combined = String::with_capacity(prev_text.len() + suffix.len());
                    combined.push_str(prev_text);
                    combined.push_str(&suffix);
                    nodes[previous]
                        .payload
                        .set_field("text", Value::Text(combined));
                    removed[current] = true;
                    continue;
                }
            }
            children.push(id);
        }
        if nodes[i].payload.get_field("children").is_some() {
            nodes[i].payload.set_field(
                "children",
                Value::list(children.into_iter().map(Value::Text).collect()),
            );
        }
    }

    if nodes[root_index].children.is_empty() {
        let mut idx_num = 0usize;
        let id = loop {
            let cand = format!("_n{idx_num}");
            if !index.contains_key(cand.as_str()) {
                break cand;
            }
            idx_num += 1;
        };
        nodes[root_index]
            .payload
            .set_field("children", Value::list(vec![Value::Text(id.clone())]));
        nodes.push(WireNodeRaw {
            id,
            kind: "paragraph".to_owned(),
            payload: Value::record(vec![("children".to_owned(), Value::list(Vec::new()))]),
            children: Vec::new(),
        });
        order.push(nodes.len() - 1);
    }

    let mut normalized_nodes = Vec::with_capacity(order.len());
    for i in order {
        if removed.get(i).copied().unwrap_or(false) {
            continue;
        }
        let n = &nodes[i];
        normalized_nodes.push(Value::record(vec![
            ("id".to_owned(), Value::Text(n.id.clone())),
            (
                "content".to_owned(),
                Value::record(vec![
                    ("tag".to_owned(), Value::Text(n.kind.clone())),
                    ("value".to_owned(), n.payload.clone()),
                ]),
            ),
        ]));
    }
    let count = normalized_nodes.len();
    if count > DOC_NODES {
        return Err(DocError::LimitExceeded);
    }
    let normalized = Value::record(vec![
        ("version".to_owned(), Value::Num(1.0)),
        ("root".to_owned(), Value::Text(root)),
        ("nodes".to_owned(), Value::list(normalized_nodes)),
    ]);
    let canonical = normalized.to_json_string();
    if canonical.len() > DOC_WIRE_BYTES {
        return Err(DocError::LimitExceeded);
    }
    let accounting_bytes = canonical
        .len()
        .max(4 * budget.utf16 + 256 * count + 64 * count.saturating_sub(1));
    let digest = sha256_bytes(canonical.as_bytes());
    let digest_hex = sha256_hex(canonical.as_bytes());
    Ok(WireDoc {
        canonical,
        normalized,
        digest,
        digest_hex,
        node_count: count,
        accounting_bytes,
    })
}

// ============================================================================
// Bounded Markdown & Plain Parser (faithful port of markdown.rs + markdown_scan.rs)
// ============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocFormat {
    Plain,
    Markdown,
}

impl DocFormat {
    pub fn parse_str(s: &str) -> Result<Self, DocError> {
        match s {
            "plain" => Ok(Self::Plain),
            "markdown" => Ok(Self::Markdown),
            _ => Err(DocError::InvalidInput),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum WarningCode {
    UnsupportedSyntax,
    RawHtml,
    LinkRejected,
    ImageRejected,
    ReferenceInvalid,
    TableIrregular,
    DepthFlattened,
}

impl WarningCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::UnsupportedSyntax => "unsupported_syntax",
            Self::RawHtml => "raw_html",
            Self::LinkRejected => "link_rejected",
            Self::ImageRejected => "image_rejected",
            Self::ReferenceInvalid => "reference_invalid",
            Self::TableIrregular => "table_irregular",
            Self::DepthFlattened => "depth_flattened",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseWarning {
    pub code: WarningCode,
    pub line: usize,
    pub column: usize,
}

impl ParseWarning {
    pub fn to_value(&self) -> Value {
        Value::record(vec![
            (
                "code".to_owned(),
                Value::Text(self.code.as_str().to_owned()),
            ),
            ("line".to_owned(), Value::Num(self.line as f64)),
            ("column".to_owned(), Value::Num(self.column as f64)),
        ])
    }
}

pub struct ParseOutput {
    pub doc: WireDoc,
    pub warnings: Vec<ParseWarning>,
    pub omitted_warnings: usize,
}

fn scan_entity(s: &str) -> Option<(char, usize)> {
    let body = s.strip_prefix("&#")?;
    let end = body.bytes().take(10).position(|c| c == b';')?;
    let digits = &body[..end];
    let val = if let Some(hex) = digits
        .strip_prefix('x')
        .or_else(|| digits.strip_prefix('X'))
    {
        if hex.is_empty() || !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        u32::from_str_radix(hex, 16).ok()?
    } else {
        if digits.is_empty() || !digits.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        digits.parse::<u32>().ok()?
    };
    Some((char::from_u32(val)?, end + 3))
}

fn scan_html_end(s: &str, start: usize) -> usize {
    for (opening, closing) in [("<!--", "-->"), ("<![CDATA[", "]]>"), ("<?", "?>")] {
        if s[start..].starts_with(opening) {
            return s[start + opening.len()..]
                .find(closing)
                .map_or(s.len(), |at| start + opening.len() + at + closing.len());
        }
    }
    let mut quote = None;
    for (offset, c) in s[start + 1..].char_indices() {
        if quote == Some(c) {
            quote = None;
        } else if quote.is_none() {
            if matches!(c, '\'' | '"') {
                quote = Some(c);
            } else if c == '>' {
                return start + 1 + offset + 1;
            }
        }
    }
    s.len()
}

fn scan_positions(s: &str, line: usize, column: usize) -> Vec<(usize, usize)> {
    let mut out = Vec::with_capacity(s.len());
    for (offset, c) in s.chars().enumerate() {
        out.extend(std::iter::repeat_n((line, column + offset), c.len_utf8()));
    }
    out
}

struct InlineSearch {
    tokens: FlatMap<&'static str, Vec<usize>>,
    ticks: FlatMap<usize, Vec<usize>>,
}

impl InlineSearch {
    fn new(s: &str) -> Self {
        let mut res = Self {
            tokens: FlatMap::new(),
            ticks: FlatMap::new(),
        };
        let mut at = 0;
        while at < s.len() {
            let tail = &s[at..];
            let Some(c) = tail.chars().next() else {
                break;
            };
            if c == '\\' {
                at += 1;
                if at < s.len()
                    && s[at..]
                        .chars()
                        .next()
                        .is_some_and(|ch| ch.is_ascii_punctuation())
                {
                    at += 1;
                }
                continue;
            }
            if c == '`' {
                let n = tail.bytes().take_while(|b| *b == b'`').count();
                res.ticks.get_or_insert_default(n).push(at);
                at += n;
                continue;
            }
            for token in ["]]", "|", "](", ")", "**", "__", "~~", "*", "_", "[", ">"] {
                if matches!(token, "*" | "_")
                    && (s.as_bytes().get(at.wrapping_sub(1)) == Some(&token.as_bytes()[0])
                        || s.as_bytes().get(at + 1) == Some(&token.as_bytes()[0]))
                {
                    continue;
                }
                if tail.starts_with(token) {
                    res.tokens.get_or_insert_default(token).push(at);
                }
            }
            at += c.len_utf8();
        }
        let mut opaque: Vec<(usize, usize)> = Vec::new();
        let mut at = 0;
        let mut labels = 0usize;
        while at < s.len() {
            let tail = &s[at..];
            let Some(c) = tail.chars().next() else {
                break;
            };
            if c == '\\'
                && tail[1..]
                    .chars()
                    .next()
                    .is_some_and(|ch| ch.is_ascii_punctuation())
            {
                at += 2;
                continue;
            }
            if c == '[' {
                labels += 1;
            } else if c == ']' && labels > 0 {
                labels -= 1;
                if tail.starts_with("](")
                    && let Some(end) = res.next(")", at + 2)
                {
                    opaque.push((at + 2, end + 1));
                    at = end + 1;
                    continue;
                }
            }
            if c == '`' {
                let size = tail.bytes().take_while(|b| *b == b'`').count();
                if let Some(end) = res.tick(size, at + size) {
                    opaque.push((at, end + size));
                    at = end + size;
                } else {
                    at += size;
                }
                continue;
            }
            if c == '<'
                && tail[1..]
                    .chars()
                    .next()
                    .is_some_and(|ch| ch.is_ascii_alphabetic() || matches!(ch, '/' | '!' | '?'))
            {
                let end = scan_html_end(s, at);
                opaque.push((at, end));
                at = end;
                continue;
            }
            at += c.len_utf8();
        }
        for token in ["**", "__", "~~", "*", "_", "[", "]("] {
            if let Some(positions) = res.tokens.get_mut(&token) {
                let mut range = 0;
                positions.retain(|p| {
                    while range < opaque.len() && opaque[range].1 <= *p {
                        range += 1;
                    }
                    range == opaque.len() || *p < opaque[range].0
                });
            }
        }
        res
    }

    fn after(positions: Option<&Vec<usize>>, start: usize) -> Option<usize> {
        let positions = positions?;
        positions
            .get(positions.partition_point(|p| *p < start))
            .copied()
    }

    fn next(&self, token: &'static str, start: usize) -> Option<usize> {
        Self::after(self.tokens.get(&token), start)
    }

    fn tick(&self, size: usize, start: usize) -> Option<usize> {
        Self::after(self.ticks.get(&size), start)
    }
}

fn scan_cells(s: &str, line: usize, column: usize) -> Vec<(String, Vec<(usize, usize)>)> {
    let source = scan_positions(s, line, column);
    let start = s.len() - s.trim_start().len();
    let end = s.trim_end().len();
    if start >= end {
        return vec![(String::new(), Vec::new())];
    }
    let mut at = start + usize::from(s[start..end].starts_with('|'));
    let mut out = Vec::new();
    let mut value = String::new();
    let mut locations = Vec::new();
    while at < end {
        let c = s[at..].chars().next().unwrap();
        if c == '\\' && s.as_bytes().get(at + 1) == Some(&b'|') {
            value.push('|');
            locations.push(source[at + 1]);
            at += 2;
        } else if c == '|' {
            out.push(trim_cell(value, locations));
            value = String::new();
            locations = Vec::new();
            at += 1;
            if at == end {
                return out;
            }
        } else {
            value.push(c);
            locations.extend_from_slice(&source[at..at + c.len_utf8()]);
            at += c.len_utf8();
            if c == '\\' && s.as_bytes().get(at) == Some(&b'\\') {
                value.push('\\');
                locations.push(source[at]);
                at += 1;
            }
        }
    }
    out.push(trim_cell(value, locations));
    out
}

fn trim_cell(s: String, p: Vec<(usize, usize)>) -> (String, Vec<(usize, usize)>) {
    let start = s.len() - s.trim_start().len();
    let end = s.trim_end().len();
    if start >= end {
        (String::new(), Vec::new())
    } else {
        (s[start..end].to_owned(), p[start..end].to_vec())
    }
}

#[derive(Clone)]
struct SrcLine {
    text: String,
    line: usize,
    column: usize,
}

struct MdBuilder<'a> {
    policy: &'a LinkPolicy,
    references: bool,
    nodes: Vec<Value>,
    warnings: Vec<ParseWarning>,
    warning_count: usize,
    text_bytes: usize,
}

impl MdBuilder<'_> {
    fn link(&self, href: &str) -> Option<Value> {
        if let Some((name, params)) = self.policy.route_target(href) {
            if !self.policy.allows_route(&name, &params) {
                return None;
            }
            let plist: Vec<Value> = params
                .into_iter()
                .map(|(k, v)| {
                    Value::record(vec![
                        ("name".to_owned(), Value::Text(k)),
                        ("value".to_owned(), Value::Text(v)),
                    ])
                })
                .collect();
            Some(Value::variant(
                "Route",
                Value::record(vec![
                    ("name".to_owned(), Value::Text(name)),
                    ("parameters".to_owned(), Value::list(plist)),
                ]),
            ))
        } else if self.policy.allows_external(href) {
            Some(Value::variant(
                "External",
                Value::record(vec![("href".to_owned(), Value::Text(href.to_owned()))]),
            ))
        } else {
            None
        }
    }

    fn warn(&mut self, code: WarningCode, line: usize, column: usize) {
        self.warning_count += 1;
        let key = (line, column, code);
        let at = self
            .warnings
            .partition_point(|w| (w.line, w.column, w.code) <= key);
        if at >= DOC_WARNINGS {
            return;
        }
        self.warnings
            .insert(at, ParseWarning { code, line, column });
        self.warnings.truncate(DOC_WARNINGS);
    }

    fn add(&mut self, kind: &str, value: Value) -> Result<String, DocError> {
        if self.nodes.len() >= DOC_NODES {
            return Err(DocError::LimitExceeded);
        }
        let mut id = String::with_capacity(8);
        id.push('n');
        push_u64(&mut id, self.nodes.len() as u64);
        self.nodes.push(Value::record(vec![
            ("id".to_owned(), Value::Text(id.clone())),
            (
                "content".to_owned(),
                Value::record(vec![
                    ("tag".to_owned(), Value::Text(kind.to_owned())),
                    ("value".to_owned(), value),
                ]),
            ),
        ]));
        Ok(id)
    }

    fn text(&mut self, text: &str, marks: &[Value]) -> Result<String, DocError> {
        self.text_bytes += text.len();
        if self.text_bytes > DOC_TEXT_BYTES {
            return Err(DocError::LimitExceeded);
        }
        self.add(
            "text",
            Value::record(vec![
                ("text".to_owned(), Value::Text(text.to_owned())),
                ("marks".to_owned(), Value::list(marks.to_vec())),
            ]),
        )
    }

    fn literal_paragraph(&mut self, line: &SrcLine) -> Result<String, DocError> {
        let children = if line.text.is_empty() {
            Vec::new()
        } else {
            vec![Value::Text(self.text(&line.text, &[])?)]
        };
        self.add(
            "paragraph",
            Value::record(vec![("children".to_owned(), Value::list(children))]),
        )
    }

    fn inline(
        &mut self,
        s: &str,
        locations: &[(usize, usize)],
        marks: &[Value],
        table: bool,
    ) -> Result<Vec<String>, DocError> {
        let mut out = Vec::new();
        let mut literal = String::new();
        let mut at = 0;
        let search = InlineSearch::new(s);
        while at < s.len() {
            let tail = &s[at..];
            let Some(ch) = tail.chars().next() else {
                break;
            };
            if let Some((val, size)) = scan_entity(tail) {
                literal.push(val);
                at += size;
                continue;
            }
            if ch == '\\'
                && let Some(next) = tail[1..].chars().next().filter(char::is_ascii_punctuation)
            {
                literal.push(next);
                at += 1 + next.len_utf8();
                continue;
            }
            if ch == '\n' {
                if !literal.is_empty() {
                    out.push(self.text(&literal, marks)?);
                    literal.clear();
                }
                out.push(self.add("hard_break", Value::Null)?);
                at += 1;
                continue;
            }
            let (line, here) = locations.get(at).copied().unwrap_or((1, 1));
            if self.references && tail.starts_with("[[ref:") {
                if let Some(end) = search.next("]]", at + 6).map(|p| p - at) {
                    let body = &tail[6..end];
                    if let Some(split) = search
                        .next("|", at + 6)
                        .filter(|p| *p < at + end)
                        .map(|p| p - at - 6)
                    {
                        let key = md_unescape(&body[..split]);
                        let label = md_unescape(&body[split + 1..]);
                        if key.len() <= DOC_KEY_BYTES && label.len() <= DOC_LABEL_BYTES {
                            if !literal.is_empty() {
                                out.push(self.text(&literal, marks)?);
                                literal.clear();
                            }
                            out.push(self.add(
                                "reference",
                                Value::record(vec![
                                    ("reference_key".to_owned(), Value::Text(key)),
                                    ("label".to_owned(), Value::Text(label)),
                                ]),
                            )?);
                            at += end + 2;
                            continue;
                        }
                    }
                }
                self.warn(WarningCode::ReferenceInvalid, line, here);
                let end = search.next("]]", at + 6).map_or(s.len(), |p| p + 2);
                literal.push_str(&s[at..end]);
                at = end;
                continue;
            }
            let image = tail.starts_with("![");
            if image || ch == '[' {
                let label_start = if image { 2 } else { 1 };
                if let Some(close) = search.next("](", at + label_start).map(|p| p - at)
                    && let Some(end) =
                        search
                            .next(")", at + close + 2)
                            .map(|p| p - at)
                            .filter(|_| {
                                search
                                    .next("[", at + label_start)
                                    .is_none_or(|p| p >= at + close)
                            })
                {
                    let label = md_unescape(&tail[label_start..close]);
                    let dest = md_unescape(&tail[close + 2..end]);
                    if !literal.is_empty() {
                        out.push(self.text(&literal, marks)?);
                        literal.clear();
                    }
                    if image {
                        if dest.len() <= DOC_KEY_BYTES {
                            out.push(self.add(
                                "image",
                                Value::record(vec![
                                    ("resource_key".to_owned(), Value::Text(dest)),
                                    ("alt".to_owned(), Value::Text(label)),
                                    ("caption".to_owned(), Value::Null),
                                ]),
                            )?);
                        } else {
                            self.warn(WarningCode::ImageRejected, line, here);
                            if !label.is_empty() {
                                out.push(self.text(&label, marks)?);
                            }
                        }
                    } else if !marks
                        .iter()
                        .any(|m| m.get_field("tag").and_then(Value::as_str) == Some("link"))
                        && let Some(target) = self.link(&dest)
                    {
                        let mut nested = marks.to_vec();
                        nested.push(Value::variant("link", target));
                        out.extend(self.inline(
                            &tail[label_start..close],
                            &locations[at + label_start..at + close],
                            &nested,
                            table,
                        )?);
                    } else {
                        self.warn(WarningCode::LinkRejected, line, here);
                        if !label.is_empty() {
                            out.push(self.text(&label, marks)?);
                        }
                    }
                    at += end + 1;
                    continue;
                }
            }
            if ch == '`' {
                let size = tail.bytes().take_while(|c| *c == b'`').count();
                if let Some(end) = search.tick(size, at + size).map(|p| p - at) {
                    if !literal.is_empty() {
                        out.push(self.text(&literal, marks)?);
                        literal.clear();
                    }
                    let mut nested = marks.to_vec();
                    if !nested
                        .iter()
                        .any(|m| m.get_field("tag").and_then(Value::as_str) == Some("code"))
                    {
                        nested.push(Value::variant("code", Value::Null));
                    }
                    let normalized = tail[size..end].replace('\n', " ");
                    let body = normalized.as_str();
                    let body = if body.len() >= 2
                        && body.starts_with(' ')
                        && body.ends_with(' ')
                        && body.chars().any(|c| c != ' ')
                    {
                        &body[1..body.len() - 1]
                    } else {
                        body
                    };
                    let body = if table {
                        body.replace("\\\\", "\\")
                    } else {
                        body.to_owned()
                    };
                    out.push(self.text(&body, &nested)?);
                    at += end + size;
                    continue;
                }
                literal.push_str(&tail[..size]);
                at += size;
                continue;
            }
            let delimiter = [
                ("**", "strong"),
                ("__", "strong"),
                ("~~", "strike"),
                ("*", "emphasis"),
                ("_", "emphasis"),
            ]
            .into_iter()
            .find(|(d, _)| tail.starts_with(d));
            if let Some((delimiter, tag)) = delimiter
                && let Some(end) = search
                    .next(delimiter, at + delimiter.len())
                    .map(|p| p - at)
                    .filter(|end| *end > delimiter.len())
            {
                if marks.len() >= 5 {
                    self.warn(WarningCode::DepthFlattened, line, here);
                } else if !marks
                    .iter()
                    .any(|m| m.get_field("tag").and_then(Value::as_str) == Some(tag))
                {
                    if !literal.is_empty() {
                        out.push(self.text(&literal, marks)?);
                        literal.clear();
                    }
                    let mut nested = marks.to_vec();
                    nested.push(Value::variant(tag, Value::Null));
                    out.extend(self.inline(
                        &tail[delimiter.len()..end],
                        &locations[at + delimiter.len()..at + end],
                        &nested,
                        table,
                    )?);
                    at += end + delimiter.len();
                    continue;
                }
            }
            if ch == '<'
                && tail[1..]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphabetic() || matches!(c, '/' | '!' | '?'))
            {
                self.warn(WarningCode::RawHtml, line, here);
                let end = scan_html_end(s, at);
                literal.push_str(&s[at..end]);
                at = end;
                continue;
            }
            literal.push(ch);
            at += ch.len_utf8();
        }
        if !literal.is_empty() {
            out.push(self.text(&literal, marks)?);
        }
        Ok(out)
    }

    fn blocks(&mut self, lines: &[SrcLine], parent_depth: usize) -> Result<Vec<String>, DocError> {
        let mut blocks = Vec::new();
        let mut at = 0;
        while at < lines.len() {
            let line = &lines[at];
            let s = line.text.as_str();
            if s.trim().is_empty() {
                at += 1;
                continue;
            }
            if let Some((fence, language)) = md_fence_start(s) {
                let mut end = at + 1;
                while end < lines.len() && !md_fence_end(&lines[end].text, &fence) {
                    end += 1;
                }
                let text = lines[at + 1..end]
                    .iter()
                    .map(|l| l.text.as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                blocks.push(self.add(
                    "code_block",
                    Value::record(vec![
                        ("text".to_owned(), Value::Text(text)),
                        (
                            "language".to_owned(),
                            language.map_or(Value::Null, Value::Text),
                        ),
                    ]),
                )?);
                at = if end < lines.len() { end + 1 } else { end };
                continue;
            }
            if let Some((level, body, offset)) = md_heading(s) {
                let children = self.inline(
                    body,
                    &scan_positions(body, line.line, line.column + offset),
                    &[],
                    false,
                )?;
                blocks.push(self.add(
                    "heading",
                    Value::record(vec![
                        (
                            "children".to_owned(),
                            Value::list(children.into_iter().map(Value::Text).collect()),
                        ),
                        ("level".to_owned(), Value::Num(level as f64)),
                    ]),
                )?);
                at += 1;
                continue;
            }
            if matches!(s.trim(), "---" | "***" | "___") {
                blocks.push(self.add("horizontal_rule", Value::Null)?);
                at += 1;
                continue;
            }
            if s.starts_with('>') {
                if parent_depth >= DOC_QUOTE_DEPTH {
                    self.warn(WarningCode::DepthFlattened, line.line, line.column);
                    blocks.push(self.literal_paragraph(line)?);
                    at += 1;
                    continue;
                }
                let mut inner = Vec::new();
                while at < lines.len() && lines[at].text.starts_with('>') {
                    let l = &lines[at];
                    let offset = if l.text.starts_with("> ") { 2 } else { 1 };
                    inner.push(SrcLine {
                        text: l.text[offset..].to_owned(),
                        line: l.line,
                        column: l.column + offset,
                    });
                    at += 1;
                }
                let children = self.blocks(&inner, parent_depth + 1)?;
                blocks.push(self.add(
                    "blockquote",
                    Value::record(vec![(
                        "children".to_owned(),
                        Value::list(children.into_iter().map(Value::Text).collect()),
                    )]),
                )?);
                continue;
            }
            if let Some(first) = md_list_marker(s) {
                if parent_depth > DOC_LIST_DEPTH {
                    self.warn(WarningCode::DepthFlattened, line.line, line.column);
                    blocks.push(self.literal_paragraph(line)?);
                    at += 1;
                    continue;
                }
                let mut items = Vec::new();
                while at < lines.len() {
                    let Some(marker) =
                        md_list_marker(&lines[at].text).filter(|m| m.kind == first.kind)
                    else {
                        break;
                    };
                    let l = &lines[at];
                    let mut inner = vec![SrcLine {
                        text: l.text[marker.offset..].to_owned(),
                        line: l.line,
                        column: l.column + marker.offset,
                    }];
                    at += 1;
                    while at < lines.len() && lines[at].text.starts_with("  ") {
                        let l = &lines[at];
                        inner.push(SrcLine {
                            text: l.text[2..].to_owned(),
                            line: l.line,
                            column: l.column + 2,
                        });
                        at += 1;
                    }
                    let mut children = self.blocks(&inner, parent_depth + 2)?;
                    if children.is_empty() {
                        children.push(self.add(
                            "paragraph",
                            Value::record(vec![("children".to_owned(), Value::list(Vec::new()))]),
                        )?);
                    }
                    let ch_val = Value::list(children.into_iter().map(Value::Text).collect());
                    let (item_kind, payload) = if let Some(checked) = marker.checked {
                        (
                            "task_item",
                            Value::record(vec![
                                ("children".to_owned(), ch_val),
                                ("checked".to_owned(), Value::Bool(checked)),
                            ]),
                        )
                    } else {
                        (
                            "list_item",
                            Value::record(vec![("children".to_owned(), ch_val)]),
                        )
                    };
                    items.push(self.add(item_kind, payload)?);
                }
                let ch_val = Value::list(items.into_iter().map(Value::Text).collect());
                let payload = if first.kind == "ordered_list" {
                    Value::record(vec![
                        ("children".to_owned(), ch_val),
                        ("start".to_owned(), Value::Num(first.start as f64)),
                    ])
                } else {
                    Value::record(vec![("children".to_owned(), ch_val)])
                };
                blocks.push(self.add(first.kind, payload)?);
                continue;
            }
            if at + 1 < lines.len() && s.contains('|') && md_table_delimiter(&lines[at + 1].text) {
                let mut end = at + 2;
                while end < lines.len()
                    && lines[end].text.contains('|')
                    && !lines[end].text.trim().is_empty()
                {
                    end += 1;
                }
                let header = md_cells(s);
                let data: Vec<_> = std::iter::once(header.clone())
                    .chain(lines[at + 2..end].iter().map(|l| md_cells(&l.text)))
                    .collect();
                if parent_depth > DOC_TABLE_DEPTH
                    || header.len() > DOC_COLUMNS
                    || data.len() > DOC_ROWS
                    || data.iter().any(|r| r.len() != header.len())
                    || md_cells(&lines[at + 1].text).len() != header.len()
                {
                    self.warn(
                        if parent_depth > DOC_TABLE_DEPTH {
                            WarningCode::DepthFlattened
                        } else {
                            WarningCode::TableIrregular
                        },
                        line.line,
                        line.column,
                    );
                    for l in &lines[at..end] {
                        blocks.push(self.literal_paragraph(l)?);
                    }
                } else {
                    let mut rows = Vec::new();
                    for r in 0..data.len() {
                        let l = &lines[if r == 0 { at } else { at + r + 1 }];
                        let mut children = Vec::new();
                        for (cell, locations) in scan_cells(&l.text, l.line, l.column) {
                            let inlines = self.inline(&cell, &locations, &[], true)?;
                            let p = self.add(
                                "paragraph",
                                Value::record(vec![(
                                    "children".to_owned(),
                                    Value::list(inlines.into_iter().map(Value::Text).collect()),
                                )]),
                            )?;
                            children.push(self.add(
                                "table_cell",
                                Value::record(vec![
                                    ("children".to_owned(), Value::list(vec![Value::Text(p)])),
                                    ("header".to_owned(), Value::Bool(r == 0)),
                                ]),
                            )?);
                        }
                        rows.push(self.add(
                            "table_row",
                            Value::record(vec![(
                                "children".to_owned(),
                                Value::list(children.into_iter().map(Value::Text).collect()),
                            )]),
                        )?);
                    }
                    blocks.push(self.add(
                        "table",
                        Value::record(vec![(
                            "children".to_owned(),
                            Value::list(rows.into_iter().map(Value::Text).collect()),
                        )]),
                    )?);
                }
                at = end;
                continue;
            }
            if md_unsupported(s) {
                self.warn(WarningCode::UnsupportedSyntax, line.line, line.column);
                let children = vec![Value::Text(self.text(s, &[])?)];
                blocks.push(self.add(
                    "paragraph",
                    Value::record(vec![("children".to_owned(), Value::list(children))]),
                )?);
                at += 1;
                continue;
            }
            let mut paragraph = s.to_owned();
            let mut locations = scan_positions(s, line.line, line.column);
            let mut end = at + 1;
            while end < lines.len()
                && !lines[end].text.trim().is_empty()
                && !md_block_start(&lines[end].text)
                && !(end + 1 < lines.len()
                    && lines[end].text.contains('|')
                    && md_table_delimiter(&lines[end + 1].text))
            {
                if paragraph.ends_with("  ") {
                    paragraph.truncate(paragraph.len() - 2);
                    locations.truncate(paragraph.len());
                    paragraph.push('\n');
                } else if paragraph.bytes().rev().take_while(|b| *b == b'\\').count() % 2 == 1 {
                    paragraph.pop();
                    locations.truncate(paragraph.len());
                    paragraph.push('\n');
                } else {
                    paragraph.push(' ');
                }
                locations.push((
                    lines[end - 1].line,
                    lines[end - 1].column + lines[end - 1].text.chars().count(),
                ));
                paragraph.push_str(&lines[end].text);
                locations.extend(scan_positions(
                    &lines[end].text,
                    lines[end].line,
                    lines[end].column,
                ));
                end += 1;
            }
            let inlines = self.inline(&paragraph, &locations, &[], false)?;
            if !inlines.is_empty() {
                blocks.push(self.add(
                    "paragraph",
                    Value::record(vec![(
                        "children".to_owned(),
                        Value::list(inlines.into_iter().map(Value::Text).collect()),
                    )]),
                )?);
            }
            at = end;
        }
        Ok(blocks)
    }
}

fn md_unescape(s: &str) -> String {
    let mut out = String::new();
    let mut at = 0;
    while at < s.len() {
        let tail = &s[at..];
        let c = tail.chars().next().unwrap();
        if c == '\\'
            && let Some(next) = tail[1..].chars().next().filter(char::is_ascii_punctuation)
        {
            out.push(next);
            at += 1 + next.len_utf8();
        } else if let Some((val, size)) = scan_entity(tail) {
            out.push(val);
            at += size;
        } else {
            out.push(c);
            at += c.len_utf8();
        }
    }
    out
}

fn md_heading(s: &str) -> Option<(usize, &str, usize)> {
    let n = s.bytes().take_while(|c| *c == b'#').count();
    if !(1..=6).contains(&n) || !(s.len() == n || s.as_bytes()[n] == b' ') {
        return None;
    }
    let offset = if s.len() > n { n + 1 } else { n };
    Some((n, &s[offset..], offset))
}

fn md_fence_start(s: &str) -> Option<(String, Option<String>)> {
    let c = s.as_bytes().first().copied()?;
    if !matches!(c, b'`' | b'~') {
        return None;
    }
    let n = s.bytes().take_while(|b| *b == c).count();
    if n < 3 {
        return None;
    }
    let language = s[n..].trim();
    if language.len() > DOC_LANG_BYTES || language.contains('`') {
        return None;
    }
    Some((
        s[..n].to_owned(),
        if language.is_empty() {
            None
        } else {
            Some(language.to_owned())
        },
    ))
}

fn md_fence_end(s: &str, fence: &str) -> bool {
    let c = fence.as_bytes()[0];
    let n = s.bytes().take_while(|b| *b == c).count();
    n >= fence.len() && s[n..].trim().is_empty()
}

struct MdListMarker {
    kind: &'static str,
    offset: usize,
    start: u64,
    checked: Option<bool>,
}

fn md_list_marker(s: &str) -> Option<MdListMarker> {
    let b = s.as_bytes();
    if b.len() >= 2 && b"-*+".contains(&b[0]) && b[1] == b' ' {
        if s[2..].starts_with("[ ] ") || s[2..].starts_with("[x] ") || s[2..].starts_with("[X] ") {
            return Some(MdListMarker {
                kind: "task_list",
                offset: 6,
                start: 1,
                checked: Some(b[3] != b' '),
            });
        }
        return Some(MdListMarker {
            kind: "bullet_list",
            offset: 2,
            start: 1,
            checked: None,
        });
    }
    let n = b.iter().take_while(|b| b.is_ascii_digit()).count();
    if n > 0 && n <= 7 && b.get(n) == Some(&b'.') && b.get(n + 1) == Some(&b' ') {
        let start = s[..n].parse::<u64>().ok()?;
        if start == 0 || start > DOC_ORDERED_START {
            return None;
        }
        return Some(MdListMarker {
            kind: "ordered_list",
            offset: n + 2,
            start,
            checked: None,
        });
    }
    None
}

fn md_cells(s: &str) -> Vec<String> {
    scan_cells(s, 1, 1).into_iter().map(|(t, _)| t).collect()
}

fn md_table_delimiter(s: &str) -> bool {
    s.contains('|')
        && md_cells(s).iter().all(|cell| {
            let c = cell.trim_matches(':');
            c.len() >= 3 && c.bytes().all(|b| b == b'-')
        })
}

fn md_unsupported(s: &str) -> bool {
    s.starts_with("    ")
        || s.starts_with('\t')
        || s.starts_with("[^")
        || s.starts_with(": ")
        || (!s.is_empty() && s.bytes().all(|b| b == b'='))
        || ((s.starts_with("```") || s.starts_with("~~~")) && md_fence_start(s).is_none())
}

fn md_block_start(s: &str) -> bool {
    md_heading(s).is_some()
        || md_fence_start(s).is_some()
        || s.starts_with('>')
        || md_list_marker(s).is_some()
        || matches!(s.trim(), "---" | "***" | "___")
        || md_unsupported(s)
}

pub fn parse_markdown(
    source: &str,
    format: DocFormat,
    references: bool,
    policy: &LinkPolicy,
) -> Result<ParseOutput, DocError> {
    if source.len() > DOC_SOURCE_BYTES {
        return Err(DocError::LimitExceeded);
    }
    let normalized = source.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<SrcLine> = normalized
        .split('\n')
        .enumerate()
        .map(|(i, text)| SrcLine {
            text: text.to_owned(),
            line: i + 1,
            column: 1,
        })
        .collect();
    let mut builder = MdBuilder {
        policy,
        references,
        nodes: Vec::new(),
        warnings: Vec::new(),
        warning_count: 0,
        text_bytes: 0,
    };
    let children = if format == DocFormat::Plain {
        let mut ch = Vec::new();
        for line in &lines {
            if line.text.is_empty() {
                continue;
            }
            let inlines = vec![Value::Text(builder.text(&line.text, &[])?)];
            ch.push(builder.add(
                "paragraph",
                Value::record(vec![("children".to_owned(), Value::list(inlines))]),
            )?);
        }
        ch
    } else {
        builder.blocks(&lines, 1)?
    };
    let root = builder.add(
        "document",
        Value::record(vec![(
            "children".to_owned(),
            Value::list(children.into_iter().map(Value::Text).collect()),
        )]),
    )?;
    let raw = Value::record(vec![
        ("version".to_owned(), Value::Num(1.0)),
        ("root".to_owned(), Value::Text(root)),
        ("nodes".to_owned(), Value::list(builder.nodes)),
    ]);
    let doc = decode_wire_value(&raw, policy, true)?;
    let omitted_warnings = builder.warning_count.saturating_sub(builder.warnings.len());
    Ok(ParseOutput {
        doc,
        warnings: builder.warnings,
        omitted_warnings,
    })
}

// ============================================================================
// Deterministic Bounded Markdown & Plain Exporter (faithful port of export.rs)
// ============================================================================

fn md_bounded(s: String) -> Result<String, DocError> {
    if s.len() > DOC_SOURCE_BYTES {
        Err(DocError::LimitExceeded)
    } else {
        Ok(s)
    }
}

fn md_escaped(value: &str) -> String {
    let mut out = String::new();
    for (at, c) in value.char_indices() {
        if matches!(c, '\n' | '\r')
            || (c.is_whitespace() && (at == 0 || at + c.len_utf8() == value.len()))
        {
            out.push_str("&#");
            push_u64(&mut out, c as u64);
            out.push(';');
        } else if c.is_ascii_punctuation() {
            out.push('\\');
            out.push(c);
        } else {
            out.push(c);
        }
    }
    out
}

fn md_code_span(value: &str, table: bool) -> String {
    let escaped;
    let value = if table {
        escaped = value.replace('\\', "\\\\").replace('|', "\\|");
        escaped.as_str()
    } else {
        value
    };
    let mut sizes = FlatSet::new();
    for run in value.split(|c| c != '`') {
        sizes.insert(run.len());
    }
    let size = (1usize..).find(|n| !sizes.contains(n)).unwrap_or(1);
    let fence = "`".repeat(size);
    let pad = value.starts_with('`')
        || value.ends_with(['`', '\\'])
        || (value.starts_with(' ') && value.ends_with(' ') && value.chars().any(|c| c != ' '));
    if pad {
        format!("{fence} {value} {fence}")
    } else {
        format!("{fence}{value}{fence}")
    }
}

struct MdWriter<'a> {
    nodes: &'a FlatMap<&'a str, &'a Value>,
    format: DocFormat,
    references: bool,
    policy: &'a LinkPolicy,
    table: bool,
}

impl MdWriter<'_> {
    fn inline_text(&self, nodes: &[&Value], level: usize) -> Result<String, DocError> {
        const ORDER: [&str; 5] = ["link", "strike", "strong", "emphasis", "code"];
        if level == ORDER.len() {
            let mut s = String::new();
            for n in nodes {
                let t = n.get_field("text").and_then(Value::as_str).unwrap_or("");
                s.push_str(&md_escaped(t));
            }
            return md_bounded(s);
        }
        let tag = ORDER[level];
        let find_mark = |n: &Value| -> Option<Value> {
            n.get_field("marks")
                .and_then(Value::as_list)?
                .iter()
                .find(|m| m.get_field("tag").and_then(Value::as_str) == Some(tag))
                .cloned()
        };
        let mut out = String::new();
        let mut at = 0;
        while at < nodes.len() {
            let current = find_mark(nodes[at]);
            let mut end = at + 1;
            while end < nodes.len()
                && match (&current, &find_mark(nodes[end])) {
                    (None, None) => true,
                    (Some(a), Some(b)) => a.structural_eq(b),
                    _ => false,
                }
            {
                end += 1;
            }
            let body = if tag == "code" && current.is_some() {
                let mut b = String::new();
                for n in &nodes[at..end] {
                    b.push_str(n.get_field("text").and_then(Value::as_str).unwrap_or(""));
                }
                b
            } else {
                self.inline_text(&nodes[at..end], level + 1)?
            };
            let value = if let Some(mark) = current {
                match tag {
                    "link" => {
                        let target = mark.get_field("value").ok_or(DocError::InvalidInput)?;
                        let ttag = target
                            .get_field("tag")
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        let tval = target.get_field("value").ok_or(DocError::InvalidInput)?;
                        let href = if ttag == "External" {
                            tval.get_field("href")
                                .and_then(Value::as_str)
                                .ok_or(DocError::InvalidInput)?
                                .to_owned()
                        } else {
                            let name = tval
                                .get_field("name")
                                .and_then(Value::as_str)
                                .ok_or(DocError::InvalidInput)?;
                            let mut params = FlatMap::new();
                            for p in tval
                                .get_field("parameters")
                                .and_then(Value::as_list)
                                .ok_or(DocError::InvalidInput)?
                            {
                                let k = p
                                    .get_field("name")
                                    .and_then(Value::as_str)
                                    .ok_or(DocError::InvalidInput)?;
                                let v = p
                                    .get_field("value")
                                    .and_then(Value::as_str)
                                    .ok_or(DocError::InvalidInput)?;
                                params.insert(k.to_owned(), v.to_owned());
                            }
                            self.policy
                                .route_href(name, &params)
                                .ok_or(DocError::InvalidInput)?
                        };
                        if href.is_empty() || href.len() > DOC_LINK_BYTES {
                            return Err(DocError::InvalidInput);
                        }
                        format!("[{body}]({})", md_escaped(&href))
                    }
                    "code" => md_code_span(&body, self.table),
                    _ => {
                        let delim = match tag {
                            "strike" => "~~",
                            "strong" => "**",
                            _ => "_",
                        };
                        format!("{delim}{body}{delim}")
                    }
                }
            } else {
                body
            };
            out.push_str(&value);
            if out.len() > DOC_SOURCE_BYTES {
                return Err(DocError::LimitExceeded);
            }
            at = end;
        }
        Ok(out)
    }

    fn joined(&self, p: &Value, sep: &str) -> Result<String, DocError> {
        let children = p
            .get_field("children")
            .and_then(Value::as_list)
            .ok_or(DocError::InvalidInput)?;
        if sep.is_empty() && self.format == DocFormat::Markdown {
            let mut out = String::new();
            let mut run: Vec<&Value> = Vec::new();
            for cid in children {
                let id = cid.as_str().ok_or(DocError::InvalidInput)?;
                let n = *self.nodes.get(id).ok_or(DocError::InvalidInput)?;
                if n.get_field("tag").and_then(Value::as_str) == Some("text") {
                    run.push(n.get_field("value").ok_or(DocError::InvalidInput)?);
                } else {
                    out.push_str(&self.inline_text(&run, 0)?);
                    run.clear();
                    out.push_str(&self.render(id)?);
                }
                if out.len() > DOC_SOURCE_BYTES {
                    return Err(DocError::LimitExceeded);
                }
            }
            out.push_str(&self.inline_text(&run, 0)?);
            return md_bounded(out);
        }
        let mut out = String::new();
        for (i, cid) in children.iter().enumerate() {
            let id = cid.as_str().ok_or(DocError::InvalidInput)?;
            let next = self.render(id)?;
            if out.len() + next.len() + if i > 0 { sep.len() } else { 0 } > DOC_SOURCE_BYTES {
                return Err(DocError::LimitExceeded);
            }
            if i > 0 {
                out.push_str(sep);
            }
            out.push_str(&next);
        }
        Ok(out)
    }

    fn render(&self, id: &str) -> Result<String, DocError> {
        let node = *self.nodes.get(id).ok_or(DocError::InvalidInput)?;
        let tag = node
            .get_field("tag")
            .and_then(Value::as_str)
            .ok_or(DocError::InvalidInput)?;
        let p = node.get_field("value").ok_or(DocError::InvalidInput)?;
        let plain = self.format == DocFormat::Plain;
        let get_s = |k: &str| p.get_field(k).and_then(Value::as_str).unwrap_or("");
        let value = match tag {
            "document" | "list_item" | "task_item" => self.joined(p, "\n\n")?,
            "paragraph" => self.joined(p, "")?,
            "heading" => {
                let body = self.joined(p, "")?;
                if plain {
                    body
                } else {
                    let lvl = p.get_field("level").and_then(Value::as_num).unwrap_or(1.0) as usize;
                    format!("{} {body}", "#".repeat(lvl.clamp(1, 6)))
                }
            }
            "blockquote" => {
                let body = self.joined(p, "\n\n")?;
                if plain {
                    body
                } else {
                    body.split('\n')
                        .map(|line| format!("> {line}"))
                        .collect::<Vec<_>>()
                        .join("\n")
                }
            }
            "bullet_list" | "ordered_list" | "task_list" => {
                let mut out = String::new();
                let children = p
                    .get_field("children")
                    .and_then(Value::as_list)
                    .ok_or(DocError::InvalidInput)?;
                for (i, cid) in children.iter().enumerate() {
                    let cid_s = cid.as_str().ok_or(DocError::InvalidInput)?;
                    let item = self.render(cid_s)?;
                    let prefix = match tag {
                        "ordered_list" => {
                            let start =
                                p.get_field("start").and_then(Value::as_num).unwrap_or(1.0) as u64;
                            format!("{start}. ")
                        }
                        "task_list" => {
                            let checked = self
                                .nodes
                                .get(cid_s)
                                .and_then(|n| n.get_field("value"))
                                .and_then(|v| v.get_field("checked"))
                                .and_then(Value::as_bool)
                                .unwrap_or(false);
                            if checked {
                                "- [x] ".to_owned()
                            } else {
                                "- [ ] ".to_owned()
                            }
                        }
                        _ => "- ".to_owned(),
                    };
                    for (line_idx, line) in item.split('\n').enumerate() {
                        if i > 0 || line_idx > 0 {
                            out.push('\n');
                        }
                        out.push_str(if line_idx == 0 { &prefix } else { "  " });
                        out.push_str(line);
                        if out.len() > DOC_SOURCE_BYTES {
                            return Err(DocError::LimitExceeded);
                        }
                    }
                }
                out
            }
            "code_block" => {
                let body = get_s("text");
                if plain {
                    body.to_owned()
                } else {
                    let (size, ch) = ['`', '~']
                        .into_iter()
                        .map(|ch| {
                            let sz = body
                                .split(|c| c != ch)
                                .map(str::len)
                                .max()
                                .unwrap_or(0)
                                .saturating_add(1)
                                .max(3);
                            (sz, ch)
                        })
                        .min()
                        .unwrap();
                    let fence = ch.to_string().repeat(size);
                    let lang = p
                        .get_field("language")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let sep = if lang.is_empty() { "" } else { " " };
                    format!("{fence}{sep}{lang}\n{body}\n{fence}")
                }
            }
            "horizontal_rule" => "---".to_owned(),
            "hard_break" => {
                if plain {
                    "\n".to_owned()
                } else {
                    "\\\n".to_owned()
                }
            }
            "text" => {
                let body = get_s("text");
                if plain {
                    body.to_owned()
                } else {
                    md_escaped(body)
                }
            }
            "image" => {
                let alt = get_s("alt");
                if plain {
                    if let Some(cap) = p.get_field("caption").and_then(Value::as_str) {
                        format!("{alt} ({cap})")
                    } else {
                        alt.to_owned()
                    }
                } else {
                    if !p.get_field("caption").is_none_or(Value::is_null) {
                        return Err(DocError::InvalidInput);
                    }
                    format!(
                        "![{}]({})",
                        md_escaped(alt),
                        md_escaped(get_s("resource_key"))
                    )
                }
            }
            "reference" => {
                let label = get_s("label");
                if plain {
                    label.to_owned()
                } else if self.references {
                    let esc = |s: &str| {
                        let v = md_escaped(s);
                        if self.table {
                            v.replace("\\|", "&#124;")
                        } else {
                            v
                        }
                    };
                    format!(
                        "[[ref:{}{}{}]]",
                        esc(get_s("reference_key")),
                        if self.table { "\\|" } else { "|" },
                        esc(label)
                    )
                } else {
                    return Err(DocError::InvalidInput);
                }
            }
            "table" => {
                if plain {
                    self.joined(p, "\n")?
                } else {
                    let rows = p
                        .get_field("children")
                        .and_then(Value::as_list)
                        .ok_or(DocError::InvalidInput)?;
                    let mut out = String::new();
                    for (i, r) in rows.iter().enumerate() {
                        let rid = r.as_str().ok_or(DocError::InvalidInput)?;
                        let row = *self.nodes.get(rid).ok_or(DocError::InvalidInput)?;
                        let cells = row
                            .get_field("value")
                            .and_then(|v| v.get_field("children"))
                            .and_then(Value::as_list)
                            .ok_or(DocError::InvalidInput)?;
                        for c in cells {
                            let cid = c.as_str().ok_or(DocError::InvalidInput)?;
                            let header = self
                                .nodes
                                .get(cid)
                                .and_then(|n| n.get_field("value"))
                                .and_then(|v| v.get_field("header"))
                                .and_then(Value::as_bool)
                                .unwrap_or(false);
                            if header != (i == 0) {
                                return Err(DocError::InvalidInput);
                            }
                        }
                        if i > 0 {
                            out.push('\n');
                        }
                        out.push_str(&self.render(rid)?);
                        if i == 0 {
                            out.push_str("\n| ");
                            out.push_str(&vec!["---"; cells.len()].join(" | "));
                            out.push_str(" |");
                        }
                        if out.len() > DOC_SOURCE_BYTES {
                            return Err(DocError::LimitExceeded);
                        }
                    }
                    out
                }
            }
            "table_row" => {
                if plain {
                    self.joined(p, "\t")?
                } else {
                    format!("| {} |", self.joined(p, " | ")?)
                }
            }
            "table_cell" => {
                if !plain
                    && p.get_field("children")
                        .and_then(Value::as_list)
                        .is_none_or(|c| c.len() != 1)
                {
                    return Err(DocError::InvalidInput);
                }
                let inner = MdWriter {
                    nodes: self.nodes,
                    format: self.format,
                    references: self.references,
                    policy: self.policy,
                    table: !plain,
                };
                inner.joined(p, "\n\n")?
            }
            _ => return Err(DocError::InvalidInput),
        };
        md_bounded(value)
    }
}

pub fn export_markdown(
    doc: &WireDoc,
    format: DocFormat,
    references: bool,
    policy: &LinkPolicy,
) -> Result<String, DocError> {
    let nodes_arr = doc
        .normalized
        .get_field("nodes")
        .and_then(Value::as_list)
        .ok_or(DocError::InvalidInput)?;
    // Recheck links against current policy.
    for node in nodes_arr {
        let content = node.get_field("content").ok_or(DocError::InvalidInput)?;
        if content.get_field("tag").and_then(Value::as_str) != Some("text") {
            continue;
        }
        let marks = content
            .get_field("value")
            .and_then(|v| v.get_field("marks"))
            .and_then(Value::as_list)
            .ok_or(DocError::InvalidInput)?;
        for m in marks {
            if m.get_field("tag").and_then(Value::as_str) != Some("link") {
                continue;
            }
            let target = m.get_field("value").ok_or(DocError::InvalidInput)?;
            let ttag = target
                .get_field("tag")
                .and_then(Value::as_str)
                .unwrap_or("");
            let tval = target.get_field("value").ok_or(DocError::InvalidInput)?;
            if ttag == "External" {
                let href = tval
                    .get_field("href")
                    .and_then(Value::as_str)
                    .ok_or(DocError::InvalidInput)?;
                if !policy.allows_external(href) {
                    return Err(DocError::LinkRejected);
                }
            } else if ttag == "Route" {
                let name = tval
                    .get_field("name")
                    .and_then(Value::as_str)
                    .ok_or(DocError::InvalidInput)?;
                let mut params = FlatMap::new();
                for p in tval
                    .get_field("parameters")
                    .and_then(Value::as_list)
                    .ok_or(DocError::InvalidInput)?
                {
                    let k = p
                        .get_field("name")
                        .and_then(Value::as_str)
                        .ok_or(DocError::InvalidInput)?;
                    let v = p
                        .get_field("value")
                        .and_then(Value::as_str)
                        .ok_or(DocError::InvalidInput)?;
                    params.insert(k.to_owned(), v.to_owned());
                }
                if !policy.allows_route(name, &params) {
                    return Err(DocError::LinkRejected);
                }
            }
        }
    }
    let mut entries: Vec<(&str, &Value)> = Vec::with_capacity(nodes_arr.len());
    for node in nodes_arr {
        let id = node
            .get_field("id")
            .and_then(Value::as_str)
            .ok_or(DocError::InvalidInput)?;
        let content = node.get_field("content").ok_or(DocError::InvalidInput)?;
        entries.push((id, content));
    }
    let map = FlatMap::from_unsorted(entries);
    let root = doc
        .normalized
        .get_field("root")
        .and_then(Value::as_str)
        .ok_or(DocError::InvalidInput)?;
    MdWriter {
        nodes: &map,
        format,
        references,
        policy,
        table: false,
    }
    .render(root)
}

// ============================================================================
// Document Outline & Unicode Scalar Range Index (document_outline.rs parity)
// ============================================================================

#[derive(Clone, Debug)]
pub struct IndexLeaf {
    pub id: String,
    pub text: Option<String>,
    pub start: usize,
    pub length: usize,
    pub atomic: bool,
    pub empty: bool,
}

#[derive(Clone, Debug)]
pub struct DocIndex {
    pub leaves: Vec<IndexLeaf>,
    pub separators: Vec<usize>,
    pub offsets: BTreeMap<String, usize>,
    pub lengths: BTreeMap<String, usize>,
    pub all: IndexedSet<String>,
    pub node_map: IndexedMap<String, Value>,
}

pub fn extract_outline(wire: &Value) -> Value {
    let Some(root) = wire.get_field("root").and_then(Value::as_str) else {
        return Value::list(Vec::new());
    };
    let Some(nodes_arr) = wire.get_field("nodes").and_then(Value::as_list) else {
        return Value::list(Vec::new());
    };
    let mut entries: Vec<(&str, &Value)> = Vec::with_capacity(nodes_arr.len());
    for n in nodes_arr {
        if let (Some(id), Some(content)) = (
            n.get_field("id").and_then(Value::as_str),
            n.get_field("content"),
        ) {
            entries.push((id, content));
        }
    }
    let map = FlatMap::from_unsorted(entries);
    let collect_text = |start_id: &str| -> String {
        let mut out = String::new();
        let mut todo = vec![start_id];
        while let Some(id) = todo.pop() {
            let Some(n) = map.get(id) else { continue };
            let tag = n.get_field("tag").and_then(Value::as_str).unwrap_or("");
            let val = n.get_field("value");
            let piece: Option<&str> = match tag {
                "text" => val
                    .and_then(|v| v.get_field("text"))
                    .and_then(Value::as_str),
                "reference" => val
                    .and_then(|v| v.get_field("label"))
                    .and_then(Value::as_str),
                "hard_break" => Some("\n"),
                "image" => val.and_then(|v| v.get_field("alt")).and_then(Value::as_str),
                _ => {
                    if let Some(ch) = val
                        .and_then(|v| v.get_field("children"))
                        .and_then(Value::as_list)
                    {
                        for c in ch.iter().rev() {
                            if let Some(cid) = c.as_str() {
                                todo.push(cid);
                            }
                        }
                    }
                    None
                }
            };
            if let Some(s) = piece
                && out.len() + s.len() <= TEXT_BYTES_LIMIT
            {
                out.push_str(s);
            }
        }
        out
    };
    let mut out = Vec::new();
    let mut work = vec![root];
    while let Some(id) = work.pop() {
        let Some(n) = map.get(id) else { continue };
        let tag = n.get_field("tag").and_then(Value::as_str).unwrap_or("");
        let val = n.get_field("value");
        if tag == "heading" && out.len() < LIST_ITEMS_LIMIT {
            let level = val
                .and_then(|v| v.get_field("level"))
                .and_then(Value::as_num)
                .unwrap_or(1.0);
            out.push(Value::record(vec![
                ("node".to_owned(), Value::Text(id.to_owned())),
                ("level".to_owned(), Value::Num(level)),
                ("text".to_owned(), Value::Text(collect_text(id))),
            ]));
        }
        if let Some(ch) = val
            .and_then(|v| v.get_field("children"))
            .and_then(Value::as_list)
        {
            for c in ch.iter().rev() {
                if let Some(cid) = c.as_str() {
                    work.push(cid);
                }
            }
        }
    }
    Value::list(out)
}

pub fn build_doc_index(wire: &Value) -> Option<DocIndex> {
    let root = wire.get_field("root").and_then(Value::as_str)?;
    let nodes_arr = wire.get_field("nodes").and_then(Value::as_list)?;
    let mut node_map: IndexedMap<String, Value> = IndexedMap::new();
    for n in nodes_arr {
        if let (Some(id), Some(content)) = (
            n.get_field("id").and_then(Value::as_str),
            n.get_field("content"),
        ) {
            node_map.insert(id.to_owned(), content.clone());
        }
    }
    let mut idx = DocIndex {
        leaves: Vec::new(),
        separators: Vec::new(),
        offsets: BTreeMap::new(),
        lengths: BTreeMap::new(),
        all: IndexedSet::new(),
        node_map,
    };
    let mut size = 0usize;
    fn walk(id: &str, idx: &mut DocIndex, size: &mut usize) {
        let Some(content) = idx.node_map.get(id).cloned() else {
            return;
        };
        idx.all.insert(id.to_owned());
        let tag = content
            .get_field("tag")
            .and_then(Value::as_str)
            .unwrap_or("");
        let val = content.get_field("value");
        match tag {
            "text" | "code_block" => {
                let text = val
                    .and_then(|v| v.get_field("text"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let length = text.chars().count();
                idx.offsets.insert(id.to_owned(), *size);
                idx.lengths.insert(id.to_owned(), length);
                idx.leaves.push(IndexLeaf {
                    id: id.to_owned(),
                    text: Some(text),
                    start: *size,
                    length,
                    atomic: false,
                    empty: false,
                });
                *size += length;
                if tag == "code_block" {
                    idx.separators.push(*size);
                    *size += 1;
                }
            }
            "reference" | "image" | "hard_break" | "horizontal_rule" => {
                idx.offsets.insert(id.to_owned(), *size);
                idx.lengths.insert(id.to_owned(), 1);
                idx.leaves.push(IndexLeaf {
                    id: id.to_owned(),
                    text: None,
                    start: *size,
                    length: 1,
                    atomic: true,
                    empty: false,
                });
                *size += 1;
            }
            "paragraph" | "heading" => {
                let children: Vec<String> = val
                    .and_then(|v| v.get_field("children"))
                    .and_then(Value::as_list)
                    .map(|l| {
                        l.iter()
                            .filter_map(|c| c.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default();
                if children.is_empty() {
                    idx.offsets.insert(id.to_owned(), *size);
                    idx.lengths.insert(id.to_owned(), 0);
                    idx.leaves.push(IndexLeaf {
                        id: id.to_owned(),
                        text: None,
                        start: *size,
                        length: 0,
                        atomic: false,
                        empty: true,
                    });
                    idx.separators.push(*size);
                    *size += 1;
                } else {
                    for cid in children {
                        walk(&cid, idx, size);
                    }
                    idx.separators.push(*size);
                    *size += 1;
                }
            }
            _ => {
                let children: Vec<String> = val
                    .and_then(|v| v.get_field("children"))
                    .and_then(Value::as_list)
                    .map(|l| {
                        l.iter()
                            .filter_map(|c| c.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default();
                for cid in children {
                    walk(&cid, idx, size);
                }
            }
        }
    }
    walk(root, &mut idx, &mut size);
    Some(idx)
}

pub fn range_bounds(index: &DocIndex, revision: &str, range: &Value) -> Option<(usize, usize)> {
    if revision.is_empty()
        || revision.len() > READER_REVISION_BYTES
        || range.get_field("revision").and_then(Value::as_str) != Some(revision)
    {
        return None;
    }
    let point = |p: &Value| -> Option<usize> {
        let node = p.get_field("node").and_then(Value::as_str)?;
        let off = p.get_field("offset").and_then(Value::as_num)?;
        if !off.is_finite() || off < 0.0 || off.fract() != 0.0 {
            return None;
        }
        let n = off as usize;
        let len = *index.lengths.get(node)?;
        if n > len {
            return None;
        }
        Some(*index.offsets.get(node)? + n)
    };
    let start = point(range.get_field("start")?)?;
    let end = point(range.get_field("end")?)?;
    if start >= end {
        return None;
    }
    let has_paintable = index
        .leaves
        .iter()
        .any(|l| l.length > 0 && l.start + l.length > start && l.start < end);
    has_paintable.then_some((start, end))
}

pub fn range_text(index: &DocIndex, start: usize, end: usize) -> Option<String> {
    let mut out = String::new();
    let mut sep_idx = 0usize;
    let push_bounded = |out: &mut String, s: &str| -> bool {
        if out.len() + s.len() > TEXT_BYTES_LIMIT {
            return false;
        }
        out.push_str(s);
        true
    };
    for leaf in &index.leaves {
        while sep_idx < index.separators.len() && index.separators[sep_idx] < leaf.start {
            let at = index.separators[sep_idx];
            sep_idx += 1;
            if at >= start && at < end && !push_bounded(&mut out, "\n") {
                return None;
            }
        }
        if leaf.start >= end {
            break;
        }
        if leaf.start + leaf.length <= start {
            continue;
        }
        if leaf.atomic {
            let content = index.node_map.get(leaf.id.as_str());
            let tag = content
                .and_then(|c| c.get_field("tag"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let val = content.and_then(|c| c.get_field("value"));
            let piece = match tag {
                "reference" => val
                    .and_then(|v| v.get_field("label"))
                    .and_then(Value::as_str)
                    .unwrap_or(""),
                "image" => val
                    .and_then(|v| v.get_field("alt"))
                    .and_then(Value::as_str)
                    .unwrap_or(""),
                _ => "\n",
            };
            if !push_bounded(&mut out, piece) {
                return None;
            }
        } else if let Some(text) = &leaf.text {
            let from = start.saturating_sub(leaf.start);
            let to = (end - leaf.start).min(leaf.length);
            let slice: String = text
                .chars()
                .skip(from)
                .take(to.saturating_sub(from))
                .collect();
            if !push_bounded(&mut out, &slice) {
                return None;
            }
        }
    }
    while sep_idx < index.separators.len() {
        let at = index.separators[sep_idx];
        sep_idx += 1;
        if at >= start && at < end && !push_bounded(&mut out, "\n") {
            return None;
        }
    }
    Some(out)
}

// ============================================================================
// Persistent Structured Document Editor (Model + Blocks + Inline + Tables)
// ============================================================================

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Position {
    pub id: String,
    pub offset: usize,
}

impl Position {
    fn from_value(v: &Value) -> Result<Self, DocError> {
        let id = v
            .get_field("id")
            .and_then(Value::as_str)
            .ok_or(DocError::Selection)?;
        let off = v
            .get_field("offset")
            .and_then(Value::as_num)
            .ok_or(DocError::Selection)?;
        if !off.is_finite() || off < 0.0 || off.fract() != 0.0 {
            return Err(DocError::Selection);
        }
        Ok(Self {
            id: id.to_owned(),
            offset: off as usize,
        })
    }

    fn to_value(&self) -> Value {
        Value::record(vec![
            ("id".to_owned(), Value::Text(self.id.clone())),
            ("offset".to_owned(), Value::Num(self.offset as f64)),
        ])
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection {
    pub anchor: Position,
    pub focus: Position,
}

impl Selection {
    fn from_value(v: &Value) -> Result<Self, DocError> {
        Ok(Self {
            anchor: Position::from_value(v.get_field("anchor").ok_or(DocError::Selection)?)?,
            focus: Position::from_value(v.get_field("focus").ok_or(DocError::Selection)?)?,
        })
    }

    fn to_value(&self) -> Value {
        Value::record(vec![
            ("anchor".to_owned(), self.anchor.to_value()),
            ("focus".to_owned(), self.focus.to_value()),
        ])
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct NodeStats {
    nodes: usize,
    text: usize,
    units: usize,
    media: usize,
    tables: usize,
    depth: usize,
    encoded: usize,
}

impl NodeStats {
    fn add(&mut self, child: Self) {
        self.nodes += child.nodes;
        self.text += child.text;
        self.units += child.units;
        self.media += child.media;
        self.tables += child.tables;
        self.encoded += child.encoded;
        self.depth = self.depth.max(child.depth + 1);
    }

    fn check(self) -> Result<(), DocError> {
        if self.nodes > DOC_NODES
            || self.text > DOC_TEXT_BYTES
            || self.media > DOC_MEDIA
            || self.tables > DOC_TABLES
            || self.depth > DOC_DEPTH
            || self.encoded > DOC_WIRE_BYTES
        {
            Err(DocError::LimitExceeded)
        } else {
            Ok(())
        }
    }
}

#[derive(Clone, Debug)]
struct EditorNode {
    id: String,
    kind: String,
    attrs: Value,
    children: Vec<Arc<EditorNode>>,
    stats: NodeStats,
}

impl EditorNode {
    fn record(&self) -> Value {
        let mut attrs = self.attrs.clone();
        if is_container_kind(&self.kind) {
            attrs.set_field(
                "children",
                Value::list(
                    self.children
                        .iter()
                        .map(|c| Value::Text(c.id.clone()))
                        .collect(),
                ),
            );
        }
        Value::record(vec![
            ("id".to_owned(), Value::Text(self.id.clone())),
            (
                "content".to_owned(),
                Value::record(vec![
                    ("tag".to_owned(), Value::Text(self.kind.clone())),
                    ("value".to_owned(), attrs),
                ]),
            ),
        ])
    }

    fn make(
        id: String,
        kind: &str,
        attrs: Value,
        children: Vec<Arc<EditorNode>>,
    ) -> Result<Arc<Self>, DocError> {
        if children.iter().any(|n| !child_allowed(kind, &n.kind)) {
            return Err(DocError::InvalidInput);
        }
        if kind == "ordered_list" {
            let st = attrs
                .get_field("start")
                .and_then(Value::as_num)
                .ok_or(DocError::InvalidInput)?;
            if !st.is_finite() || st.fract() != 0.0 || st < 1.0 || st > DOC_ORDERED_START as f64 {
                return Err(DocError::InvalidInput);
            }
        }
        if kind == "heading" && children.iter().any(|n| n.kind == "hard_break") {
            return Err(DocError::UnsupportedContext);
        }
        if kind == "code_block"
            && attrs
                .get_field("text")
                .and_then(Value::as_str)
                .is_some_and(|s| s.contains('\r'))
        {
            return Err(DocError::InvalidInput);
        }
        if kind == "table" {
            if children.len() > DOC_ROWS {
                return Err(DocError::LimitExceeded);
            }
            if let Some(first) = children.first()
                && children
                    .iter()
                    .any(|n| n.children.len() != first.children.len())
            {
                return Err(DocError::InvalidInput);
            }
        }
        if kind == "table_row" && children.len() > DOC_COLUMNS {
            return Err(DocError::LimitExceeded);
        }
        let mut node = Self {
            id,
            kind: kind.to_owned(),
            attrs,
            children,
            stats: NodeStats {
                nodes: 1,
                depth: 1,
                media: usize::from(matches!(kind, "image" | "reference")),
                tables: usize::from(kind == "table"),
                ..NodeStats::default()
            },
        };
        let mut text_bytes = 0usize;
        let mut units = 0usize;
        let mut count_str = |s: &str| {
            text_bytes += s.len();
            units += s.encode_utf16().count();
        };
        match kind {
            "text" => {
                count_str(
                    node.attrs
                        .get_field("text")
                        .and_then(Value::as_str)
                        .ok_or(DocError::InvalidInput)?,
                );
                for m in node
                    .attrs
                    .get_field("marks")
                    .and_then(Value::as_list)
                    .ok_or(DocError::InvalidInput)?
                {
                    if m.get_field("tag").and_then(Value::as_str) == Some("link") {
                        let t = m.get_field("value").ok_or(DocError::InvalidInput)?;
                        let tv = t.get_field("value").ok_or(DocError::InvalidInput)?;
                        if t.get_field("tag").and_then(Value::as_str) == Some("External") {
                            count_str(
                                tv.get_field("href")
                                    .and_then(Value::as_str)
                                    .ok_or(DocError::InvalidInput)?,
                            );
                        } else {
                            count_str(
                                tv.get_field("name")
                                    .and_then(Value::as_str)
                                    .ok_or(DocError::InvalidInput)?,
                            );
                            for p in tv
                                .get_field("parameters")
                                .and_then(Value::as_list)
                                .ok_or(DocError::InvalidInput)?
                            {
                                count_str(
                                    p.get_field("name")
                                        .and_then(Value::as_str)
                                        .ok_or(DocError::InvalidInput)?,
                                );
                                count_str(
                                    p.get_field("value")
                                        .and_then(Value::as_str)
                                        .ok_or(DocError::InvalidInput)?,
                                );
                            }
                        }
                    }
                }
            }
            "code_block" => {
                count_str(
                    node.attrs
                        .get_field("text")
                        .and_then(Value::as_str)
                        .ok_or(DocError::InvalidInput)?,
                );
                if let Some(s) = node.attrs.get_field("language").and_then(Value::as_str) {
                    count_str(s);
                }
            }
            "image" => {
                count_str(
                    node.attrs
                        .get_field("resource_key")
                        .and_then(Value::as_str)
                        .ok_or(DocError::InvalidInput)?,
                );
                count_str(
                    node.attrs
                        .get_field("alt")
                        .and_then(Value::as_str)
                        .ok_or(DocError::InvalidInput)?,
                );
            }
            "reference" => {
                count_str(
                    node.attrs
                        .get_field("reference_key")
                        .and_then(Value::as_str)
                        .ok_or(DocError::InvalidInput)?,
                );
                count_str(
                    node.attrs
                        .get_field("label")
                        .and_then(Value::as_str)
                        .ok_or(DocError::InvalidInput)?,
                );
            }
            _ => {}
        }
        node.stats.text = text_bytes;
        node.stats.units = units;
        node.stats.encoded = node.record().to_json_string().len();
        for ch in &node.children {
            node.stats.add(ch.stats);
        }
        node.stats.check()?;
        Ok(Arc::new(node))
    }
}

fn node_at<'a>(root: &'a Arc<EditorNode>, path: &[usize]) -> Result<&'a Arc<EditorNode>, DocError> {
    let mut n = root;
    for &i in path {
        n = n.children.get(i).ok_or(DocError::Selection)?;
    }
    Ok(n)
}

fn replace_at(
    root: &Arc<EditorNode>,
    path: &[usize],
    replacement: Arc<EditorNode>,
) -> Result<Arc<EditorNode>, DocError> {
    if path.is_empty() {
        return Ok(replacement);
    }
    let mut children = root.children.clone();
    children[path[0]] = replace_at(&children[path[0]], &path[1..], replacement)?;
    EditorNode::make(root.id.clone(), &root.kind, root.attrs.clone(), children)
}

fn index_paths(root: &Arc<EditorNode>) -> Result<IndexedMap<String, Vec<usize>>, DocError> {
    fn walk(
        node: &Arc<EditorNode>,
        path: &mut Vec<usize>,
        out: &mut IndexedMap<String, Vec<usize>>,
    ) -> Result<(), DocError> {
        if out.insert(node.id.clone(), path.clone()).is_some() {
            return Err(DocError::InvalidInput);
        }
        for (i, ch) in node.children.iter().enumerate() {
            path.push(i);
            walk(ch, path, out)?;
            path.pop();
        }
        Ok(())
    }
    let mut out = IndexedMap::new();
    walk(root, &mut Vec::new(), &mut out)?;
    Ok(out)
}

fn scalar_byte_offset(text: &str, scalar: usize) -> Result<usize, DocError> {
    text.char_indices()
        .map(|(i, _)| i)
        .chain([text.len()])
        .nth(scalar)
        .ok_or(DocError::Selection)
}

fn inline_len(node: &EditorNode) -> usize {
    if node.kind == "text" {
        node.attrs
            .get_field("text")
            .and_then(Value::as_str)
            .map_or(0, |s| s.chars().count())
    } else {
        1
    }
}

fn inline_position(block: &EditorNode, mut offset: usize) -> Result<Position, DocError> {
    for ch in &block.children {
        let n = inline_len(ch);
        if offset <= n {
            return Ok(Position {
                id: ch.id.clone(),
                offset,
            });
        }
        offset -= n;
    }
    if offset == 0 {
        return Ok(Position {
            id: block.id.clone(),
            offset: 0,
        });
    }
    Err(DocError::Selection)
}

fn first_leaf_pos(node: &EditorNode) -> Position {
    if matches!(node.kind.as_str(), "text" | "code_block") || node.children.is_empty() {
        Position {
            id: node.id.clone(),
            offset: 0,
        }
    } else {
        first_leaf_pos(&node.children[0])
    }
}

#[derive(Clone, Debug)]
pub struct EditChange {
    pub selection: Selection,
    pub changed: bool,
    pub text_patch: Option<(String, String)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TableCmd {
    AddRowAfter,
    AddColumnAfter,
    DeleteRow,
    DeleteColumn,
    DeleteTable,
}

#[derive(Clone, Debug)]
pub struct EditorModel {
    root: Arc<EditorNode>,
    paths: Arc<IndexedMap<String, Vec<usize>>>,
    next_id: u64,
}

#[derive(Clone, Debug)]
struct SelectionContext {
    marks: Vec<Value>,
    block_kind: String,
    in_table: bool,
}

impl EditorModel {
    pub fn from_wire_doc(doc: &WireDoc) -> Result<Self, DocError> {
        let nodes_arr = doc
            .normalized
            .get_field("nodes")
            .and_then(Value::as_list)
            .ok_or(DocError::InvalidInput)?;
        let mut entries: Vec<(&str, &Value)> = Vec::with_capacity(nodes_arr.len());
        for n in nodes_arr {
            let id = n
                .get_field("id")
                .and_then(Value::as_str)
                .ok_or(DocError::InvalidInput)?;
            let content = n.get_field("content").ok_or(DocError::InvalidInput)?;
            entries.push((id, content));
        }
        let map = FlatMap::from_unsorted(entries);
        fn build(id: &str, map: &FlatMap<&str, &Value>) -> Result<Arc<EditorNode>, DocError> {
            let content = *map.get(id).ok_or(DocError::InvalidInput)?;
            let kind = content
                .get_field("tag")
                .and_then(Value::as_str)
                .ok_or(DocError::InvalidInput)?;
            let mut attrs = content
                .get_field("value")
                .ok_or(DocError::InvalidInput)?
                .clone();
            let mut children = Vec::new();
            if let Some(ch_list) = attrs.get_field("children").and_then(Value::as_list) {
                for cid in ch_list {
                    let cs = cid.as_str().ok_or(DocError::InvalidInput)?;
                    children.push(build(cs, map)?);
                }
            }
            if let Some(fields) = attrs.record_mut() {
                fields.retain(|(k, _)| k != "children");
            }
            EditorNode::make(id.to_owned(), kind, attrs, children)
        }
        let root_id = doc
            .normalized
            .get_field("root")
            .and_then(Value::as_str)
            .ok_or(DocError::InvalidInput)?;
        let root = build(root_id, &map)?;
        let paths = Arc::new(index_paths(&root)?);
        Ok(Self {
            root,
            paths,
            next_id: 0,
        })
    }

    pub fn first_position(&self) -> Position {
        first_leaf_pos(&self.root)
    }

    pub fn accounting_bytes(&self) -> usize {
        self.root.stats.encoded.max(
            4 * self.root.stats.units
                + 256 * self.root.stats.nodes
                + 64 * self.root.stats.nodes.saturating_sub(1),
        )
    }

    pub fn wire(&self) -> Value {
        let mut nodes = Vec::new();
        fn walk(n: &EditorNode, out: &mut Vec<Value>) {
            out.push(n.record());
            for c in &n.children {
                walk(c, out);
            }
        }
        walk(&self.root, &mut nodes);
        Value::record(vec![
            ("version".to_owned(), Value::Num(1.0)),
            ("root".to_owned(), Value::Text(self.root.id.clone())),
            ("nodes".to_owned(), Value::list(nodes)),
        ])
    }

    pub fn snapshot(&self) -> Result<WireDoc, DocError> {
        fn clean(
            node: &Arc<EditorNode>,
            required: bool,
        ) -> Result<Option<Arc<EditorNode>>, DocError> {
            if node.kind == "text"
                && node.attrs.get_field("text").and_then(Value::as_str) == Some("")
            {
                return Ok(None);
            }
            let mut children: Vec<Arc<EditorNode>> = Vec::new();
            for ch in &node.children {
                if let Some(child) = clean(ch, node.kind == "table_cell")? {
                    if let Some(prev) = children.last()
                        && prev.kind == "text"
                        && child.kind == "text"
                        && prev
                            .attrs
                            .get_field("marks")
                            .zip(child.attrs.get_field("marks"))
                            .is_some_and(|(a, b)| a.structural_eq(b))
                    {
                        let mut attrs = prev.attrs.clone();
                        let combined = format!(
                            "{}{}",
                            prev.attrs
                                .get_field("text")
                                .and_then(Value::as_str)
                                .unwrap_or(""),
                            child
                                .attrs
                                .get_field("text")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                        );
                        attrs.set_field("text", Value::Text(combined));
                        let joined = EditorNode::make(prev.id.clone(), "text", attrs, Vec::new())?;
                        children.pop();
                        children.push(joined);
                    } else {
                        children.push(child);
                    }
                }
            }
            if node.kind == "paragraph" {
                while children.last().is_some_and(|n| n.kind == "hard_break") {
                    children.pop();
                }
            }
            if children.is_empty()
                && matches!(
                    node.kind.as_str(),
                    "paragraph"
                        | "heading"
                        | "blockquote"
                        | "list_item"
                        | "task_item"
                        | "bullet_list"
                        | "ordered_list"
                        | "task_list"
                )
                && !required
            {
                return Ok(None);
            }
            Ok(Some(EditorNode::make(
                node.id.clone(),
                &node.kind,
                node.attrs.clone(),
                children,
            )?))
        }
        let mut root = clean(&self.root, true)?.ok_or(DocError::InvalidInput)?;
        if root.children.is_empty() {
            let first = self.first_position();
            let id = if first.id != root.id {
                first.id
            } else {
                let mut n = 0usize;
                loop {
                    let cand = format!("_empty{n}");
                    if !self.paths.contains_key(cand.as_str()) {
                        break cand;
                    }
                    n += 1;
                }
            };
            root = EditorNode::make(
                root.id.clone(),
                "document",
                Value::record(Vec::new()),
                vec![EditorNode::make(
                    id,
                    "paragraph",
                    Value::record(Vec::new()),
                    Vec::new(),
                )?],
            )?;
        }
        let mut nodes = Vec::new();
        fn walk(n: &EditorNode, out: &mut Vec<Value>) {
            out.push(n.record());
            for c in &n.children {
                walk(c, out);
            }
        }
        walk(&root, &mut nodes);
        let normalized = Value::record(vec![
            ("version".to_owned(), Value::Num(1.0)),
            ("root".to_owned(), Value::Text(root.id.clone())),
            ("nodes".to_owned(), Value::list(nodes)),
        ]);
        WireDoc::from_editor(normalized, root.stats.units)
    }

    fn fresh(&mut self) -> String {
        loop {
            let mut id = String::with_capacity(8);
            id.push_str("_e");
            push_u64(&mut id, self.next_id);
            self.next_id += 1;
            if !self.paths.contains_key(id.as_str()) {
                return id;
            }
        }
    }

    fn accept(&mut self, root: Arc<EditorNode>, structural: bool) -> Result<(), DocError> {
        root.stats.check()?;
        let base_overhead = 40 + root.id.len();
        if root.stats.encoded + root.stats.nodes.saturating_sub(1) + base_overhead > DOC_WIRE_BYTES
        {
            return Err(DocError::LimitExceeded);
        }
        let paths = if structural {
            Arc::new(index_paths(&root)?)
        } else {
            self.paths.clone()
        };
        self.root = root;
        self.paths = paths;
        Ok(())
    }

    fn context(&self, sel: &Selection) -> Result<SelectionContext, DocError> {
        let validate_pos = |pos: &Position| -> Result<Vec<usize>, DocError> {
            let path = self
                .paths
                .get(pos.id.as_str())
                .ok_or(DocError::Selection)?
                .clone();
            let node = node_at(&self.root, &path)?;
            match node.kind.as_str() {
                "text" | "code_block" => {
                    let t = node
                        .attrs
                        .get_field("text")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    scalar_byte_offset(t, pos.offset)?;
                }
                "image" | "reference" | "hard_break" | "horizontal_rule" => {
                    if pos.offset > 1 {
                        return Err(DocError::Selection);
                    }
                }
                _ => {
                    if pos.offset > 0 {
                        return Err(DocError::Selection);
                    }
                }
            }
            Ok(path)
        };
        let a_path = validate_pos(&sel.anchor)?;
        let _b_path = validate_pos(&sel.focus)?;
        let node = node_at(&self.root, &a_path)?;
        let marks = if node.kind == "text" {
            node.attrs
                .get_field("marks")
                .and_then(Value::as_list)
                .unwrap_or(&[])
                .to_vec()
        } else {
            Vec::new()
        };
        let mut block_kind = node.kind.clone();
        let mut in_table = false;
        for d in (0..=a_path.len()).rev() {
            let anc = node_at(&self.root, &a_path[..d])?;
            if anc.kind == "table" {
                in_table = true;
            }
            if block_kind == node.kind
                && matches!(
                    anc.kind.as_str(),
                    "paragraph" | "heading" | "code_block" | "horizontal_rule"
                )
            {
                block_kind = anc.kind.clone();
            }
        }
        Ok(SelectionContext {
            marks,
            block_kind,
            in_table,
        })
    }

    fn inline_path(&self, position: &Position) -> Result<Vec<usize>, DocError> {
        let mut path = self
            .paths
            .get(position.id.as_str())
            .ok_or(DocError::Selection)?
            .clone();
        loop {
            if matches!(
                node_at(&self.root, &path)?.kind.as_str(),
                "paragraph" | "heading"
            ) {
                return Ok(path);
            }
            if path.pop().is_none() {
                return Err(DocError::UnsupportedContext);
            }
        }
    }

    fn inline_span(&self, sel: &Selection) -> Result<(Vec<usize>, usize, usize), DocError> {
        let path = self.inline_path(&sel.anchor)?;
        if path != self.inline_path(&sel.focus)? {
            return Err(DocError::UnsupportedContext);
        }
        let block = node_at(&self.root, &path)?;
        let offset = |p: &Position| -> Result<usize, DocError> {
            if p.id == block.id && block.children.is_empty() && p.offset == 0 {
                return Ok(0);
            }
            let mut total = 0;
            for ch in &block.children {
                let count = inline_len(ch);
                if ch.id == p.id {
                    if p.offset > count {
                        return Err(DocError::Selection);
                    }
                    return Ok(total + p.offset);
                }
                total += count;
            }
            Err(DocError::Selection)
        };
        let a = offset(&sel.anchor)?;
        let b = offset(&sel.focus)?;
        Ok((path, a.min(b), a.max(b)))
    }

    fn slice_runs(
        &mut self,
        runs: &[Arc<EditorNode>],
        from: usize,
        to: usize,
    ) -> Result<Vec<Arc<EditorNode>>, DocError> {
        let mut out = Vec::new();
        let mut offset = 0;
        for node in runs {
            let len = inline_len(node);
            let start = from.saturating_sub(offset).min(len);
            let end = to.saturating_sub(offset).min(len);
            offset += len;
            if start >= end {
                continue;
            }
            if node.kind == "text" {
                let text = node
                    .attrs
                    .get_field("text")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let mut attrs = node.attrs.clone();
                let slice = &text[scalar_byte_offset(text, start)?..scalar_byte_offset(text, end)?];
                attrs.set_field("text", Value::Text(slice.to_owned()));
                out.push(EditorNode::make(
                    node.id.clone(),
                    "text",
                    attrs,
                    Vec::new(),
                )?);
            } else {
                out.push(node.clone());
            }
        }
        Ok(out)
    }

    fn replace_inline(
        &mut self,
        sel: &Selection,
        insert: Option<Arc<EditorNode>>,
    ) -> Result<EditChange, DocError> {
        let start = self.inline_path(&sel.anchor)?;
        let end = self.inline_path(&sel.focus)?;
        if start != end {
            return self.replace_blocks(sel, insert, start, end);
        }
        let (path, from, to) = self.inline_span(sel)?;
        let block = node_at(&self.root, &path)?.clone();
        let total = block.children.iter().map(|n| inline_len(n)).sum();
        let mut children = self.slice_runs(&block.children, 0, from)?;
        let inserted = insert.as_ref().map_or(0, |n| inline_len(n));
        if let Some(ins) = insert {
            children.push(ins);
        }
        let suffix = self.slice_runs(&block.children, to, total)?;
        for node in suffix {
            if children.iter().any(|n| n.id == node.id) {
                children.push(EditorNode::make(
                    self.fresh(),
                    &node.kind,
                    node.attrs.clone(),
                    node.children.clone(),
                )?);
            } else {
                children.push(node);
            }
        }
        let next = EditorNode::make(block.id.clone(), &block.kind, block.attrs.clone(), children)?;
        let caret = inline_position(&next, from + inserted)?;
        let root = replace_at(&self.root, &path, next)?;
        self.accept(root, true)?;
        Ok(EditChange {
            selection: Selection {
                anchor: caret.clone(),
                focus: caret,
            },
            changed: from != to || inserted > 0,
            text_patch: None,
        })
    }

    fn replace_blocks(
        &mut self,
        sel: &Selection,
        insert: Option<Arc<EditorNode>>,
        start: Vec<usize>,
        end: Vec<usize>,
    ) -> Result<EditChange, DocError> {
        if start.is_empty()
            || start.len() != end.len()
            || start[..start.len() - 1] != end[..end.len() - 1]
        {
            return Err(DocError::UnsupportedContext);
        }
        let (a, b, first, last) = if start < end {
            (start, end, &sel.anchor, &sel.focus)
        } else {
            (end, start, &sel.focus, &sel.anchor)
        };
        let parent_path = &a[..a.len() - 1];
        let parent = node_at(&self.root, parent_path)?.clone();
        if parent.kind == "table_cell" {
            return Err(DocError::UnsupportedContext);
        }
        let from = self
            .inline_span(&Selection {
                anchor: first.clone(),
                focus: first.clone(),
            })?
            .1;
        let to = self
            .inline_span(&Selection {
                anchor: last.clone(),
                focus: last.clone(),
            })?
            .1;
        let left = node_at(&self.root, &a)?.clone();
        let right = node_at(&self.root, &b)?.clone();
        let mut children = self.slice_runs(&left.children, 0, from)?;
        let inserted = insert.as_ref().map_or(0, |n| inline_len(n));
        if let Some(ins) = insert {
            children.push(ins);
        }
        let right_total: usize = right.children.iter().map(|n| inline_len(n)).sum();
        let right_tail = self.slice_runs(&right.children, to, right_total)?;
        for node in right_tail {
            if children.iter().any(|n| n.id == node.id) {
                children.push(EditorNode::make(
                    self.fresh(),
                    &node.kind,
                    node.attrs.clone(),
                    node.children.clone(),
                )?);
            } else {
                children.push(node);
            }
        }
        let joined = EditorNode::make(left.id.clone(), &left.kind, left.attrs.clone(), children)?;
        let caret = inline_position(&joined, from + inserted)?;
        let mut siblings = parent.children.clone();
        siblings.splice(a[a.len() - 1]..=b[b.len() - 1], [joined]);
        let value = EditorNode::make(
            parent.id.clone(),
            &parent.kind,
            parent.attrs.clone(),
            siblings,
        )?;
        let root = replace_at(&self.root, parent_path, value)?;
        self.accept(root, true)?;
        Ok(EditChange {
            selection: Selection {
                anchor: caret.clone(),
                focus: caret,
            },
            changed: true,
            text_patch: None,
        })
    }

    pub fn insert_marked(
        &mut self,
        sel: &Selection,
        text: &str,
        marks: &[Value],
    ) -> Result<EditChange, DocError> {
        if text.contains(['\r', '\n']) {
            return Err(DocError::UnsupportedContext);
        }
        if text.is_empty() && sel.anchor == sel.focus {
            return Ok(EditChange {
                selection: sel.clone(),
                changed: false,
                text_patch: None,
            });
        }
        // Fast path: if typing inside a single text node that already has the exact same marks,
        // delegate to `replace_text` to emit a single `text_patch` instead of fragmenting runs.
        if sel.anchor.id == sel.focus.id
            && let Some(path) = self.paths.get(sel.anchor.id.as_str())
            && let Ok(node) = node_at(&self.root, path)
            && node.kind == "text"
            && node
                .attrs
                .get_field("marks")
                .is_some_and(|m| m.structural_eq(&Value::list(marks.to_vec())))
        {
            return self.replace_text(sel, text);
        }
        let node = if text.is_empty() {
            None
        } else {
            Some(EditorNode::make(
                self.fresh(),
                "text",
                Value::record(vec![
                    ("text".to_owned(), Value::Text(text.to_owned())),
                    ("marks".to_owned(), Value::list(marks.to_vec())),
                ]),
                Vec::new(),
            )?)
        };
        self.replace_inline(sel, node)
    }

    pub fn replace_text(&mut self, sel: &Selection, text: &str) -> Result<EditChange, DocError> {
        if sel.anchor.id != sel.focus.id {
            if text.contains(['\r', '\n']) {
                return Err(DocError::UnsupportedContext);
            }
            let marks = self
                .paths
                .get(sel.anchor.id.as_str())
                .and_then(|p| node_at(&self.root, p).ok())
                .and_then(|n| n.attrs.get_field("marks"))
                .cloned()
                .unwrap_or_else(|| Value::list(Vec::new()));
            let inserted = if text.is_empty() {
                None
            } else {
                Some(EditorNode::make(
                    self.fresh(),
                    "text",
                    Value::record(vec![
                        ("text".to_owned(), Value::Text(text.to_owned())),
                        ("marks".to_owned(), marks),
                    ]),
                    Vec::new(),
                )?)
            };
            return self.replace_inline(sel, inserted);
        }
        let path = self
            .paths
            .get(sel.anchor.id.as_str())
            .ok_or(DocError::Selection)?
            .clone();
        let node = node_at(&self.root, &path)?.clone();
        if matches!(node.kind.as_str(), "image" | "reference" | "hard_break") {
            if text.contains(['\r', '\n']) {
                return Err(DocError::UnsupportedContext);
            }
            let inserted = if text.is_empty() {
                None
            } else {
                Some(EditorNode::make(
                    self.fresh(),
                    "text",
                    Value::record(vec![
                        ("text".to_owned(), Value::Text(text.to_owned())),
                        ("marks".to_owned(), Value::list(Vec::new())),
                    ]),
                    Vec::new(),
                )?)
            };
            return self.replace_inline(sel, inserted);
        }
        if !matches!(node.kind.as_str(), "text" | "code_block") {
            return self.insert_empty(sel, text);
        }
        if node.kind == "text" && text.contains(['\r', '\n']) {
            return Err(DocError::UnsupportedContext);
        }
        let normalized;
        let text = if node.kind == "code_block" && text.contains('\r') {
            normalized = text.replace("\r\n", "\n").replace('\r', "\n");
            normalized.as_str()
        } else {
            text
        };
        let previous = node
            .attrs
            .get_field("text")
            .and_then(Value::as_str)
            .unwrap_or("");
        let from = sel.anchor.offset.min(sel.focus.offset);
        let to = sel.anchor.offset.max(sel.focus.offset);
        let start = scalar_byte_offset(previous, from)?;
        let end = scalar_byte_offset(previous, to)?;
        let value = format!("{}{}{}", &previous[..start], text, &previous[end..]);
        let caret = Position {
            id: node.id.clone(),
            offset: from + text.chars().count(),
        };
        let next_sel = Selection {
            anchor: caret.clone(),
            focus: caret,
        };
        if value == previous {
            return Ok(EditChange {
                selection: next_sel,
                changed: false,
                text_patch: None,
            });
        }
        let mut attrs = node.attrs.clone();
        attrs.set_field("text", Value::Text(value.clone()));
        let next = EditorNode::make(node.id.clone(), &node.kind, attrs, Vec::new())?;
        let root = replace_at(&self.root, &path, next)?;
        self.accept(root, false)?;
        Ok(EditChange {
            selection: next_sel,
            changed: true,
            text_patch: Some((node.id.clone(), value)),
        })
    }

    fn insert_empty(&mut self, sel: &Selection, text: &str) -> Result<EditChange, DocError> {
        let path = self
            .paths
            .get(sel.anchor.id.as_str())
            .ok_or(DocError::Selection)?
            .clone();
        let node = node_at(&self.root, &path)?.clone();
        if sel.anchor.offset != 0
            || sel.focus.offset != 0
            || !node.children.is_empty()
            || !matches!(node.kind.as_str(), "paragraph" | "heading")
            || text.contains(['\r', '\n'])
        {
            return Err(DocError::UnsupportedContext);
        }
        if text.is_empty() {
            return Ok(EditChange {
                selection: sel.clone(),
                changed: false,
                text_patch: None,
            });
        }
        let id = self.fresh();
        let text_node = EditorNode::make(
            id.clone(),
            "text",
            Value::record(vec![
                ("text".to_owned(), Value::Text(text.to_owned())),
                ("marks".to_owned(), Value::list(Vec::new())),
            ]),
            Vec::new(),
        )?;
        let block = EditorNode::make(
            node.id.clone(),
            &node.kind,
            node.attrs.clone(),
            vec![text_node],
        )?;
        let root = replace_at(&self.root, &path, block)?;
        self.accept(root, true)?;
        let caret = Position {
            id,
            offset: text.chars().count(),
        };
        Ok(EditChange {
            selection: Selection {
                anchor: caret.clone(),
                focus: caret,
            },
            changed: true,
            text_patch: None,
        })
    }

    pub fn set_block(
        &mut self,
        position: &Position,
        kind: &str,
        level: Option<u8>,
    ) -> Result<EditChange, DocError> {
        if !matches!(kind, "paragraph" | "heading")
            || (kind == "heading" && !level.is_some_and(|n| (1..=6).contains(&n)))
        {
            return Err(DocError::InvalidInput);
        }
        let mut path = self
            .paths
            .get(position.id.as_str())
            .ok_or(DocError::Selection)?
            .clone();
        while !matches!(
            node_at(&self.root, &path)?.kind.as_str(),
            "paragraph" | "heading"
        ) {
            if path.pop().is_none() {
                return Err(DocError::UnsupportedContext);
            }
        }
        if path.is_empty() || node_at(&self.root, &path[..path.len() - 1])?.kind == "table_cell" {
            return Err(DocError::UnsupportedContext);
        }
        let node = node_at(&self.root, &path)?.clone();
        let attrs = if kind == "heading" {
            Value::record(vec![(
                "level".to_owned(),
                Value::Num(f64::from(level.unwrap())),
            )])
        } else {
            Value::record(Vec::new())
        };
        let changed = node.kind != kind || !node.attrs.structural_eq(&attrs);
        let replacement = EditorNode::make(node.id.clone(), kind, attrs, node.children.clone())?;
        let root = replace_at(&self.root, &path, replacement)?;
        self.accept(root, false)?;
        Ok(EditChange {
            selection: Selection {
                anchor: position.clone(),
                focus: position.clone(),
            },
            changed,
            text_patch: None,
        })
    }

    pub fn toggle_task(&mut self, id: &str) -> Result<EditChange, DocError> {
        let path = self.paths.get(id).ok_or(DocError::Selection)?.clone();
        let item = node_at(&self.root, &path)?.clone();
        if item.kind != "task_item" {
            return Err(DocError::UnsupportedContext);
        }
        let caret = first_leaf_pos(&item);
        let checked = item
            .attrs
            .get_field("checked")
            .and_then(Value::as_bool)
            .ok_or(DocError::InvalidInput)?;
        let mut attrs = item.attrs.clone();
        attrs.set_field("checked", Value::Bool(!checked));
        let next = EditorNode::make(item.id.clone(), &item.kind, attrs, item.children.clone())?;
        let root = replace_at(&self.root, &path, next)?;
        self.accept(root, false)?;
        Ok(EditChange {
            selection: Selection {
                anchor: caret.clone(),
                focus: caret,
            },
            changed: true,
            text_patch: None,
        })
    }

    pub fn insert_paragraph(&mut self, sel: &Selection) -> Result<EditChange, DocError> {
        let (path, from, to) = self.inline_span(sel)?;
        if path.is_empty() {
            return Err(DocError::UnsupportedContext);
        }
        let block = node_at(&self.root, &path)?.clone();
        let parent_path = &path[..path.len() - 1];
        let parent = node_at(&self.root, parent_path)?.clone();
        if parent.kind == "table_cell" {
            return Err(DocError::UnsupportedContext);
        }
        let total: usize = block.children.iter().map(|n| inline_len(n)).sum();
        if total == 0
            && (parent.kind == "blockquote"
                || (matches!(parent.kind.as_str(), "list_item" | "task_item")
                    && parent.children.len() == 1))
        {
            return self.exit_empty(&path);
        }
        let left = self.slice_runs(&block.children, 0, from)?;
        let mut right = self.slice_runs(&block.children, to, total)?;
        for node in &mut right {
            if left.iter().any(|n| n.id == node.id) {
                *node = EditorNode::make(
                    self.fresh(),
                    &node.kind,
                    node.attrs.clone(),
                    node.children.clone(),
                )?;
            }
        }
        let left = EditorNode::make(block.id.clone(), &block.kind, block.attrs.clone(), left)?;
        let right = EditorNode::make(self.fresh(), "paragraph", Value::record(Vec::new()), right)?;
        let caret = inline_position(&right, 0)?;
        let i = path[path.len() - 1];
        let (replace_path, replacement) =
            if matches!(parent.kind.as_str(), "list_item" | "task_item") {
                let list_path = &parent_path[..parent_path.len() - 1];
                let item_index = parent_path[parent_path.len() - 1];
                let mut a = parent.children[..i].to_vec();
                a.push(left);
                let mut b = vec![right];
                b.extend_from_slice(&parent.children[i + 1..]);
                let a = EditorNode::make(parent.id.clone(), &parent.kind, parent.attrs.clone(), a)?;
                let b_attrs = if parent.kind == "task_item" {
                    Value::record(vec![("checked".to_owned(), Value::Bool(false))])
                } else {
                    Value::record(Vec::new())
                };
                let b = EditorNode::make(self.fresh(), &parent.kind, b_attrs, b)?;
                let list = node_at(&self.root, list_path)?.clone();
                let mut items = list.children.clone();
                items.splice(item_index..=item_index, [a, b]);
                (
                    list_path.to_vec(),
                    EditorNode::make(list.id.clone(), &list.kind, list.attrs.clone(), items)?,
                )
            } else {
                let mut children = parent.children.clone();
                children.splice(i..=i, [left, right]);
                (
                    parent_path.to_vec(),
                    EditorNode::make(
                        parent.id.clone(),
                        &parent.kind,
                        parent.attrs.clone(),
                        children,
                    )?,
                )
            };
        let root = replace_at(&self.root, &replace_path, replacement)?;
        self.accept(root, true)?;
        Ok(EditChange {
            selection: Selection {
                anchor: caret.clone(),
                focus: caret,
            },
            changed: true,
            text_patch: None,
        })
    }

    fn exit_empty(&mut self, path: &[usize]) -> Result<EditChange, DocError> {
        let block = node_at(&self.root, path)?.clone();
        let parent_path = &path[..path.len() - 1];
        let quote = node_at(&self.root, parent_path)?.kind == "blockquote";
        let container_path = if quote {
            parent_path
        } else {
            &parent_path[..parent_path.len() - 1]
        };
        if container_path.is_empty() {
            return Err(DocError::UnsupportedContext);
        }
        let container = node_at(&self.root, container_path)?.clone();
        let outer_path = &container_path[..container_path.len() - 1];
        let outer = node_at(&self.root, outer_path)?.clone();
        let at_index = if quote {
            path[path.len() - 1]
        } else {
            parent_path[parent_path.len() - 1]
        };
        let mut replacement = Vec::new();
        if at_index > 0 {
            replacement.push(EditorNode::make(
                container.id.clone(),
                &container.kind,
                container.attrs.clone(),
                container.children[..at_index].to_vec(),
            )?);
        }
        replacement.push(EditorNode::make(
            block.id.clone(),
            "paragraph",
            Value::record(Vec::new()),
            Vec::new(),
        )?);
        if at_index + 1 < container.children.len() {
            let mut attrs = container.attrs.clone();
            if container.kind == "ordered_list" {
                let st = attrs
                    .get_field("start")
                    .and_then(Value::as_num)
                    .unwrap_or(1.0) as u64;
                attrs.set_field("start", Value::Num((st + at_index as u64 + 1) as f64));
            }
            let id = if at_index == 0 {
                container.id.clone()
            } else {
                self.fresh()
            };
            replacement.push(EditorNode::make(
                id,
                &container.kind,
                attrs,
                container.children[at_index + 1..].to_vec(),
            )?);
        }
        let mut siblings = outer.children.clone();
        let i = container_path[container_path.len() - 1];
        siblings.splice(i..=i, replacement);
        let val = EditorNode::make(outer.id.clone(), &outer.kind, outer.attrs.clone(), siblings)?;
        let root = replace_at(&self.root, outer_path, val)?;
        self.accept(root, true)?;
        let pos = Position {
            id: block.id.clone(),
            offset: 0,
        };
        Ok(EditChange {
            selection: Selection {
                anchor: pos.clone(),
                focus: pos,
            },
            changed: true,
            text_patch: None,
        })
    }

    pub fn toggle_container(
        &mut self,
        position: &Position,
        kind: &str,
    ) -> Result<EditChange, DocError> {
        if !["bullet_list", "ordered_list", "task_list", "blockquote"].contains(&kind) {
            return Err(DocError::InvalidInput);
        }
        let path = self.inline_path(position)?;
        if path.is_empty() {
            return Err(DocError::UnsupportedContext);
        }
        if (0..path.len())
            .any(|i| node_at(&self.root, &path[..i]).is_ok_and(|n| n.kind == "table_cell"))
        {
            return Err(DocError::UnsupportedContext);
        }
        let existing = (0..path.len()).rev().find(|i| {
            node_at(&self.root, &path[..*i]).is_ok_and(|n| {
                if kind == "blockquote" {
                    n.kind == kind
                } else {
                    matches!(
                        n.kind.as_str(),
                        "bullet_list" | "ordered_list" | "task_list"
                    )
                }
            })
        });
        let (replace_path, replacement) = if let Some(depth) = existing {
            if depth == 0 {
                return Err(DocError::UnsupportedContext);
            }
            let container_path = &path[..depth];
            let container = node_at(&self.root, container_path)?.clone();
            let parent_path = &path[..depth - 1];
            let parent = node_at(&self.root, parent_path)?.clone();
            let idx = path[depth - 1];
            let mut siblings = parent.children.clone();
            if container.kind == kind {
                let children = if kind == "blockquote" {
                    container.children.clone()
                } else {
                    container
                        .children
                        .iter()
                        .flat_map(|item| item.children.clone())
                        .collect()
                };
                siblings.splice(idx..=idx, children);
            } else {
                let mut items = Vec::new();
                for item in &container.children {
                    items.push(EditorNode::make(
                        item.id.clone(),
                        if kind == "task_list" {
                            "task_item"
                        } else {
                            "list_item"
                        },
                        if kind == "task_list" {
                            Value::record(vec![("checked".to_owned(), Value::Bool(false))])
                        } else {
                            Value::record(Vec::new())
                        },
                        item.children.clone(),
                    )?);
                }
                let attrs = if kind == "ordered_list" {
                    Value::record(vec![("start".to_owned(), Value::Num(1.0))])
                } else {
                    Value::record(Vec::new())
                };
                siblings[idx] = EditorNode::make(container.id.clone(), kind, attrs, items)?;
            }
            (
                parent_path.to_vec(),
                EditorNode::make(
                    parent.id.clone(),
                    &parent.kind,
                    parent.attrs.clone(),
                    siblings,
                )?,
            )
        } else {
            let block = node_at(&self.root, &path)?.clone();
            let children = if kind == "blockquote" {
                vec![block]
            } else {
                vec![EditorNode::make(
                    self.fresh(),
                    if kind == "task_list" {
                        "task_item"
                    } else {
                        "list_item"
                    },
                    if kind == "task_list" {
                        Value::record(vec![("checked".to_owned(), Value::Bool(false))])
                    } else {
                        Value::record(Vec::new())
                    },
                    vec![block],
                )?]
            };
            let attrs = if kind == "ordered_list" {
                Value::record(vec![("start".to_owned(), Value::Num(1.0))])
            } else {
                Value::record(Vec::new())
            };
            (
                path.clone(),
                EditorNode::make(self.fresh(), kind, attrs, children)?,
            )
        };
        let root = replace_at(&self.root, &replace_path, replacement)?;
        self.accept(root, true)?;
        Ok(EditChange {
            selection: Selection {
                anchor: position.clone(),
                focus: position.clone(),
            },
            changed: true,
            text_patch: None,
        })
    }

    pub fn mark(
        &mut self,
        sel: &Selection,
        tag: &str,
        value: Option<Value>,
        policy: &LinkPolicy,
    ) -> Result<EditChange, DocError> {
        if !MARK_ORDER.contains(&tag) {
            return Err(DocError::InvalidInput);
        }
        let checked_val = match value {
            Some(v) if tag == "link" => Some(validate_editor_link(&v, policy)?),
            Some(v) if !v.is_null() => return Err(DocError::InvalidInput),
            other => other,
        };
        if sel.anchor.id != sel.focus.id {
            return self.mark_many(sel, tag, checked_val);
        }
        let path = self
            .paths
            .get(sel.anchor.id.as_str())
            .ok_or(DocError::Selection)?
            .clone();
        let node = node_at(&self.root, &path)?.clone();
        if node.kind != "text" || path.is_empty() {
            return Err(DocError::UnsupportedContext);
        }
        let text = node
            .attrs
            .get_field("text")
            .and_then(Value::as_str)
            .unwrap_or("");
        let from = sel.anchor.offset.min(sel.focus.offset);
        let to = sel.anchor.offset.max(sel.focus.offset);
        let start = scalar_byte_offset(text, from)?;
        let end = scalar_byte_offset(text, to)?;
        if start == end {
            return Ok(EditChange {
                selection: sel.clone(),
                changed: false,
                text_patch: None,
            });
        }
        if tag == "code" && checked_val.is_some() && text[start..end].contains(['\r', '\n']) {
            return Err(DocError::UnsupportedContext);
        }
        let old_marks = node
            .attrs
            .get_field("marks")
            .and_then(Value::as_list)
            .unwrap_or(&[]);
        let new_marks = apply_mark_to_list(old_marks, tag, checked_val.as_ref());
        if Value::list(new_marks.clone()).structural_eq(&Value::list(old_marks.to_vec())) {
            return Ok(EditChange {
                selection: sel.clone(),
                changed: false,
                text_patch: None,
            });
        }
        let mut runs = Vec::new();
        if start > 0 {
            runs.push(EditorNode::make(
                node.id.clone(),
                "text",
                Value::record(vec![
                    ("text".to_owned(), Value::Text(text[..start].to_owned())),
                    ("marks".to_owned(), Value::list(old_marks.to_vec())),
                ]),
                Vec::new(),
            )?);
        }
        let middle = if start == 0 {
            node.id.clone()
        } else {
            self.fresh()
        };
        runs.push(EditorNode::make(
            middle.clone(),
            "text",
            Value::record(vec![
                ("text".to_owned(), Value::Text(text[start..end].to_owned())),
                ("marks".to_owned(), Value::list(new_marks)),
            ]),
            Vec::new(),
        )?);
        if end < text.len() {
            runs.push(EditorNode::make(
                self.fresh(),
                "text",
                Value::record(vec![
                    ("text".to_owned(), Value::Text(text[end..].to_owned())),
                    ("marks".to_owned(), Value::list(old_marks.to_vec())),
                ]),
                Vec::new(),
            )?);
        }
        let parent_path = &path[..path.len() - 1];
        let parent = node_at(&self.root, parent_path)?.clone();
        let mut children = parent.children.clone();
        children.splice(path[path.len() - 1]..=path[path.len() - 1], runs);
        let replacement = EditorNode::make(
            parent.id.clone(),
            &parent.kind,
            parent.attrs.clone(),
            children,
        )?;
        let root = replace_at(&self.root, parent_path, replacement)?;
        self.accept(root, true)?;
        Ok(EditChange {
            selection: Selection {
                anchor: Position {
                    id: middle.clone(),
                    offset: 0,
                },
                focus: Position {
                    id: middle,
                    offset: to - from,
                },
            },
            changed: true,
            text_patch: None,
        })
    }

    fn mark_many(
        &mut self,
        sel: &Selection,
        tag: &str,
        checked_val: Option<Value>,
    ) -> Result<EditChange, DocError> {
        let a = self
            .paths
            .get(sel.anchor.id.as_str())
            .ok_or(DocError::Selection)?
            .clone();
        let b = self
            .paths
            .get(sel.focus.id.as_str())
            .ok_or(DocError::Selection)?
            .clone();
        let reversed = (a.clone(), sel.anchor.offset) > (b.clone(), sel.focus.offset);
        let (start, end, first, last) = if reversed {
            (&b, &a, &sel.focus, &sel.anchor)
        } else {
            (&a, &b, &sel.anchor, &sel.focus)
        };
        let mut selected: IndexedMap<String, (usize, usize)> = IndexedMap::new();
        for (id, path) in self.paths.iter() {
            if path < start || path > end {
                continue;
            }
            let node = node_at(&self.root, path)?;
            if node.kind != "text" {
                continue;
            }
            let text = node
                .attrs
                .get_field("text")
                .and_then(Value::as_str)
                .unwrap_or("");
            let from = if id == &first.id { first.offset } else { 0 };
            let to = if id == &last.id {
                last.offset
            } else {
                text.chars().count()
            };
            scalar_byte_offset(text, from)?;
            scalar_byte_offset(text, to)?;
            if from < to {
                selected.insert(id.clone(), (from, to));
            }
        }
        let mut mapped: IndexedMap<String, (Position, Position)> = IndexedMap::new();
        fn walk(
            model: &mut EditorModel,
            node: &Arc<EditorNode>,
            selected: &IndexedMap<String, (usize, usize)>,
            tag: &str,
            checked_val: Option<&Value>,
            mapped: &mut IndexedMap<String, (Position, Position)>,
        ) -> Result<Vec<Arc<EditorNode>>, DocError> {
            if let Some(&(from, to)) = selected.get(node.id.as_str()) {
                let text = node
                    .attrs
                    .get_field("text")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let start = scalar_byte_offset(text, from)?;
                let end = scalar_byte_offset(text, to)?;
                if tag == "code" && checked_val.is_some() && text[start..end].contains(['\r', '\n'])
                {
                    return Err(DocError::UnsupportedContext);
                }
                let old_marks = node
                    .attrs
                    .get_field("marks")
                    .and_then(Value::as_list)
                    .unwrap_or(&[]);
                let new_marks = apply_mark_to_list(old_marks, tag, checked_val);
                if Value::list(new_marks.clone()).structural_eq(&Value::list(old_marks.to_vec())) {
                    mapped.insert(
                        node.id.clone(),
                        (
                            Position {
                                id: node.id.clone(),
                                offset: from,
                            },
                            Position {
                                id: node.id.clone(),
                                offset: to,
                            },
                        ),
                    );
                    return Ok(vec![node.clone()]);
                }
                let mut out = Vec::new();
                if start > 0 {
                    out.push(EditorNode::make(
                        node.id.clone(),
                        "text",
                        Value::record(vec![
                            ("text".to_owned(), Value::Text(text[..start].to_owned())),
                            ("marks".to_owned(), Value::list(old_marks.to_vec())),
                        ]),
                        Vec::new(),
                    )?);
                }
                let middle = if start == 0 {
                    node.id.clone()
                } else {
                    model.fresh()
                };
                out.push(EditorNode::make(
                    middle.clone(),
                    "text",
                    Value::record(vec![
                        ("text".to_owned(), Value::Text(text[start..end].to_owned())),
                        ("marks".to_owned(), Value::list(new_marks)),
                    ]),
                    Vec::new(),
                )?);
                if end < text.len() {
                    out.push(EditorNode::make(
                        model.fresh(),
                        "text",
                        Value::record(vec![
                            ("text".to_owned(), Value::Text(text[end..].to_owned())),
                            ("marks".to_owned(), Value::list(old_marks.to_vec())),
                        ]),
                        Vec::new(),
                    )?);
                }
                mapped.insert(
                    node.id.clone(),
                    (
                        Position {
                            id: middle.clone(),
                            offset: 0,
                        },
                        Position {
                            id: middle,
                            offset: to - from,
                        },
                    ),
                );
                return Ok(out);
            }
            let mut children = Vec::new();
            for ch in &node.children {
                children.extend(walk(model, ch, selected, tag, checked_val, mapped)?);
            }
            if children.len() == node.children.len()
                && children
                    .iter()
                    .zip(&node.children)
                    .all(|(x, y)| Arc::ptr_eq(x, y))
            {
                return Ok(vec![node.clone()]);
            }
            Ok(vec![EditorNode::make(
                node.id.clone(),
                &node.kind,
                node.attrs.clone(),
                children,
            )?])
        }
        let previous = self.root.clone();
        let root = walk(
            self,
            &previous,
            &selected,
            tag,
            checked_val.as_ref(),
            &mut mapped,
        )?
        .remove(0);
        let changed = !Arc::ptr_eq(&root, &previous);
        let s_pos = mapped
            .get(first.id.as_str())
            .map(|p| p.0.clone())
            .unwrap_or_else(|| first.clone());
        let e_pos = mapped
            .get(last.id.as_str())
            .map(|p| p.1.clone())
            .unwrap_or_else(|| last.clone());
        self.accept(root, changed)?;
        Ok(EditChange {
            selection: if reversed {
                Selection {
                    anchor: e_pos,
                    focus: s_pos,
                }
            } else {
                Selection {
                    anchor: s_pos,
                    focus: e_pos,
                }
            },
            changed,
            text_patch: None,
        })
    }

    pub fn delete(&mut self, sel: &Selection, backward: bool) -> Result<EditChange, DocError> {
        if sel.anchor != sel.focus {
            return self.replace_text(sel, "");
        }
        if let Some(path) = self.paths.get(sel.anchor.id.as_str()).cloned() {
            let node = node_at(&self.root, &path)?;
            if node.kind == "code_block" {
                let text = node
                    .attrs
                    .get_field("text")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let off = sel.anchor.offset;
                scalar_byte_offset(text, off)?;
                let mut range = sel.clone();
                if backward && off > 0 {
                    range.anchor.offset -= 1;
                } else if !backward && off < text.chars().count() {
                    range.focus.offset += 1;
                }
                return self.replace_text(&range, "");
            }
        }
        let (path, offset, _) = self.inline_span(sel)?;
        let block = node_at(&self.root, &path)?.clone();
        let total: usize = block.children.iter().map(|n| inline_len(n)).sum();
        if (backward && offset > 0) || (!backward && offset < total) {
            let from = if backward { offset - 1 } else { offset };
            let to = if backward { offset } else { offset + 1 };
            return self.replace_inline(
                &Selection {
                    anchor: inline_position(&block, from)?,
                    focus: inline_position(&block, to)?,
                },
                None,
            );
        }
        if path.is_empty() {
            return Err(DocError::UnsupportedContext);
        }
        let parent_path = &path[..path.len() - 1];
        let parent = node_at(&self.root, parent_path)?.clone();
        let i = path[path.len() - 1];
        let other = if backward {
            i.checked_sub(1)
        } else {
            (i + 1 < parent.children.len()).then_some(i + 1)
        };
        let Some(other) = other else {
            return Ok(EditChange {
                selection: sel.clone(),
                changed: false,
                text_patch: None,
            });
        };
        if !matches!(
            parent.children[other].kind.as_str(),
            "paragraph" | "heading"
        ) {
            return Err(DocError::UnsupportedContext);
        }
        let start = i.min(other);
        let a = &parent.children[start];
        let b = &parent.children[start + 1];
        let caret_offset: usize = a.children.iter().map(|n| inline_len(n)).sum();
        let mut children = a.children.clone();
        children.extend(b.children.clone());
        let joined = EditorNode::make(a.id.clone(), &a.kind, a.attrs.clone(), children)?;
        let caret = inline_position(&joined, caret_offset)?;
        let mut siblings = parent.children.clone();
        siblings.splice(start..=start + 1, [joined]);
        let replacement = EditorNode::make(
            parent.id.clone(),
            &parent.kind,
            parent.attrs.clone(),
            siblings,
        )?;
        let root = replace_at(&self.root, parent_path, replacement)?;
        self.accept(root, true)?;
        Ok(EditChange {
            selection: Selection {
                anchor: caret.clone(),
                focus: caret,
            },
            changed: true,
            text_patch: None,
        })
    }

    pub fn insert_break(&mut self, sel: &Selection) -> Result<EditChange, DocError> {
        let (path, _, _) = self.inline_span(sel)?;
        if node_at(&self.root, &path)?.kind == "heading"
            || (0..path.len())
                .any(|i| node_at(&self.root, &path[..i]).is_ok_and(|n| n.kind == "table_cell"))
        {
            return Err(DocError::UnsupportedContext);
        }
        let node = EditorNode::make(self.fresh(), "hard_break", Value::Null, Vec::new())?;
        self.replace_inline(sel, Some(node))
    }

    pub fn insert_image(
        &mut self,
        sel: &Selection,
        key: &str,
        alt: &str,
    ) -> Result<EditChange, DocError> {
        if key.len() > DOC_KEY_BYTES || alt.len() > DOC_TEXT_BYTES {
            return Err(DocError::LimitExceeded);
        }
        let node = EditorNode::make(
            self.fresh(),
            "image",
            Value::record(vec![
                ("resource_key".to_owned(), Value::Text(key.to_owned())),
                ("alt".to_owned(), Value::Text(alt.to_owned())),
                ("caption".to_owned(), Value::Null),
            ]),
            Vec::new(),
        )?;
        self.replace_inline(sel, Some(node))
    }

    pub fn insert_reference(
        &mut self,
        sel: &Selection,
        key: &str,
        label: &str,
    ) -> Result<EditChange, DocError> {
        if key.len() > DOC_KEY_BYTES || label.len() > DOC_LABEL_BYTES {
            return Err(DocError::LimitExceeded);
        }
        let node = EditorNode::make(
            self.fresh(),
            "reference",
            Value::record(vec![
                ("reference_key".to_owned(), Value::Text(key.to_owned())),
                ("label".to_owned(), Value::Text(label.to_owned())),
            ]),
            Vec::new(),
        )?;
        self.replace_inline(sel, Some(node))
    }

    fn empty_cell(&mut self, header: bool) -> Result<Arc<EditorNode>, DocError> {
        let p = EditorNode::make(
            self.fresh(),
            "paragraph",
            Value::record(Vec::new()),
            Vec::new(),
        )?;
        EditorNode::make(
            self.fresh(),
            "table_cell",
            Value::record(vec![("header".to_owned(), Value::Bool(header))]),
            vec![p],
        )
    }

    fn empty_row(&mut self, cols: usize, header: bool) -> Result<Arc<EditorNode>, DocError> {
        let mut cells = Vec::with_capacity(cols);
        for _ in 0..cols {
            cells.push(self.empty_cell(header)?);
        }
        EditorNode::make(self.fresh(), "table_row", Value::record(Vec::new()), cells)
    }

    pub fn insert_table(
        &mut self,
        position: &Position,
        rows: usize,
        columns: usize,
    ) -> Result<EditChange, DocError> {
        if rows == 0 || columns == 0 {
            return Err(DocError::InvalidInput);
        }
        if rows > DOC_ROWS || columns > DOC_COLUMNS {
            return Err(DocError::LimitExceeded);
        }
        let path = self.inline_path(position)?;
        if path.is_empty()
            || (0..path.len())
                .any(|i| node_at(&self.root, &path[..i]).is_ok_and(|n| n.kind == "table_cell"))
        {
            return Err(DocError::UnsupportedContext);
        }
        let mut children = Vec::with_capacity(rows);
        for r in 0..rows {
            children.push(self.empty_row(columns, r == 0)?);
        }
        let table = EditorNode::make(self.fresh(), "table", Value::record(Vec::new()), children)?;
        let caret = first_leaf_pos(&table.children[usize::from(rows > 1)].children[0]);
        let parent_path = &path[..path.len() - 1];
        let parent = node_at(&self.root, parent_path)?.clone();
        let mut siblings = parent.children.clone();
        let i = path[path.len() - 1];
        if siblings[i].children.is_empty() {
            siblings[i] = table;
        } else {
            siblings.insert(i + 1, table);
        }
        let replacement = EditorNode::make(
            parent.id.clone(),
            &parent.kind,
            parent.attrs.clone(),
            siblings,
        )?;
        let root = replace_at(&self.root, parent_path, replacement)?;
        self.accept(root, true)?;
        Ok(EditChange {
            selection: Selection {
                anchor: caret.clone(),
                focus: caret,
            },
            changed: true,
            text_patch: None,
        })
    }

    pub fn table_command(
        &mut self,
        position: &Position,
        cmd: TableCmd,
    ) -> Result<EditChange, DocError> {
        let path = self
            .paths
            .get(position.id.as_str())
            .ok_or(DocError::Selection)?
            .clone();
        let depth = (0..=path.len())
            .rev()
            .find(|i| node_at(&self.root, &path[..*i]).is_ok_and(|n| n.kind == "table"))
            .ok_or(DocError::UnsupportedContext)?;
        let table_path = &path[..depth];
        let table = node_at(&self.root, table_path)?.clone();
        let row = *path.get(depth).ok_or(DocError::Selection)?;
        let col = *path.get(depth + 1).ok_or(DocError::Selection)?;
        let width = table.children[0].children.len();
        let remove = cmd == TableCmd::DeleteTable
            || (cmd == TableCmd::DeleteRow && table.children.len() == 1)
            || (cmd == TableCmd::DeleteColumn && width == 1);
        let replacement = if remove {
            EditorNode::make(
                self.fresh(),
                "paragraph",
                Value::record(Vec::new()),
                Vec::new(),
            )?
        } else {
            let mut rows = table.children.clone();
            match cmd {
                TableCmd::AddRowAfter => {
                    if rows.len() == DOC_ROWS {
                        return Err(DocError::LimitExceeded);
                    }
                    rows.insert(row + 1, self.empty_row(width, false)?);
                }
                TableCmd::DeleteRow => {
                    rows.remove(row);
                }
                TableCmd::AddColumnAfter | TableCmd::DeleteColumn => {
                    if cmd == TableCmd::AddColumnAfter && width == DOC_COLUMNS {
                        return Err(DocError::LimitExceeded);
                    }
                    for (idx, r) in rows.iter_mut().enumerate() {
                        let mut cells = r.children.clone();
                        if cmd == TableCmd::AddColumnAfter {
                            cells.insert(col + 1, self.empty_cell(idx == 0)?);
                        } else {
                            cells.remove(col);
                        }
                        *r = EditorNode::make(
                            r.id.clone(),
                            "table_row",
                            Value::record(Vec::new()),
                            cells,
                        )?;
                    }
                }
                TableCmd::DeleteTable => unreachable!(),
            }
            for (idx, r) in rows.iter_mut().enumerate() {
                let want_header = idx == 0;
                if r.children.iter().any(|c| {
                    c.attrs.get_field("header").and_then(Value::as_bool) != Some(want_header)
                }) {
                    let mut cells = Vec::with_capacity(r.children.len());
                    for c in &r.children {
                        cells.push(EditorNode::make(
                            c.id.clone(),
                            "table_cell",
                            Value::record(vec![("header".to_owned(), Value::Bool(want_header))]),
                            c.children.clone(),
                        )?);
                    }
                    *r = EditorNode::make(
                        r.id.clone(),
                        "table_row",
                        Value::record(Vec::new()),
                        cells,
                    )?;
                }
            }
            EditorNode::make(table.id.clone(), "table", Value::record(Vec::new()), rows)?
        };
        let caret = if remove {
            first_leaf_pos(&replacement)
        } else {
            let r = row.min(replacement.children.len() - 1);
            let c = col.min(replacement.children[r].children.len() - 1);
            first_leaf_pos(&replacement.children[r].children[c])
        };
        let root = replace_at(&self.root, table_path, replacement)?;
        self.accept(root, true)?;
        Ok(EditChange {
            selection: Selection {
                anchor: caret.clone(),
                focus: caret,
            },
            changed: true,
            text_patch: None,
        })
    }
}

fn apply_mark_to_list(old: &[Value], tag: &str, val: Option<&Value>) -> Vec<Value> {
    let mut marks: Vec<Value> = old
        .iter()
        .filter(|m| m.get_field("tag").and_then(Value::as_str) != Some(tag))
        .cloned()
        .collect();
    if let Some(v) = val {
        marks.push(Value::variant(tag, v.clone()));
    }
    marks.sort_by_key(|m| {
        let t = m.get_field("tag").and_then(Value::as_str).unwrap_or("");
        MARK_ORDER.iter().position(|&k| k == t).unwrap_or(5)
    });
    marks
}

fn validate_editor_link(v: &Value, policy: &LinkPolicy) -> Result<Value, DocError> {
    let mut lv = v.clone();
    let mut budget = WireBudget::default();
    validate_link(&mut lv, policy, &mut budget, true)?;
    Ok(lv)
}

// ============================================================================
// Editor Session Protocol (faithful port of editor_session.rs)
// ============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Fingerprint {
    digest: [u8; 32],
    bytes: usize,
}

#[derive(Clone, Debug)]
struct Receipt {
    sequence: u64,
    document: Fingerprint,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SessionUpdate {
    Unchanged,
    Acknowledged,
    Replace,
    ResetExplicit,
    ResetSessionChanged,
    Conflict,
    InvalidAck,
    ExpiredAck,
    StaleOwner,
    InvalidInput,
}

#[derive(Clone, Debug)]
struct EditorSession {
    session: String,
    incarnation: String,
    revision: u64,
    reset_epoch: u64,
    sequence: u64,
    acknowledged: u64,
    document: Fingerprint,
    receipts: VecDeque<Receipt>,
}

impl EditorSession {
    fn new(
        session: String,
        incarnation: String,
        revision: u64,
        reset_epoch: u64,
        document: Fingerprint,
    ) -> Result<Self, SessionUpdate> {
        if session.is_empty()
            || session.len() > EDITOR_ID_BYTES
            || incarnation.is_empty()
            || incarnation.len() > EDITOR_ID_BYTES
            || document.bytes > DOC_WIRE_BYTES
        {
            return Err(SessionUpdate::InvalidInput);
        }
        Ok(Self {
            session,
            incarnation,
            revision,
            reset_epoch,
            sequence: 0,
            acknowledged: 0,
            document,
            receipts: VecDeque::new(),
        })
    }

    fn dirty(&self) -> bool {
        self.sequence > self.acknowledged
    }

    fn edited(&mut self, doc: Fingerprint) -> Result<u64, DocError> {
        if doc.bytes > DOC_WIRE_BYTES {
            return Err(DocError::LimitExceeded);
        }
        let next = self
            .sequence
            .checked_add(1)
            .ok_or(DocError::LimitExceeded)?;
        self.sequence = next;
        self.document = doc;
        Ok(next)
    }

    fn published(&mut self, seq: u64, doc: Fingerprint) {
        if self.receipts.back().is_some_and(|r| r.sequence == seq) {
            return;
        }
        if self.receipts.len() == EDITOR_RECEIPTS {
            self.receipts.pop_front();
        }
        self.receipts.push_back(Receipt {
            sequence: seq,
            document: doc,
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn update(
        &mut self,
        session: &str,
        revision: u64,
        reset_epoch: u64,
        ack: Option<(&str, u64)>,
        document: Fingerprint,
        fresh_incarnation: String,
    ) -> SessionUpdate {
        if session.is_empty() || session.len() > EDITOR_ID_BYTES || document.bytes > DOC_WIRE_BYTES
        {
            return SessionUpdate::InvalidInput;
        }
        let new_session = session != self.session;
        if !new_session && reset_epoch < self.reset_epoch {
            return SessionUpdate::InvalidInput;
        }
        if new_session || reset_epoch > self.reset_epoch {
            if fresh_incarnation == self.incarnation {
                return SessionUpdate::InvalidInput;
            }
            return match Self::new(
                session.to_owned(),
                fresh_incarnation,
                revision,
                reset_epoch,
                document,
            ) {
                Ok(next) => {
                    *self = next;
                    if new_session {
                        SessionUpdate::ResetSessionChanged
                    } else {
                        SessionUpdate::ResetExplicit
                    }
                }
                Err(e) => e,
            };
        }
        if let Some((inc, seq)) = ack {
            if inc != self.incarnation {
                return SessionUpdate::StaleOwner;
            }
            if revision <= self.revision || seq <= self.acknowledged {
                return SessionUpdate::Unchanged;
            }
            if seq > self.sequence {
                return SessionUpdate::InvalidAck;
            }
            let Some(receipt) = self.receipts.iter().find(|r| r.sequence == seq) else {
                return SessionUpdate::ExpiredAck;
            };
            if receipt.document != document {
                return SessionUpdate::InvalidAck;
            }
            self.revision = revision;
            self.acknowledged = seq;
            return SessionUpdate::Acknowledged;
        }
        if revision <= self.revision {
            return SessionUpdate::Unchanged;
        }
        if document == self.document {
            self.revision = revision;
            return SessionUpdate::Unchanged;
        }
        if self.dirty() {
            return SessionUpdate::Conflict;
        }
        self.revision = revision;
        self.document = document;
        self.receipts.clear();
        SessionUpdate::Replace
    }
}

// ============================================================================
// Editor Controller & Mounted Editor Session
// ============================================================================

#[derive(Clone, Debug)]
struct HistoryEntry {
    model: EditorModel,
    selection: Selection,
    pending_marks: Option<Vec<Value>>,
}

#[derive(Clone, Debug)]
struct MountedEditor {
    actor_idx: usize,
    editor_id: String,
    node_id: u32,
    attachment_generation: String,
    incarnation_counter: u64,
    editable: bool,
    session: EditorSession,
    model: EditorModel,
    selected: Selection,
    pending_marks: Option<Vec<Value>>,
    undo: Vec<HistoryEntry>,
    redo: Vec<HistoryEntry>,
    dedup_epoch: u64,
    dedup: Vec<(String, String, Value)>, // (request_id, fingerprint, reply)
    dirty_snapshot: bool,
    link_policy: LinkPolicy,
}

impl MountedEditor {
    fn toolbar_state(&self) -> Value {
        let info = self
            .model
            .context(&self.selected)
            .unwrap_or(SelectionContext {
                marks: Vec::new(),
                block_kind: "paragraph".to_owned(),
                in_table: false,
            });
        let marks = self.pending_marks.as_ref().unwrap_or(&info.marks);
        let mark_names: Vec<Value> = marks
            .iter()
            .filter_map(|m| {
                let t = m.get_field("tag").and_then(Value::as_str)?;
                (t != "link").then(|| Value::Text(t.to_owned()))
            })
            .collect();
        let link_active = marks
            .iter()
            .any(|m| m.get_field("tag").and_then(Value::as_str) == Some("link"));
        Value::record(vec![
            ("marks".to_owned(), Value::list(mark_names)),
            ("link_active".to_owned(), Value::Bool(link_active)),
            ("block_kind".to_owned(), Value::Text(info.block_kind)),
            ("in_table".to_owned(), Value::Bool(info.in_table)),
            ("can_undo".to_owned(), Value::Bool(!self.undo.is_empty())),
            ("can_redo".to_owned(), Value::Bool(!self.redo.is_empty())),
            (
                "sequence".to_owned(),
                Value::Text(self.session.sequence.to_string()),
            ),
            (
                "dedup_epoch".to_owned(),
                Value::Text(self.dedup_epoch.to_string()),
            ),
        ])
    }

    fn envelope(&self, tag: &str, value: Value) -> Value {
        Value::record(vec![
            (
                "session_id".to_owned(),
                Value::Text(self.session.session.clone()),
            ),
            (
                "attachment_generation".to_owned(),
                Value::Text(self.attachment_generation.clone()),
            ),
            (
                "incarnation".to_owned(),
                Value::Text(self.session.incarnation.clone()),
            ),
            ("event".to_owned(), Value::variant(tag, value)),
        ])
    }

    fn selection_envelope(&self) -> Value {
        self.envelope("selection", self.toolbar_state())
    }

    fn reset_envelope(&self, reason: &str) -> Value {
        self.envelope(
            "reset",
            Value::record(vec![
                (
                    "reset_epoch".to_owned(),
                    Value::Text(self.session.reset_epoch.to_string()),
                ),
                (
                    "sequence".to_owned(),
                    Value::Text(self.session.sequence.to_string()),
                ),
                ("reason".to_owned(), Value::Text(reason.to_owned())),
            ]),
        )
    }

    fn rejected_envelope(&self, reason: &str) -> Value {
        self.envelope(
            "rejected",
            Value::record(vec![("reason".to_owned(), Value::Text(reason.to_owned()))]),
        )
    }

    fn execute_command(
        &mut self,
        cmd_tag: &str,
        cmd_val: &Value,
        selection: Option<Selection>,
    ) -> Result<(EditChange, bool), DocError> {
        if !self.editable {
            return Err(DocError::ReadOnly);
        }
        let target_sel = selection.unwrap_or_else(|| self.selected.clone());
        let ctx = self.model.context(&target_sel)?;
        let before_sel = self.selected.clone();
        let before_marks = self.pending_marks.clone();
        if target_sel != self.selected {
            self.pending_marks = None;
        }
        self.selected = target_sel.clone();
        let prev_entry = HistoryEntry {
            model: self.model.clone(),
            selection: self.selected.clone(),
            pending_marks: self.pending_marks.clone(),
        };
        let mut next = self.model.clone();
        let mut next_marks = self.pending_marks.clone();
        let mut next_undo = self.undo.clone();
        let mut next_redo = self.redo.clone();
        let mut history_reset = false;

        let result: Result<EditChange, DocError> = (|| match cmd_tag {
            "undo" | "redo" => {
                let source = if cmd_tag == "undo" {
                    &self.undo
                } else {
                    &self.redo
                };
                let Some(restored) = source.last().cloned() else {
                    return Ok(EditChange {
                        selection: self.selected.clone(),
                        changed: false,
                        text_patch: None,
                    });
                };
                next = restored.model;
                next_marks = restored.pending_marks;
                if cmd_tag == "undo" {
                    next_undo.pop();
                    next_redo.push(prev_entry.clone());
                } else {
                    next_redo.pop();
                    next_undo.push(prev_entry.clone());
                }
                Ok(EditChange {
                    selection: restored.selection,
                    changed: true,
                    text_patch: None,
                })
            }
            "toggle_strong" | "toggle_emphasis" | "toggle_strike" | "toggle_code" | "set_link"
            | "remove_link" => {
                let mark = match cmd_tag {
                    "set_link" | "remove_link" => "link",
                    "toggle_strong" => "strong",
                    "toggle_emphasis" => "emphasis",
                    "toggle_strike" => "strike",
                    _ => "code",
                };
                let active_marks = next_marks.as_deref().unwrap_or(&ctx.marks);
                let existing = active_marks
                    .iter()
                    .any(|m| m.get_field("tag").and_then(Value::as_str) == Some(mark));
                let val_opt =
                    if cmd_tag == "remove_link" || (cmd_tag.starts_with("toggle_") && existing) {
                        None
                    } else if cmd_tag == "set_link" {
                        Some(cmd_val.clone())
                    } else {
                        Some(Value::Null)
                    };
                if target_sel.anchor == target_sel.focus {
                    let checked = match val_opt {
                        Some(ref v) if mark == "link" => {
                            Some(validate_editor_link(v, &self.link_policy)?)
                        }
                        other => other,
                    };
                    next_marks = Some(apply_mark_to_list(active_marks, mark, checked.as_ref()));
                    Ok(EditChange {
                        selection: target_sel.clone(),
                        changed: false,
                        text_patch: None,
                    })
                } else {
                    next.mark(&target_sel, mark, val_opt, &self.link_policy)
                }
            }
            "insert_text" => {
                let text = cmd_val
                    .get_field("text")
                    .and_then(Value::as_str)
                    .ok_or(DocError::InvalidInput)?;
                if text.len() > DOC_TEXT_BYTES {
                    return Err(DocError::LimitExceeded);
                }
                if ctx.block_kind == "code_block" {
                    let norm = text.replace("\r\n", "\n").replace('\r', "\n");
                    next.replace_text(&target_sel, &norm)
                } else {
                    let norm = text.replace("\r\n", "\n").replace('\r', "\n");
                    let lines: Vec<&str> = norm.split('\n').collect();
                    if lines.len() > DOC_NODES {
                        return Err(DocError::LimitExceeded);
                    }
                    let mut cur_sel = target_sel.clone();
                    let mut any_changed = false;
                    let mut last_patch = None;
                    for (i, line) in lines.iter().enumerate() {
                        if i > 0 {
                            let ch = next.insert_paragraph(&cur_sel)?;
                            cur_sel = ch.selection;
                            any_changed = true;
                        }
                        let ch = if let Some(ref pm) = next_marks {
                            next.insert_marked(&cur_sel, line, pm)?
                        } else {
                            next.replace_text(&cur_sel, line)?
                        };
                        cur_sel = ch.selection;
                        any_changed |= ch.changed;
                        last_patch = ch.text_patch;
                    }
                    Ok(EditChange {
                        selection: cur_sel,
                        changed: any_changed,
                        text_patch: if lines.len() == 1 { last_patch } else { None },
                    })
                }
            }
            "insert_paragraph" => {
                if ctx.block_kind == "code_block" {
                    next.replace_text(&target_sel, "\n")
                } else {
                    next.insert_paragraph(&target_sel)
                }
            }
            "insert_break" => next.insert_break(&target_sel),
            "toggle_task" => {
                let id = cmd_val
                    .get_field("id")
                    .and_then(Value::as_str)
                    .ok_or(DocError::InvalidInput)?;
                next.toggle_task(id)
            }
            "delete_backward" | "delete_forward" => {
                next.delete(&target_sel, cmd_tag == "delete_backward")
            }
            "delete_selection" => next.replace_text(&target_sel, ""),
            "paragraph" => next.set_block(&target_sel.anchor, "paragraph", None),
            "heading" => {
                let lvl =
                    parse_u64_field(cmd_val.get_field("level")).ok_or(DocError::InvalidInput)?;
                let lvl = u8::try_from(lvl).map_err(|_| DocError::InvalidInput)?;
                next.set_block(&target_sel.anchor, "heading", Some(lvl))
            }
            "bullet_list" | "ordered_list" | "task_list" | "blockquote" => {
                next.toggle_container(&target_sel.anchor, cmd_tag)
            }
            "insert_table" => {
                let rows = parse_u64_field(cmd_val.get_field("rows"))
                    .ok_or(DocError::InvalidInput)? as usize;
                let cols = parse_u64_field(cmd_val.get_field("columns"))
                    .ok_or(DocError::InvalidInput)? as usize;
                next.insert_table(&target_sel.anchor, rows, cols)
            }
            "add_row_after" => next.table_command(&target_sel.anchor, TableCmd::AddRowAfter),
            "add_column_after" => next.table_command(&target_sel.anchor, TableCmd::AddColumnAfter),
            "delete_row" => next.table_command(&target_sel.anchor, TableCmd::DeleteRow),
            "delete_column" => next.table_command(&target_sel.anchor, TableCmd::DeleteColumn),
            "delete_table" => next.table_command(&target_sel.anchor, TableCmd::DeleteTable),
            "insert_image" => {
                if !cmd_val.get_field("caption").is_none_or(Value::is_null) {
                    return Err(DocError::UnsupportedContext);
                }
                let key = cmd_val
                    .get_field("resource_key")
                    .and_then(Value::as_str)
                    .ok_or(DocError::InvalidInput)?;
                let alt = cmd_val
                    .get_field("alt")
                    .and_then(Value::as_str)
                    .ok_or(DocError::InvalidInput)?;
                next.insert_image(&target_sel, key, alt)
            }
            "insert_reference" => {
                let key = cmd_val
                    .get_field("reference_key")
                    .and_then(Value::as_str)
                    .ok_or(DocError::InvalidInput)?;
                let label = cmd_val
                    .get_field("label")
                    .and_then(Value::as_str)
                    .ok_or(DocError::InvalidInput)?;
                next.insert_reference(&target_sel, key, label)
            }
            _ => Err(DocError::UnsupportedContext),
        })();

        match result {
            Ok(change) => {
                if change.changed && cmd_tag != "undo" && cmd_tag != "redo" {
                    next_undo.push(prev_entry);
                    next_redo.clear();
                    if next_undo.len() > EDITOR_HISTORY_ENTRIES {
                        let drop = next_undo.len() - EDITOR_HISTORY_ENTRIES;
                        next_undo.drain(0..drop);
                    }
                    let hist_bytes: usize =
                        next_undo.iter().map(|e| e.model.accounting_bytes()).sum();
                    if hist_bytes > EDITOR_HISTORY_BYTES {
                        next_undo.clear();
                        history_reset = true;
                    }
                }
                self.model = next;
                self.selected = change.selection.clone();
                self.pending_marks = next_marks;
                self.undo = next_undo;
                self.redo = next_redo;
                Ok((change, history_reset))
            }
            Err(e) => {
                self.selected = before_sel;
                self.pending_marks = before_marks;
                Err(e)
            }
        }
    }
}

fn parse_u64_field(v: Option<&Value>) -> Option<u64> {
    match v? {
        Value::Text(s) => s.parse::<u64>().ok(),
        Value::Num(n) if n.is_finite() && *n >= 0.0 && n.fract() == 0.0 => Some(*n as u64),
        _ => None,
    }
}

fn problem_reply(code: &str, retry: &str, message: &str) -> Value {
    Value::variant(
        "Error",
        Value::record(vec![
            ("code".to_owned(), Value::Text(code.to_owned())),
            ("retry".to_owned(), Value::Text(retry.to_owned())),
            ("message".to_owned(), Value::Text(message.to_owned())),
        ]),
    )
}

// ============================================================================
// Actor-Scoped Document Engine & `actor_doc_call` Dispatcher
// ============================================================================

const MAX_DOC_HANDLE_ID: u64 = (1u64 << 53) - 1;

fn parse_handle_id(val: &Value) -> Option<u64> {
    let h = val.get_field("$doc_handle").and_then(Value::as_num)?;
    if !h.is_finite() || h < 1.0 || h.fract() != 0.0 || h > crate::value::MAX_SAFE_INT_F64 {
        return None;
    }
    Some(h as u64)
}

fn parse_actor_idx(req: &Value) -> Option<usize> {
    let n = req.get_field("actor_idx").and_then(Value::as_num)?;
    if !n.is_finite() || n < 0.0 || n.fract() != 0.0 || n > crate::value::MAX_SAFE_INT_F64 {
        return None;
    }
    usize::try_from(n as u64).ok()
}

#[derive(Clone, Default)]
pub struct DocEngine {
    next_handle: u64,
    next_attachment_gen: u64,
    docs: IndexedMap<u64, (usize, WireDoc)>,
    doc_handles_by_actor: IndexedMap<usize, VecDeque<u64>>,
    texts: IndexedMap<u64, (usize, String, String)>, // handle -> (actor_idx, text, digest_hex)
    text_handles_by_actor: IndexedMap<usize, VecDeque<u64>>,
    editors: IndexedMap<(usize, String), MountedEditor>,
}

impl DocEngine {
    pub fn new() -> Self {
        Self {
            next_handle: 1,
            next_attachment_gen: 1,
            docs: IndexedMap::new(),
            doc_handles_by_actor: IndexedMap::new(),
            texts: IndexedMap::new(),
            text_handles_by_actor: IndexedMap::new(),
            editors: IndexedMap::new(),
        }
    }

    pub fn clear(&mut self) {
        self.docs.clear();
        self.doc_handles_by_actor.clear();
        self.texts.clear();
        self.text_handles_by_actor.clear();
        self.editors.clear();
    }

    fn alloc_handle(&mut self) -> Result<u64, DocError> {
        let id = self.next_handle;
        if id == 0 || id >= MAX_DOC_HANDLE_ID {
            return Err(DocError::LimitExceeded);
        }
        let next = self
            .next_handle
            .checked_add(1)
            .ok_or(DocError::LimitExceeded)?;
        self.next_handle = next;
        Ok(id)
    }

    pub fn store_doc(
        &mut self,
        actor_idx: usize,
        kind: &str,
        doc: WireDoc,
    ) -> Result<Value, DocError> {
        let id = self.alloc_handle()?;
        let queue = self.doc_handles_by_actor.get_or_insert_default(actor_idx);
        while queue.len() >= DOC_MAX_RETAINED_HANDLES {
            if let Some(oldest) = queue.pop_front() {
                self.docs.remove(&oldest);
            }
        }
        queue.push_back(id);
        let digest = doc.digest_hex.clone();
        let node_count = doc.node_count;
        self.docs.insert(id, (actor_idx, doc));
        Ok(Value::record(vec![
            ("$doc_handle".to_owned(), Value::Num(id as f64)),
            ("$doc_kind".to_owned(), Value::Text(kind.to_owned())),
            ("digest".to_owned(), Value::Text(digest)),
            ("node_count".to_owned(), Value::Num(node_count as f64)),
        ]))
    }

    pub fn store_text(&mut self, actor_idx: usize, text: String) -> Result<Value, DocError> {
        let id = self.alloc_handle()?;
        let queue = self.text_handles_by_actor.get_or_insert_default(actor_idx);
        while queue.len() >= DOC_MAX_RETAINED_HANDLES {
            if let Some(oldest) = queue.pop_front() {
                self.texts.remove(&oldest);
            }
        }
        queue.push_back(id);
        let digest = sha256_hex(text.as_bytes());
        let len = text.chars().count();
        self.texts.insert(id, (actor_idx, text, digest.clone()));
        Ok(Value::record(vec![
            ("$doc_handle".to_owned(), Value::Num(id as f64)),
            ("$doc_kind".to_owned(), Value::Text("doc_text".to_owned())),
            ("digest".to_owned(), Value::Text(digest)),
            ("length".to_owned(), Value::Num(len as f64)),
        ]))
    }

    pub fn get_doc_by_handle(&self, actor_idx: usize, handle: u64) -> Option<&WireDoc> {
        self.docs
            .get(&handle)
            .and_then(|(owner, d)| (*owner == actor_idx).then_some(d))
    }

    pub fn get_text_by_handle(&self, actor_idx: usize, handle: u64) -> Option<&str> {
        self.texts
            .get(&handle)
            .and_then(|(owner, s, _)| (*owner == actor_idx).then_some(s.as_str()))
    }

    pub fn resolve_doc(
        &self,
        actor_idx: usize,
        val: &Value,
        policy: &LinkPolicy,
        enforce_policy: bool,
    ) -> Result<WireDoc, DocError> {
        if val.get_field("$doc_handle").is_some() {
            let id = parse_handle_id(val).ok_or(DocError::InvalidInput)?;
            return self
                .docs
                .get(&id)
                .and_then(|(owner, d)| (*owner == actor_idx).then(|| d.clone()))
                .ok_or(DocError::InvalidInput);
        }
        decode_wire_value(val, policy, enforce_policy)
    }

    pub fn resolve_text(&self, actor_idx: usize, val: &Value) -> Result<String, DocError> {
        if val.get_field("$doc_handle").is_some() {
            let id = parse_handle_id(val).ok_or(DocError::InvalidInput)?;
            return self
                .texts
                .get(&id)
                .and_then(|(owner, s, _)| (*owner == actor_idx).then(|| s.clone()))
                .ok_or(DocError::InvalidInput);
        }
        val.as_str()
            .map(str::to_owned)
            .ok_or(DocError::InvalidInput)
    }

    /// Builtin `document_outline(doc)` — works on `$doc_handle` (owned by `actor_idx`),
    /// raw WireDocument, and legacy synthetic handle records carrying an `"outline"` field.
    pub fn eval_outline(&self, actor_idx: usize, val: &Value) -> Value {
        if val.get_field("$doc_handle").is_some() {
            if let Some(id) = parse_handle_id(val)
                && let Some((owner, doc)) = self.docs.get(&id)
            {
                return if *owner == actor_idx {
                    extract_outline(&doc.normalized)
                } else {
                    Value::list(Vec::new())
                };
            }
            if let Some(o) = val.get_field("outline") {
                return o.clone();
            }
            return Value::list(Vec::new());
        }
        if val.get_field("root").is_some()
            && val.get_field("nodes").and_then(Value::as_list).is_some()
        {
            return extract_outline(val);
        }
        val.get_field("outline")
            .cloned()
            .unwrap_or_else(|| Value::list(Vec::new()))
    }

    /// Builtin `document_range_valid(doc, revision, range)` — works on `$doc_handle`
    /// (owned by `actor_idx`), raw WireDocument, and legacy synthetic handle records.
    pub fn eval_range_valid(
        &self,
        actor_idx: usize,
        doc_val: &Value,
        revision: &str,
        range: &Value,
    ) -> bool {
        if doc_val.get_field("$doc_handle").is_some() {
            if let Some(id) = parse_handle_id(doc_val)
                && let Some((owner, doc)) = self.docs.get(&id)
            {
                return *owner == actor_idx
                    && build_doc_index(&doc.normalized)
                        .is_some_and(|idx| range_bounds(&idx, revision, range).is_some());
            }
            // Only allow legacy synthetic handle fallback when explicit `nodes` map is present;
            // stale/foreign `$doc_handle` records fail closed.
            if doc_val.get_field("nodes").is_some() {
                return legacy_range_valid(doc_val, revision, range);
            }
            return false;
        }
        if doc_val.get_field("root").is_some()
            && doc_val
                .get_field("nodes")
                .and_then(Value::as_list)
                .is_some()
        {
            return build_doc_index(doc_val)
                .is_some_and(|idx| range_bounds(&idx, revision, range).is_some());
        }
        legacy_range_valid(doc_val, revision, range)
    }

    /// Dispatches a JSON request from `actor_doc_call(len)` and returns a JSON response string.
    pub fn handle_call_json(&mut self, raw_json: &str) -> Result<String, i32> {
        self.handle_call_json_for_actor(raw_json, None)
    }

    /// Dispatches a doc-engine JSON call while enforcing that `actor_idx`
    /// matches `expected_actor` when running in isolated per-actor mode.
    pub fn handle_call_json_for_actor(
        &mut self,
        raw_json: &str,
        expected_actor: Option<usize>,
    ) -> Result<String, i32> {
        let req = parse_json(raw_json).map_err(|_| crate::ir_bin::ERR_JSON_PARSE)?;
        if let Some(expected) = expected_actor
            && parse_actor_idx(&req) != Some(expected)
        {
            return Err(crate::ir_bin::ERR_INVALID_TAG);
        }
        let op = req.get_field("op").and_then(Value::as_str).unwrap_or("");
        let resp = match op {
            "document_parse" => self.op_document_parse(&req),
            "document_export" => self.op_document_export(&req),
            "doc_read" => self.op_doc_read(&req),
            "reader_prepare" => self.op_reader_prepare(&req),
            "reader_range_text" => self.op_reader_range_text(&req),
            "editor_sync" => self.op_editor_sync(&req),
            "editor_input" => self.op_editor_input(&req),
            "editor_selection" => self.op_editor_selection(&req),
            "editor_flush" => self.op_editor_flush(&req),
            "editor_command" => self.op_editor_command(&req),
            "editor_state" => self.op_editor_state(&req),
            "editor_dispose" => self.op_editor_dispose(&req),
            _ => Value::record(vec![
                ("ok".to_owned(), Value::Bool(false)),
                (
                    "error".to_owned(),
                    Value::Text(format!("unknown doc op: {op}")),
                ),
            ]),
        };
        Ok(resp.to_json_string())
    }

    fn op_document_parse(&mut self, req: &Value) -> Value {
        let Some(actor_idx) = parse_actor_idx(req) else {
            return Value::record(vec![(
                "reply".to_owned(),
                problem_reply("invalid_input", "never", "Missing or invalid actor_idx."),
            )]);
        };
        let policy = LinkPolicy::from_value(req.get_field("link_policy"));
        let references = req
            .get_field("references")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let fmt_str = req
            .get_field("format")
            .and_then(Value::as_str)
            .unwrap_or("markdown");
        let source_val = req.get_field("source").unwrap_or(&Value::Null);
        let reply = (|| -> Result<Value, DocError> {
            let fmt = DocFormat::parse_str(fmt_str)?;
            let source = self.resolve_text(actor_idx, source_val)?;
            let parsed = parse_markdown(&source, fmt, references, &policy)?;
            let handle = self.store_doc(actor_idx, "document", parsed.doc)?;
            let warnings =
                Value::list(parsed.warnings.iter().map(ParseWarning::to_value).collect());
            Ok(Value::variant(
                "Ok",
                Value::record(vec![
                    ("document".to_owned(), handle),
                    ("warnings".to_owned(), warnings),
                    (
                        "omitted_warnings".to_owned(),
                        Value::Text(parsed.omitted_warnings.to_string()),
                    ),
                ]),
            ))
        })()
        .unwrap_or_else(|e| {
            let code = if e == DocError::LimitExceeded {
                "limit_exceeded"
            } else {
                "invalid_input"
            };
            let msg = if e == DocError::LimitExceeded {
                "Document limit exceeded."
            } else {
                "Document could not be converted."
            };
            problem_reply(code, "never", msg)
        });
        Value::record(vec![("reply".to_owned(), reply)])
    }

    fn op_document_export(&mut self, req: &Value) -> Value {
        let Some(actor_idx) = parse_actor_idx(req) else {
            return Value::record(vec![(
                "reply".to_owned(),
                problem_reply("invalid_input", "never", "Missing or invalid actor_idx."),
            )]);
        };
        let policy = LinkPolicy::from_value(req.get_field("link_policy"));
        let references = req
            .get_field("references")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let fmt_str = req
            .get_field("format")
            .and_then(Value::as_str)
            .unwrap_or("markdown");
        let doc_val = req.get_field("document").unwrap_or(&Value::Null);
        match (|| -> Result<(Value, String), DocError> {
            let fmt = DocFormat::parse_str(fmt_str)?;
            let doc = self.resolve_doc(actor_idx, doc_val, &policy, false)?;
            let exported = export_markdown(&doc, fmt, references, &policy)?;
            let handle = self.store_text(actor_idx, exported.clone())?;
            let reply = Value::variant("Ok", Value::record(vec![("text".to_owned(), handle)]));
            Ok((reply, exported))
        })() {
            Ok((reply, raw_text)) => Value::record(vec![
                ("reply".to_owned(), reply),
                ("raw_text".to_owned(), Value::Text(raw_text)),
            ]),
            Err(e) => {
                let code = if e == DocError::LimitExceeded {
                    "limit_exceeded"
                } else {
                    "invalid_input"
                };
                let msg = if e == DocError::LimitExceeded {
                    "Document limit exceeded."
                } else {
                    "Document could not be converted."
                };
                Value::record(vec![(
                    "reply".to_owned(),
                    problem_reply(code, "never", msg),
                )])
            }
        }
    }

    fn op_doc_read(&self, req: &Value) -> Value {
        let Some(actor_idx) = parse_actor_idx(req) else {
            return Value::record(vec![
                ("ok".to_owned(), Value::Bool(false)),
                ("error".to_owned(), Value::Text("invalid_input".to_owned())),
            ]);
        };
        let val = req.get_field("value").unwrap_or(&Value::Null);
        if val.get_field("$doc_handle").is_some() {
            let Some(id) = parse_handle_id(val) else {
                return Value::record(vec![
                    ("ok".to_owned(), Value::Bool(false)),
                    ("error".to_owned(), Value::Text("stale_handle".to_owned())),
                ]);
            };
            if let Some((owner, doc)) = self.docs.get(&id)
                && *owner == actor_idx
            {
                let kind = val
                    .get_field("$doc_kind")
                    .and_then(Value::as_str)
                    .unwrap_or("document");
                return Value::record(vec![
                    ("ok".to_owned(), Value::Bool(true)),
                    ("kind".to_owned(), Value::Text(kind.to_owned())),
                    ("wire".to_owned(), doc.normalized.clone()),
                    ("digest".to_owned(), Value::Text(doc.digest_hex.clone())),
                    ("node_count".to_owned(), Value::Num(doc.node_count as f64)),
                ]);
            }
            if let Some((owner, text, digest)) = self.texts.get(&id)
                && *owner == actor_idx
            {
                return Value::record(vec![
                    ("ok".to_owned(), Value::Bool(true)),
                    ("kind".to_owned(), Value::Text("doc_text".to_owned())),
                    ("text".to_owned(), Value::Text(text.clone())),
                    ("digest".to_owned(), Value::Text(digest.clone())),
                ]);
            }
            return Value::record(vec![
                ("ok".to_owned(), Value::Bool(false)),
                ("error".to_owned(), Value::Text("stale_handle".to_owned())),
            ]);
        }
        if let Some(s) = val.as_str() {
            return Value::record(vec![
                ("ok".to_owned(), Value::Bool(true)),
                ("kind".to_owned(), Value::Text("doc_text".to_owned())),
                ("text".to_owned(), Value::Text(s.to_owned())),
            ]);
        }
        if val.get_field("root").is_some() && val.get_field("nodes").is_some() {
            return Value::record(vec![
                ("ok".to_owned(), Value::Bool(true)),
                ("kind".to_owned(), Value::Text("document".to_owned())),
                ("wire".to_owned(), val.clone()),
            ]);
        }
        Value::record(vec![
            ("ok".to_owned(), Value::Bool(false)),
            ("error".to_owned(), Value::Text("invalid_input".to_owned())),
        ])
    }

    fn op_reader_prepare(&self, req: &Value) -> Value {
        let Some(actor_idx) = parse_actor_idx(req) else {
            return Value::record(vec![
                ("ok".to_owned(), Value::Bool(false)),
                (
                    "error".to_owned(),
                    Value::Text("invalid_document".to_owned()),
                ),
            ]);
        };
        let policy = LinkPolicy::from_value(req.get_field("link_policy"));
        let doc_val = req.get_field("document").unwrap_or(&Value::Null);
        let enforce_links = !policy.external_hosts.is_empty() || !policy.routes.is_empty();
        let doc = match self.resolve_doc(actor_idx, doc_val, &policy, enforce_links) {
            Ok(d) => d,
            Err(_) => {
                return Value::record(vec![
                    ("ok".to_owned(), Value::Bool(false)),
                    (
                        "error".to_owned(),
                        Value::Text("invalid_document".to_owned()),
                    ),
                ]);
            }
        };
        let Some(idx) = build_doc_index(&doc.normalized) else {
            return Value::record(vec![
                ("ok".to_owned(), Value::Bool(false)),
                ("error".to_owned(), Value::Text("index_failed".to_owned())),
            ]);
        };
        let outline = extract_outline(&doc.normalized);
        let leaves = Value::list(
            idx.leaves
                .iter()
                .map(|l| {
                    let mut fields = vec![
                        ("id".to_owned(), Value::Text(l.id.clone())),
                        ("start".to_owned(), Value::Num(l.start as f64)),
                        ("length".to_owned(), Value::Num(l.length as f64)),
                    ];
                    if let Some(t) = &l.text {
                        fields.push(("text".to_owned(), Value::Text(t.clone())));
                    }
                    if l.atomic {
                        fields.push(("atomic".to_owned(), Value::Bool(true)));
                    }
                    if l.empty {
                        fields.push(("empty".to_owned(), Value::Bool(true)));
                    }
                    Value::record(fields)
                })
                .collect(),
        );
        let separators = Value::list(
            idx.separators
                .iter()
                .map(|&s| Value::Num(s as f64))
                .collect(),
        );
        let rev = req
            .get_field("revision")
            .and_then(Value::as_str)
            .unwrap_or("");
        let mut out_decs = Vec::new();
        if let Some(decs) = req.get_field("decorations").and_then(Value::as_list) {
            let mut seen_keys = IndexedSet::new();
            for d in decs {
                let Some(key) = d.get_field("key").and_then(Value::as_str) else {
                    continue;
                };
                if key.is_empty()
                    || key.len() > READER_REVISION_BYTES
                    || !seen_keys.insert(key.to_owned())
                {
                    continue;
                }
                let class = d.get_field("class").and_then(Value::as_str).unwrap_or("");
                let Some(range) = d.get_field("range") else {
                    continue;
                };
                if let Some((start, end)) = range_bounds(&idx, rev, range) {
                    out_decs.push(Value::record(vec![
                        ("key".to_owned(), Value::Text(key.to_owned())),
                        ("class".to_owned(), Value::Text(class.to_owned())),
                        ("range".to_owned(), range.clone()),
                        ("start".to_owned(), Value::Num(start as f64)),
                        ("end".to_owned(), Value::Num(end as f64)),
                    ]));
                }
            }
        }
        let scroll_valid = req
            .get_field("scroll")
            .filter(|v| !v.is_null())
            .is_some_and(|sc| {
                let sc_rev = sc
                    .get_field("revision")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let sc_node = sc.get_field("node").and_then(Value::as_str).unwrap_or("");
                let sc_req = sc
                    .get_field("request")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                !sc_req.is_empty() && sc_rev == rev && idx.all.contains(sc_node)
            });

        Value::record(vec![
            ("ok".to_owned(), Value::Bool(true)),
            ("wire".to_owned(), doc.normalized),
            ("node_count".to_owned(), Value::Num(doc.node_count as f64)),
            ("digest".to_owned(), Value::Text(doc.digest_hex)),
            ("outline".to_owned(), outline),
            ("leaves".to_owned(), leaves),
            ("separators".to_owned(), separators),
            ("decorations".to_owned(), Value::list(out_decs)),
            ("scroll_valid".to_owned(), Value::Bool(scroll_valid)),
        ])
    }

    fn op_reader_range_text(&self, req: &Value) -> Value {
        let Some(actor_idx) = parse_actor_idx(req) else {
            return Value::record(vec![
                ("ok".to_owned(), Value::Bool(false)),
                ("valid".to_owned(), Value::Bool(false)),
            ]);
        };
        let policy = LinkPolicy::from_value(req.get_field("link_policy"));
        let doc_val = req.get_field("document").unwrap_or(&Value::Null);
        let rev = req
            .get_field("revision")
            .and_then(Value::as_str)
            .unwrap_or("");
        let start = req.get_field("start").cloned().unwrap_or(Value::Null);
        let end = req.get_field("end").cloned().unwrap_or(Value::Null);
        let Ok(doc) = self.resolve_doc(actor_idx, doc_val, &policy, false) else {
            return Value::record(vec![
                ("ok".to_owned(), Value::Bool(false)),
                ("valid".to_owned(), Value::Bool(false)),
            ]);
        };
        let Some(idx) = build_doc_index(&doc.normalized) else {
            return Value::record(vec![
                ("ok".to_owned(), Value::Bool(false)),
                ("valid".to_owned(), Value::Bool(false)),
            ]);
        };
        // Normalize direction if anchor > focus.
        let pos_abs = |p: &Value| -> Option<usize> {
            let nid = p.get_field("node").and_then(Value::as_str)?;
            let off = p.get_field("offset").and_then(Value::as_num)? as usize;
            Some(*idx.offsets.get(nid)? + off)
        };
        let (a_abs, b_abs) = match (pos_abs(&start), pos_abs(&end)) {
            (Some(a), Some(b)) => (a, b),
            _ => {
                return Value::record(vec![
                    ("ok".to_owned(), Value::Bool(true)),
                    ("valid".to_owned(), Value::Bool(false)),
                ]);
            }
        };
        let (norm_start, norm_end) = if a_abs <= b_abs {
            (start, end)
        } else {
            (end, start)
        };
        let range = Value::record(vec![
            ("revision".to_owned(), Value::Text(rev.to_owned())),
            ("start".to_owned(), norm_start),
            ("end".to_owned(), norm_end),
        ]);
        let Some((s_off, e_off)) = range_bounds(&idx, rev, &range) else {
            return Value::record(vec![
                ("ok".to_owned(), Value::Bool(true)),
                ("valid".to_owned(), Value::Bool(false)),
            ]);
        };
        let text = range_text(&idx, s_off, e_off);
        Value::record(vec![
            ("ok".to_owned(), Value::Bool(true)),
            ("valid".to_owned(), Value::Bool(true)),
            ("range".to_owned(), range),
            ("text".to_owned(), text.map_or(Value::Null, Value::Text)),
        ])
    }

    fn op_editor_sync(&mut self, req: &Value) -> Value {
        let Some(actor_idx) = parse_actor_idx(req) else {
            return Value::record(vec![
                ("ok".to_owned(), Value::Bool(false)),
                ("error".to_owned(), Value::Text("invalid_input".to_owned())),
                ("events".to_owned(), Value::list(Vec::new())),
            ]);
        };
        let editor_id = req
            .get_field("editor_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let editor_key = (actor_idx, editor_id.clone());
        let node_id = req
            .get_field("node_id")
            .and_then(Value::as_num)
            .unwrap_or(0.0) as u32;
        let policy = LinkPolicy::from_value(req.get_field("link_policy"));
        let Some(input) = req.get_field("input") else {
            return Value::record(vec![
                ("ok".to_owned(), Value::Bool(false)),
                ("error".to_owned(), Value::Text("missing_input".to_owned())),
                ("events".to_owned(), Value::list(Vec::new())),
            ]);
        };
        let session_id = input
            .get_field("session_id")
            .and_then(Value::as_str)
            .unwrap_or("default")
            .to_owned();
        let revision = parse_u64_field(input.get_field("revision")).unwrap_or(0);
        let reset_epoch = parse_u64_field(input.get_field("reset_epoch")).unwrap_or(0);
        let editable = input
            .get_field("editable")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let ack_seq = parse_u64_field(input.get_field("ack_sequence"));
        let ack_inc = input
            .get_field("ack_incarnation")
            .and_then(Value::as_str)
            .map(str::to_owned);
        if ack_seq.is_some() != ack_inc.is_some() {
            let events = self
                .editors
                .get(&editor_key)
                .map(|ed| vec![ed.rejected_envelope("schema")])
                .unwrap_or_default();
            return Value::record(vec![
                ("ok".to_owned(), Value::Bool(false)),
                ("error".to_owned(), Value::Text("invalid_ack".to_owned())),
                ("events".to_owned(), Value::list(events)),
            ]);
        }
        let ack = match (ack_inc.as_deref(), ack_seq) {
            (Some(inc), Some(seq)) => Some((inc, seq)),
            _ => None,
        };
        let doc_val = input.get_field("document").unwrap_or(&Value::Null);
        let doc = match self.resolve_doc(actor_idx, doc_val, &policy, false) {
            Ok(d) => d,
            Err(_) => {
                return Value::record(vec![
                    ("ok".to_owned(), Value::Bool(false)),
                    (
                        "error".to_owned(),
                        Value::Text("invalid_document".to_owned()),
                    ),
                    ("events".to_owned(), Value::list(Vec::new())),
                ]);
            }
        };
        let fp = Fingerprint {
            digest: doc.digest,
            bytes: doc.canonical.len(),
        };

        if let Some(ed) = self.editors.get_mut(&editor_key) {
            let Some(next_inc) = ed.incarnation_counter.checked_add(1) else {
                return Value::record(vec![
                    ("ok".to_owned(), Value::Bool(false)),
                    (
                        "error".to_owned(),
                        Value::Text("COUNTER_OVERFLOW".to_owned()),
                    ),
                    ("events".to_owned(), Value::list(Vec::new())),
                ]);
            };
            ed.node_id = node_id;
            ed.editable = editable;
            ed.link_policy = policy;
            let fresh_inc = format!("editor:{}:{next_inc}", ed.attachment_generation);
            let upd = ed
                .session
                .update(&session_id, revision, reset_epoch, ack, fp, fresh_inc);
            let mut events = Vec::new();
            let mut action = "noop";
            match upd {
                SessionUpdate::ResetExplicit | SessionUpdate::ResetSessionChanged => {
                    ed.incarnation_counter = next_inc;
                    if let Ok(model) = EditorModel::from_wire_doc(&doc) {
                        let first = model.first_position();
                        ed.model = model;
                        ed.selected = Selection {
                            anchor: first.clone(),
                            focus: first,
                        };
                        ed.pending_marks = None;
                        ed.undo.clear();
                        ed.redo.clear();
                        ed.dedup.clear();
                        ed.dedup_epoch = 0;
                        ed.dirty_snapshot = false;
                        action = "present";
                        let reason = if upd == SessionUpdate::ResetSessionChanged {
                            "session_changed"
                        } else {
                            "explicit_reset"
                        };
                        events.push(ed.reset_envelope(reason));
                        events.push(ed.selection_envelope());
                    }
                }
                SessionUpdate::Replace => {
                    if let Ok(model) = EditorModel::from_wire_doc(&doc) {
                        let first = model.first_position();
                        ed.model = model;
                        ed.selected = Selection {
                            anchor: first.clone(),
                            focus: first,
                        };
                        ed.pending_marks = None;
                        ed.undo.clear();
                        ed.redo.clear();
                        ed.dirty_snapshot = false;
                        action = "present";
                        events.push(ed.selection_envelope());
                    }
                }
                SessionUpdate::Acknowledged | SessionUpdate::Unchanged => {}
                SessionUpdate::Conflict => {
                    events.push(ed.envelope(
                        "conflict",
                        Value::record(vec![
                            (
                                "incoming_revision".to_owned(),
                                Value::Text(revision.to_string()),
                            ),
                            (
                                "local_sequence".to_owned(),
                                Value::Text(ed.session.sequence.to_string()),
                            ),
                        ]),
                    ));
                }
                SessionUpdate::InvalidAck | SessionUpdate::ExpiredAck => {
                    let reason = if upd == SessionUpdate::InvalidAck {
                        "invalid_ack"
                    } else {
                        "ack_expired"
                    };
                    events.push(ed.envelope(
                        "ack_rejected",
                        Value::record(vec![
                            ("reason".to_owned(), Value::Text(reason.to_owned())),
                            (
                                "latest_sequence".to_owned(),
                                Value::Text(ed.session.sequence.to_string()),
                            ),
                        ]),
                    ));
                    ed.dirty_snapshot = true;
                }
                SessionUpdate::StaleOwner => {
                    events.push(ed.rejected_envelope("stale_command"));
                }
                SessionUpdate::InvalidInput => {
                    events.push(ed.rejected_envelope("schema"));
                }
            }
            let mut fields = vec![
                ("ok".to_owned(), Value::Bool(true)),
                ("action".to_owned(), Value::Text(action.to_owned())),
                ("editable".to_owned(), Value::Bool(ed.editable)),
                (
                    "incarnation".to_owned(),
                    Value::Text(ed.session.incarnation.clone()),
                ),
                ("events".to_owned(), Value::list(events)),
            ];
            if action == "present" {
                fields.push(("wire".to_owned(), ed.model.wire()));
                fields.push(("selection".to_owned(), ed.selected.to_value()));
            }
            return Value::record(fields);
        }

        // Initial mount!
        let Ok(model) = EditorModel::from_wire_doc(&doc) else {
            return Value::record(vec![
                ("ok".to_owned(), Value::Bool(false)),
                (
                    "error".to_owned(),
                    Value::Text("invalid_document".to_owned()),
                ),
                ("events".to_owned(), Value::list(Vec::new())),
            ]);
        };
        let Some(next_attach_gen) = self.next_attachment_gen.checked_add(1) else {
            return Value::record(vec![
                ("ok".to_owned(), Value::Bool(false)),
                ("error".to_owned(), Value::Text("limit_exceeded".to_owned())),
                ("events".to_owned(), Value::list(Vec::new())),
            ]);
        };
        let attach = self.next_attachment_gen.to_string();
        self.next_attachment_gen = next_attach_gen;
        let inc = format!("editor:{attach}:1");
        let Ok(session) = EditorSession::new(session_id, inc.clone(), revision, reset_epoch, fp)
        else {
            return Value::record(vec![
                ("ok".to_owned(), Value::Bool(false)),
                (
                    "error".to_owned(),
                    Value::Text("invalid_session".to_owned()),
                ),
                ("events".to_owned(), Value::list(Vec::new())),
            ]);
        };
        let first = model.first_position();
        let selected = Selection {
            anchor: first.clone(),
            focus: first,
        };
        let ed = MountedEditor {
            actor_idx,
            editor_id: editor_id.clone(),
            node_id,
            attachment_generation: attach,
            incarnation_counter: 1,
            editable,
            session,
            model,
            selected,
            pending_marks: None,
            undo: Vec::new(),
            redo: Vec::new(),
            dedup_epoch: 0,
            dedup: Vec::new(),
            dirty_snapshot: false,
            link_policy: policy,
        };
        let wire = ed.model.wire();
        let sel_val = ed.selected.to_value();
        let events = vec![ed.reset_envelope("initial"), ed.selection_envelope()];
        self.editors.insert(editor_key, ed);
        Value::record(vec![
            ("ok".to_owned(), Value::Bool(true)),
            ("action".to_owned(), Value::Text("present".to_owned())),
            ("wire".to_owned(), wire),
            ("selection".to_owned(), sel_val),
            ("editable".to_owned(), Value::Bool(editable)),
            ("incarnation".to_owned(), Value::Text(inc)),
            ("events".to_owned(), Value::list(events)),
        ])
    }

    fn emit_changed_snapshot(&mut self, key: &(usize, String)) -> Result<Option<Value>, DocError> {
        let Some(ed) = self.editors.get(key) else {
            return Ok(None);
        };
        let snap = ed.model.snapshot()?;
        let fp = Fingerprint {
            digest: snap.digest,
            bytes: snap.canonical.len(),
        };
        let actor_idx = ed.actor_idx;
        let handle = self.store_doc(actor_idx, "document_value", snap)?;
        let ed = self.editors.get_mut(key).expect("editor exists");
        let seq = ed.session.sequence;
        ed.session.document = fp;
        ed.session.published(seq, fp);
        ed.dirty_snapshot = false;
        let ev = ed.envelope(
            "changed",
            Value::record(vec![
                (
                    "session_id".to_owned(),
                    Value::Text(ed.session.session.clone()),
                ),
                (
                    "base_revision".to_owned(),
                    Value::Text(ed.session.revision.to_string()),
                ),
                ("sequence".to_owned(), Value::Text(seq.to_string())),
                ("document".to_owned(), handle),
            ]),
        );
        Ok(Some(ev))
    }

    fn op_editor_input(&mut self, req: &Value) -> Value {
        let Some(actor_idx) = parse_actor_idx(req) else {
            return Value::record(vec![
                ("ok".to_owned(), Value::Bool(false)),
                ("changed".to_owned(), Value::Bool(false)),
                ("events".to_owned(), Value::list(Vec::new())),
            ]);
        };
        let editor_id = req
            .get_field("editor_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let editor_key = (actor_idx, editor_id);
        let Some(cmd) = req.get_field("command") else {
            return Value::record(vec![
                ("ok".to_owned(), Value::Bool(false)),
                ("changed".to_owned(), Value::Bool(false)),
                ("events".to_owned(), Value::list(Vec::new())),
            ]);
        };
        let cmd_tag = cmd
            .get_field("tag")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let cmd_val = cmd.get_field("value").cloned().unwrap_or(Value::Null);
        let sel = req
            .get_field("selection")
            .filter(|v| !v.is_null())
            .and_then(|v| Selection::from_value(v).ok());

        let outcome = {
            let Some(ed) = self.editors.get_mut(&editor_key) else {
                return Value::record(vec![
                    ("ok".to_owned(), Value::Bool(false)),
                    ("changed".to_owned(), Value::Bool(false)),
                    ("events".to_owned(), Value::list(Vec::new())),
                ]);
            };
            ed.execute_command(&cmd_tag, &cmd_val, sel)
        };

        match outcome {
            Ok((change, history_reset)) => {
                let mut events = Vec::new();
                if change.changed {
                    if let Some(ed) = self.editors.get_mut(&editor_key) {
                        let placeholder_fp = Fingerprint {
                            digest: [0; 32],
                            bytes: 0,
                        };
                        if ed.session.edited(placeholder_fp).is_err() {
                            events.push(ed.rejected_envelope("limit"));
                            return Value::record(vec![
                                ("ok".to_owned(), Value::Bool(false)),
                                ("changed".to_owned(), Value::Bool(false)),
                                ("events".to_owned(), Value::list(events)),
                            ]);
                        }
                        ed.dirty_snapshot = true;
                    }
                    if history_reset && let Some(ed) = self.editors.get(&editor_key) {
                        events.push(ed.envelope(
                            "history_reset",
                            Value::record(vec![(
                                "reason".to_owned(),
                                Value::Text("history_budget".to_owned()),
                            )]),
                        ));
                    }
                    if let Ok(Some(changed_ev)) = self.emit_changed_snapshot(&editor_key) {
                        events.push(changed_ev);
                    }
                }
                let ed = self.editors.get(&editor_key).expect("editor exists");
                events.push(ed.selection_envelope());
                let text_patch = match &change.text_patch {
                    Some((id, text)) => Value::record(vec![
                        ("id".to_owned(), Value::Text(id.clone())),
                        ("text".to_owned(), Value::Text(text.clone())),
                    ]),
                    None => Value::Null,
                };
                let wire = if change.changed && change.text_patch.is_none() {
                    ed.model.wire()
                } else {
                    Value::Null
                };
                Value::record(vec![
                    ("ok".to_owned(), Value::Bool(true)),
                    ("changed".to_owned(), Value::Bool(change.changed)),
                    ("text_patch".to_owned(), text_patch),
                    ("wire".to_owned(), wire),
                    ("selection".to_owned(), change.selection.to_value()),
                    ("events".to_owned(), Value::list(events)),
                ])
            }
            Err(err) => {
                let events = self
                    .editors
                    .get(&editor_key)
                    .map(|ed| vec![ed.rejected_envelope(err.rejection_reason())])
                    .unwrap_or_default();
                Value::record(vec![
                    ("ok".to_owned(), Value::Bool(false)),
                    ("changed".to_owned(), Value::Bool(false)),
                    ("events".to_owned(), Value::list(events)),
                ])
            }
        }
    }

    fn op_editor_selection(&mut self, req: &Value) -> Value {
        let Some(actor_idx) = parse_actor_idx(req) else {
            return Value::record(vec![
                ("ok".to_owned(), Value::Bool(false)),
                ("events".to_owned(), Value::list(Vec::new())),
            ]);
        };
        let editor_id = req
            .get_field("editor_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let editor_key = (actor_idx, editor_id);
        let Some(ed) = self.editors.get_mut(&editor_key) else {
            return Value::record(vec![
                ("ok".to_owned(), Value::Bool(false)),
                ("events".to_owned(), Value::list(Vec::new())),
            ]);
        };
        if let Some(sel_val) = req.get_field("selection")
            && let Ok(sel) = Selection::from_value(sel_val)
            && ed.model.context(&sel).is_ok()
        {
            if sel != ed.selected {
                ed.selected = sel;
                ed.pending_marks = None;
            }
            let ev = ed.selection_envelope();
            return Value::record(vec![
                ("ok".to_owned(), Value::Bool(true)),
                ("events".to_owned(), Value::list(vec![ev])),
            ]);
        }
        Value::record(vec![
            ("ok".to_owned(), Value::Bool(false)),
            ("events".to_owned(), Value::list(Vec::new())),
        ])
    }

    fn op_editor_flush(&mut self, req: &Value) -> Value {
        let Some(actor_idx) = parse_actor_idx(req) else {
            return Value::record(vec![
                ("ok".to_owned(), Value::Bool(false)),
                ("events".to_owned(), Value::list(Vec::new())),
            ]);
        };
        let editor_id = req
            .get_field("editor_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let editor_key = (actor_idx, editor_id);
        let Some(ed) = self.editors.get(&editor_key) else {
            return Value::record(vec![
                ("ok".to_owned(), Value::Bool(false)),
                ("events".to_owned(), Value::list(Vec::new())),
            ]);
        };
        let dirty = ed.dirty_snapshot;
        let mut events = Vec::new();
        if dirty && let Ok(Some(ev)) = self.emit_changed_snapshot(&editor_key) {
            events.push(ev);
        }
        Value::record(vec![
            ("ok".to_owned(), Value::Bool(true)),
            ("events".to_owned(), Value::list(events)),
        ])
    }

    fn find_editor_key(&self, actor_idx: usize, target: &str) -> Option<(usize, String)> {
        let direct = (actor_idx, target.to_owned());
        if self.editors.contains_key(&direct) {
            return Some(direct);
        }
        if let Ok(nid) = target.parse::<u32>() {
            for (k, ed) in self.editors.iter() {
                if ed.actor_idx == actor_idx && ed.node_id == nid {
                    return Some(k.clone());
                }
            }
        }
        None
    }

    fn op_editor_state(&mut self, req: &Value) -> Value {
        let Some(actor_idx) = parse_actor_idx(req) else {
            return Value::record(vec![
                (
                    "reply".to_owned(),
                    problem_reply("invalid_input", "never", "Missing or invalid actor_idx."),
                ),
                ("events".to_owned(), Value::list(Vec::new())),
            ]);
        };
        let Some(arg) = req.get_field("arg") else {
            return Value::record(vec![
                (
                    "reply".to_owned(),
                    problem_reply("invalid_input", "never", "Missing editor state argument."),
                ),
                ("events".to_owned(), Value::list(Vec::new())),
            ]);
        };
        let target = arg
            .get_field("target")
            .and_then(Value::as_str)
            .unwrap_or("");
        let session_id = arg
            .get_field("session_id")
            .and_then(Value::as_str)
            .unwrap_or("");
        let Some(key) = self.find_editor_key(actor_idx, target) else {
            return Value::record(vec![
                (
                    "reply".to_owned(),
                    problem_reply("stale_handle", "never", "The editor is not mounted."),
                ),
                ("events".to_owned(), Value::list(Vec::new())),
            ]);
        };
        let mut events = Vec::new();
        if self
            .editors
            .get(&key)
            .is_some_and(|e| e.session.session != session_id)
        {
            return Value::record(vec![
                (
                    "reply".to_owned(),
                    problem_reply("stale_owner", "never", "The editor session has changed."),
                ),
                ("events".to_owned(), Value::list(events)),
            ]);
        }
        if self.editors.get(&key).is_some_and(|e| e.dirty_snapshot)
            && let Ok(Some(ev)) = self.emit_changed_snapshot(&key)
        {
            events.push(ev);
        }
        let ed = self.editors.get(&key).expect("editor exists");
        let reply = Value::variant(
            "Ok",
            Value::record(vec![
                (
                    "incarnation".to_owned(),
                    Value::Text(ed.session.incarnation.clone()),
                ),
                (
                    "reset_epoch".to_owned(),
                    Value::Text(ed.session.reset_epoch.to_string()),
                ),
                ("state".to_owned(), ed.toolbar_state()),
            ]),
        );
        Value::record(vec![
            ("reply".to_owned(), reply),
            ("editor_id".to_owned(), Value::Text(ed.editor_id.clone())),
            ("node_id".to_owned(), Value::Num(f64::from(ed.node_id))),
            ("events".to_owned(), Value::list(events)),
        ])
    }

    fn op_editor_command(&mut self, req: &Value) -> Value {
        let Some(actor_idx) = parse_actor_idx(req) else {
            return Value::record(vec![
                (
                    "reply".to_owned(),
                    problem_reply("invalid_input", "never", "Missing or invalid actor_idx."),
                ),
                ("changed".to_owned(), Value::Bool(false)),
                ("events".to_owned(), Value::list(Vec::new())),
            ]);
        };
        let Some(arg) = req.get_field("arg") else {
            return Value::record(vec![
                (
                    "reply".to_owned(),
                    problem_reply("invalid_input", "never", "Missing command argument."),
                ),
                ("changed".to_owned(), Value::Bool(false)),
                ("events".to_owned(), Value::list(Vec::new())),
            ]);
        };
        let target = arg
            .get_field("target")
            .and_then(Value::as_str)
            .unwrap_or("");
        let session_id = arg
            .get_field("session_id")
            .and_then(Value::as_str)
            .unwrap_or("");
        let incarnation = arg
            .get_field("incarnation")
            .and_then(Value::as_str)
            .unwrap_or("");
        let request_id = arg
            .get_field("request_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let expected_seq = parse_u64_field(arg.get_field("expected_sequence"));
        let dedup_epoch = parse_u64_field(arg.get_field("dedup_epoch"));
        let cmd = arg.get_field("command").cloned().unwrap_or(Value::Null);
        let cmd_tag = cmd
            .get_field("tag")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let cmd_val = cmd.get_field("value").cloned().unwrap_or(Value::Null);

        let Some(key) = self.find_editor_key(actor_idx, target) else {
            return Value::record(vec![
                (
                    "reply".to_owned(),
                    problem_reply("stale_handle", "never", "The editor is not mounted."),
                ),
                ("changed".to_owned(), Value::Bool(false)),
                ("events".to_owned(), Value::list(Vec::new())),
            ]);
        };
        if let Some(lp) = req.get_field("link_policy")
            && let Some(ed) = self.editors.get_mut(&key)
        {
            ed.link_policy = LinkPolicy::from_value(Some(lp));
        }
        let fp_input = Value::list(vec![
            arg.get_field("expected_sequence")
                .cloned()
                .unwrap_or(Value::Null),
            arg.get_field("dedup_epoch").cloned().unwrap_or(Value::Null),
            cmd,
        ])
        .to_canonical_json();
        let req_fp = sha256_hex(fp_input.as_bytes());

        // Validate ownership, dedup, and expected sequence.
        {
            let ed = self.editors.get_mut(&key).expect("editor exists");
            if ed.session.session != session_id || ed.session.incarnation != incarnation {
                return Value::record(vec![
                    (
                        "reply".to_owned(),
                        problem_reply("stale_owner", "never", "The editor session has changed."),
                    ),
                    ("changed".to_owned(), Value::Bool(false)),
                    ("events".to_owned(), Value::list(Vec::new())),
                ]);
            }
            if let Some((_, prior_fp, prior_reply)) =
                ed.dedup.iter().find(|(id, _, _)| id == &request_id)
            {
                if prior_fp != &req_fp {
                    let ev = ed.rejected_envelope("stale_command");
                    return Value::record(vec![
                        (
                            "reply".to_owned(),
                            problem_reply(
                                "invalid_input",
                                "never",
                                "Request ID was reused with different arguments.",
                            ),
                        ),
                        ("changed".to_owned(), Value::Bool(false)),
                        ("events".to_owned(), Value::list(vec![ev])),
                    ]);
                }
                return Value::record(vec![
                    ("reply".to_owned(), prior_reply.clone()),
                    ("editor_id".to_owned(), Value::Text(ed.editor_id.clone())),
                    ("node_id".to_owned(), Value::Num(f64::from(ed.node_id))),
                    ("changed".to_owned(), Value::Bool(false)),
                    ("events".to_owned(), Value::list(Vec::new())),
                ]);
            }
            if ed.dedup.len() >= EDITOR_DEDUP_ENTRIES {
                let Some(next_epoch) = ed.dedup_epoch.checked_add(1) else {
                    return Value::record(vec![
                        (
                            "reply".to_owned(),
                            problem_reply("COUNTER_OVERFLOW", "never", "COUNTER_OVERFLOW"),
                        ),
                        (
                            "error".to_owned(),
                            Value::Text("COUNTER_OVERFLOW".to_owned()),
                        ),
                        ("changed".to_owned(), Value::Bool(false)),
                        ("events".to_owned(), Value::list(Vec::new())),
                    ]);
                };
                ed.dedup.remove(0);
                ed.dedup_epoch = next_epoch;
            }
            if dedup_epoch != Some(ed.dedup_epoch) || expected_seq != Some(ed.session.sequence) {
                let ev = ed.rejected_envelope("stale_command");
                return Value::record(vec![
                    (
                        "reply".to_owned(),
                        problem_reply(
                            "invalid_input",
                            "never",
                            "Refresh editor state before a new command.",
                        ),
                    ),
                    ("changed".to_owned(), Value::Bool(false)),
                    ("events".to_owned(), Value::list(vec![ev])),
                ]);
            }
        }

        let exec = {
            let ed = self.editors.get_mut(&key).expect("editor exists");
            ed.execute_command(&cmd_tag, &cmd_val, None)
        };

        let mut events = Vec::new();
        match exec {
            Ok((change, history_reset)) => {
                if change.changed {
                    if let Some(ed) = self.editors.get_mut(&key) {
                        let _ = ed.session.edited(Fingerprint {
                            digest: [0; 32],
                            bytes: 0,
                        });
                        ed.dirty_snapshot = true;
                    }
                    if history_reset && let Some(ed) = self.editors.get(&key) {
                        events.push(ed.envelope(
                            "history_reset",
                            Value::record(vec![(
                                "reason".to_owned(),
                                Value::Text("history_budget".to_owned()),
                            )]),
                        ));
                    }
                    if let Ok(Some(ev)) = self.emit_changed_snapshot(&key) {
                        events.push(ev);
                    }
                }
                let ed = self.editors.get_mut(&key).expect("editor exists");
                events.push(ed.selection_envelope());
                let reply = Value::variant(
                    "Ok",
                    Value::record(vec![
                        (
                            "sequence".to_owned(),
                            Value::Text(ed.session.sequence.to_string()),
                        ),
                        ("changed".to_owned(), Value::Bool(change.changed)),
                        (
                            "dedup_epoch".to_owned(),
                            Value::Text(ed.dedup_epoch.to_string()),
                        ),
                    ]),
                );
                if !request_id.is_empty() {
                    ed.dedup.push((request_id, req_fp, reply.clone()));
                }
                let text_patch = match &change.text_patch {
                    Some((id, text)) => Value::record(vec![
                        ("id".to_owned(), Value::Text(id.clone())),
                        ("text".to_owned(), Value::Text(text.clone())),
                    ]),
                    None => Value::Null,
                };
                let wire = if change.changed && change.text_patch.is_none() {
                    ed.model.wire()
                } else {
                    Value::Null
                };
                Value::record(vec![
                    ("reply".to_owned(), reply),
                    ("editor_id".to_owned(), Value::Text(ed.editor_id.clone())),
                    ("node_id".to_owned(), Value::Num(f64::from(ed.node_id))),
                    ("changed".to_owned(), Value::Bool(change.changed)),
                    ("text_patch".to_owned(), text_patch),
                    ("wire".to_owned(), wire),
                    ("selection".to_owned(), change.selection.to_value()),
                    ("events".to_owned(), Value::list(events)),
                ])
            }
            Err(err) => {
                let ed = self.editors.get_mut(&key).expect("editor exists");
                events.push(ed.rejected_envelope(err.rejection_reason()));
                let code = if err == DocError::LimitExceeded {
                    "limit_exceeded"
                } else {
                    "invalid_input"
                };
                let reply =
                    problem_reply(code, "never", "The editor command could not be applied.");
                if !request_id.is_empty() {
                    ed.dedup.push((request_id, req_fp, reply.clone()));
                }
                Value::record(vec![
                    ("reply".to_owned(), reply),
                    ("editor_id".to_owned(), Value::Text(ed.editor_id.clone())),
                    ("node_id".to_owned(), Value::Num(f64::from(ed.node_id))),
                    ("changed".to_owned(), Value::Bool(false)),
                    ("text_patch".to_owned(), Value::Null),
                    ("wire".to_owned(), Value::Null),
                    ("events".to_owned(), Value::list(events)),
                ])
            }
        }
    }

    fn op_editor_dispose(&mut self, req: &Value) -> Value {
        let Some(actor_idx) = parse_actor_idx(req) else {
            return Value::record(vec![("ok".to_owned(), Value::Bool(false))]);
        };
        let editor_id = req
            .get_field("editor_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let existed = self.editors.remove(&(actor_idx, editor_id)).is_some();
        Value::record(vec![("ok".to_owned(), Value::Bool(existed))])
    }
}

fn legacy_range_valid(doc: &Value, revision: &str, range: &Value) -> bool {
    if revision.is_empty() || range.get_field("revision").and_then(Value::as_str) != Some(revision)
    {
        return false;
    }
    let (Some(start), Some(end)) = (range.get_field("start"), range.get_field("end")) else {
        return false;
    };
    let (Some(start_node), Some(end_node)) = (
        start.get_field("node").and_then(Value::as_str),
        end.get_field("node").and_then(Value::as_str),
    ) else {
        return false;
    };
    let (Some(start_off), Some(end_off)) = (
        start.get_field("offset").and_then(Value::as_num),
        end.get_field("offset").and_then(Value::as_num),
    ) else {
        return false;
    };
    if start_node.is_empty()
        || end_node.is_empty()
        || !start_off.is_finite()
        || !end_off.is_finite()
        || start_off < 0.0
        || end_off < 0.0
        || start_off.fract() != 0.0
        || end_off.fract() != 0.0
    {
        return false;
    }
    if let Some(nodes) = doc.get_field("nodes") {
        let (Some(sn), Some(en)) = (nodes.get_field(start_node), nodes.get_field(end_node)) else {
            return false;
        };
        let (Some(s_base), Some(s_len), Some(e_base), Some(e_len)) = (
            sn.get_field("start").and_then(Value::as_num),
            sn.get_field("length").and_then(Value::as_num),
            en.get_field("start").and_then(Value::as_num),
            en.get_field("length").and_then(Value::as_num),
        ) else {
            return false;
        };
        if start_off > s_len || end_off > e_len {
            return false;
        }
        return s_base + start_off < e_base + end_off;
    }
    if start_node == end_node {
        start_off < end_off
    } else {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incarnation_and_dedup_epoch_overflow_fail_closed_with_counter_overflow() {
        let mut engine = DocEngine::new();
        let policy = LinkPolicy::default();
        let doc = parse_markdown("Hello", DocFormat::Markdown, false, &policy)
            .expect("parse")
            .doc;
        let handle = engine.store_doc(0, "document", doc).expect("store");
        let sync_req = |reset_epoch: &str| {
            Value::record(vec![
                ("op".into(), Value::Text("editor_sync".into())),
                ("actor_idx".into(), Value::Num(0.0)),
                ("editor_id".into(), Value::Text("ed-ovf".into())),
                ("node_id".into(), Value::Num(1001.0)),
                (
                    "input".into(),
                    Value::record(vec![
                        ("session_id".into(), Value::Text("s1".into())),
                        ("revision".into(), Value::Text("1".into())),
                        ("ack_sequence".into(), Value::Null),
                        ("ack_incarnation".into(), Value::Null),
                        ("document".into(), handle.clone()),
                        ("editable".into(), Value::Bool(true)),
                        ("reset_epoch".into(), Value::Text(reset_epoch.into())),
                    ]),
                ),
            ])
        };
        let init = parse_json(
            &engine
                .handle_call_json(&sync_req("0").to_json_string())
                .expect("init"),
        )
        .expect("json");
        assert_eq!(init.get_field("ok"), Some(&Value::Bool(true)));
        let inc = init
            .get_field("incarnation")
            .and_then(Value::as_str)
            .expect("inc")
            .to_owned();

        // Force incarnation_counter to u64::MAX -> editor_sync must fail closed with COUNTER_OVERFLOW.
        {
            let ed = engine
                .editors
                .get_mut(&(0, "ed-ovf".to_owned()))
                .expect("mounted");
            ed.incarnation_counter = u64::MAX;
        }
        let ovf_sync = parse_json(
            &engine
                .handle_call_json(&sync_req("1").to_json_string())
                .expect("ovf sync"),
        )
        .expect("json");
        assert_eq!(ovf_sync.get_field("ok"), Some(&Value::Bool(false)));
        assert_eq!(
            ovf_sync.get_field("error"),
            Some(&Value::Text("COUNTER_OVERFLOW".into()))
        );

        // Fill dedup buffer to EDITOR_DEDUP_ENTRIES and set dedup_epoch = u64::MAX ->
        // editor_command must fail closed with COUNTER_OVERFLOW without mutating dedup.
        {
            let ed = engine
                .editors
                .get_mut(&(0, "ed-ovf".to_owned()))
                .expect("mounted");
            ed.incarnation_counter = 1;
            ed.dedup.clear();
            for i in 0..EDITOR_DEDUP_ENTRIES {
                ed.dedup
                    .push((format!("r-{i}"), "fp".to_owned(), Value::Null));
            }
            ed.dedup_epoch = u64::MAX;
        }
        let cmd_req = Value::record(vec![
            ("op".into(), Value::Text("editor_command".into())),
            ("actor_idx".into(), Value::Num(0.0)),
            (
                "arg".into(),
                Value::record(vec![
                    ("target".into(), Value::Text("ed-ovf".into())),
                    ("session_id".into(), Value::Text("s1".into())),
                    ("incarnation".into(), Value::Text(inc)),
                    ("request_id".into(), Value::Text("r-new".into())),
                    ("expected_sequence".into(), Value::Text("0".into())),
                    ("dedup_epoch".into(), Value::Text(u64::MAX.to_string())),
                    (
                        "command".into(),
                        Value::variant("toggle_strong", Value::Null),
                    ),
                ]),
            ),
        ]);
        let ovf_cmd = parse_json(
            &engine
                .handle_call_json(&cmd_req.to_json_string())
                .expect("ovf cmd"),
        )
        .expect("json");
        assert_eq!(
            ovf_cmd.get_field("error"),
            Some(&Value::Text("COUNTER_OVERFLOW".into()))
        );
        assert_eq!(
            engine
                .editors
                .get(&(0, "ed-ovf".to_owned()))
                .expect("mounted")
                .dedup
                .len(),
            EDITOR_DEDUP_ENTRIES,
            "dedup ring must remain unmutated on COUNTER_OVERFLOW"
        );
    }
}
