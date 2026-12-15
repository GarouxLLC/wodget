//! Bounded, panic-free RFC 8259 JSON parser and streaming finite-number JSON
//! writer with zero external dependencies.

use crate::abi::{CapError, MAX_OUTPUT_BYTES};

pub const MAX_JSON_DEPTH: usize = 32;
pub const MAX_JSON_NODES: usize = 262_144;
pub const MAX_JSON_STR_BYTES: usize = 1_048_576;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JsonError {
    Syntax,
    Limit,
}

#[derive(Clone, Debug, PartialEq)]
pub enum JsonVal {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Array(Vec<JsonVal>),
    Object(Vec<(String, JsonVal)>),
}

impl JsonVal {
    pub fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Num(n) if n.is_finite() => Some(*n),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        let n = self.as_f64()?;
        if n.fract() != 0.0 || !(-9_007_199_254_740_992.0..=9_007_199_254_740_992.0).contains(&n) {
            return None;
        }
        Some(n as i64)
    }

    pub fn as_u64(&self) -> Option<u64> {
        let n = self.as_i64()?;
        u64::try_from(n).ok()
    }

    pub fn as_usize(&self) -> Option<usize> {
        let n = self.as_i64()?;
        usize::try_from(n).ok()
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[JsonVal]> {
        match self {
            Self::Array(items) => Some(items.as_slice()),
            _ => None,
        }
    }

    pub fn as_object(&self) -> Option<&[(String, JsonVal)]> {
        match self {
            Self::Object(fields) => Some(fields.as_slice()),
            _ => None,
        }
    }

    #[inline(never)]
    pub fn get(&self, key: &str) -> Option<&JsonVal> {
        self.as_object()?
            .iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v)
    }

    #[inline(never)]
    pub fn req_f64(&self, key: &str) -> Result<f64, CapError> {
        self.get(key)
            .and_then(Self::as_f64)
            .ok_or_else(|| missing_or_bad(key, "finite number"))
    }

    #[inline(never)]
    pub fn opt_f64(&self, key: &str) -> Result<Option<f64>, CapError> {
        match self.get(key) {
            None | Some(Self::Null) => Ok(None),
            Some(v) => v
                .as_f64()
                .map(Some)
                .ok_or_else(|| missing_or_bad(key, "finite number")),
        }
    }

    #[inline(never)]
    pub fn req_i64(&self, key: &str) -> Result<i64, CapError> {
        self.get(key)
            .and_then(Self::as_i64)
            .ok_or_else(|| missing_or_bad(key, "integer"))
    }

    #[inline(never)]
    pub fn opt_i64(&self, key: &str) -> Result<Option<i64>, CapError> {
        match self.get(key) {
            None | Some(Self::Null) => Ok(None),
            Some(v) => v
                .as_i64()
                .map(Some)
                .ok_or_else(|| missing_or_bad(key, "integer")),
        }
    }

    #[inline(never)]
    pub fn req_usize(&self, key: &str) -> Result<usize, CapError> {
        self.get(key)
            .and_then(Self::as_usize)
            .ok_or_else(|| missing_or_bad(key, "non-negative integer"))
    }

    #[inline(never)]
    pub fn opt_usize(&self, key: &str) -> Result<Option<usize>, CapError> {
        match self.get(key) {
            None | Some(Self::Null) => Ok(None),
            Some(v) => v
                .as_usize()
                .map(Some)
                .ok_or_else(|| missing_or_bad(key, "non-negative integer")),
        }
    }

    #[inline(never)]
    pub fn req_str(&self, key: &str) -> Result<&str, CapError> {
        self.get(key)
            .and_then(Self::as_str)
            .ok_or_else(|| missing_or_bad(key, "string"))
    }

    #[inline(never)]
    pub fn opt_str(&self, key: &str) -> Result<Option<&str>, CapError> {
        match self.get(key) {
            None | Some(Self::Null) => Ok(None),
            Some(v) => v
                .as_str()
                .map(Some)
                .ok_or_else(|| missing_or_bad(key, "string")),
        }
    }

    #[inline(never)]
    pub fn opt_bool(&self, key: &str) -> Result<Option<bool>, CapError> {
        match self.get(key) {
            None | Some(Self::Null) => Ok(None),
            Some(v) => v
                .as_bool()
                .map(Some)
                .ok_or_else(|| missing_or_bad(key, "boolean")),
        }
    }

    #[inline(never)]
    pub fn req_array(&self, key: &str) -> Result<&[JsonVal], CapError> {
        self.get(key)
            .and_then(Self::as_array)
            .ok_or_else(|| missing_or_bad(key, "array"))
    }

    #[inline(never)]
    pub fn opt_array(&self, key: &str) -> Result<Option<&[JsonVal]>, CapError> {
        match self.get(key) {
            None | Some(Self::Null) => Ok(None),
            Some(v) => v
                .as_array()
                .map(Some)
                .ok_or_else(|| missing_or_bad(key, "array")),
        }
    }
}

fn missing_or_bad(key: &str, expected: &str) -> CapError {
    let mut msg = String::with_capacity(key.len() + expected.len() + 24);
    msg.push_str("field '");
    msg.push_str(key);
    msg.push_str("' must be a ");
    msg.push_str(expected);
    CapError::invalid(msg)
}

/// Rounds a finite float to 2 decimal places, normalizing `-0.0` and non-finite
/// values to `0.0`.
pub fn round2(v: f64) -> f64 {
    if !v.is_finite() {
        return 0.0;
    }
    let scaled = (v * 100.0).round();
    if !scaled.is_finite() {
        return 0.0;
    }
    let r = scaled / 100.0;
    if r == 0.0 { 0.0 } else { r }
}

/// Formats a number rounded to 2 decimal places into `out`, stripping trailing
/// fractional zeros and never emitting `-0`, `NaN`, or `Infinity`.
#[inline(never)]
pub fn fmt_num(out: &mut String, v: f64) {
    let mut buf = [0u8; 32];
    let len = fmt_num_into_buf(&mut buf, v);
    if let Some(slice) = buf.get(..len)
        && let Ok(s) = std::str::from_utf8(slice)
    {
        out.push_str(s);
    }
}

#[inline(never)]
fn fmt_num_into_buf(buf: &mut [u8; 32], v: f64) -> usize {
    let mut set_b = |idx: usize, b: u8| {
        if let Some(slot) = buf.get_mut(idx) {
            *slot = b;
        }
    };
    if !v.is_finite() {
        set_b(0, b'0');
        return 1;
    }
    let scaled = (v * 100.0).round();
    if !scaled.is_finite() {
        set_b(0, b'0');
        return 1;
    }
    const MAX_SCALED: f64 = 9_000_000_000_000_000_000.0;
    // Avoid `f64::clamp`, whose panic formatting pulls ~22 KB of `flt2dec` into WASM.
    #[allow(clippy::manual_clamp)]
    let clamped = if scaled > MAX_SCALED {
        MAX_SCALED
    } else if scaled < -MAX_SCALED {
        -MAX_SCALED
    } else {
        scaled
    };
    let n = clamped as i64;
    if n == 0 {
        set_b(0, b'0');
        return 1;
    }
    let mut pos = 0usize;
    if n < 0 {
        set_b(pos, b'-');
        pos += 1;
    }
    let abs = n.unsigned_abs();
    let whole = abs / 100;
    let frac = (abs % 100) as u8;
    pos += push_u64_into_buf(buf, pos, whole);
    if frac > 0 {
        if let Some(slot) = buf.get_mut(pos) {
            *slot = b'.';
        }
        pos += 1;
        let d1 = frac / 10;
        let d2 = frac % 10;
        if let Some(slot) = buf.get_mut(pos) {
            *slot = b'0' + d1;
        }
        pos += 1;
        if d2 > 0 {
            if let Some(slot) = buf.get_mut(pos) {
                *slot = b'0' + d2;
            }
            pos += 1;
        }
    }
    pos
}

fn push_u64_into_buf(buf: &mut [u8; 32], start: usize, mut n: u64) -> usize {
    if n == 0 {
        if let Some(slot) = buf.get_mut(start) {
            *slot = b'0';
        }
        return 1;
    }
    let mut tmp = [0u8; 20];
    let mut i = tmp.len();
    while n > 0 && i > 0 {
        i -= 1;
        if let Some(slot) = tmp.get_mut(i) {
            *slot = b'0' + (n % 10) as u8;
        }
        n /= 10;
    }
    let mut written = 0usize;
    if let Some(digits) = tmp.get(i..) {
        for &b in digits {
            if let Some(slot) = buf.get_mut(start + written) {
                *slot = b;
            }
            written += 1;
        }
    }
    written
}

fn fmt_num_bytes(out: &mut Vec<u8>, v: f64) {
    let mut buf = [0u8; 32];
    let len = fmt_num_into_buf(&mut buf, v);
    if let Some(slice) = buf.get(..len) {
        out.extend_from_slice(slice);
    }
}

fn push_u64_bytes(out: &mut Vec<u8>, n: u64) {
    let mut buf = [0u8; 32];
    let len = push_u64_into_buf(&mut buf, 0, n);
    if let Some(slice) = buf.get(..len) {
        out.extend_from_slice(slice);
    }
}

fn push_i64_bytes(out: &mut Vec<u8>, n: i64) {
    if n < 0 {
        out.push(b'-');
    }
    push_u64_bytes(out, n.unsigned_abs());
}

#[inline(never)]
fn write_json_str_bytes(out: &mut Vec<u8>, s: &str) {
    out.push(b'"');
    for &b in s.as_bytes() {
        match b {
            b'"' => out.extend_from_slice(b"\\\""),
            b'\\' => out.extend_from_slice(b"\\\\"),
            0x08 => out.extend_from_slice(b"\\b"),
            0x0c => out.extend_from_slice(b"\\f"),
            b'\n' => out.extend_from_slice(b"\\n"),
            b'\r' => out.extend_from_slice(b"\\r"),
            b'\t' => out.extend_from_slice(b"\\t"),
            c if c < 0x20 => {
                const HEX: &[u8; 16] = b"0123456789abcdef";
                out.extend_from_slice(b"\\u00");
                out.push(HEX.get((c >> 4) as usize).copied().unwrap_or(b'0'));
                out.push(HEX.get((c & 0x0f) as usize).copied().unwrap_or(b'0'));
            }
            c => out.push(c),
        }
    }
    out.push(b'"');
}

pub fn push_u64(out: &mut String, n: u64) {
    let mut buf = [0u8; 32];
    let len = push_u64_into_buf(&mut buf, 0, n);
    if let Some(slice) = buf.get(..len)
        && let Ok(s) = std::str::from_utf8(slice)
    {
        out.push_str(s);
    }
}

pub fn push_i64(out: &mut String, n: i64) {
    if n < 0 {
        out.push('-');
    }
    push_u64(out, n.unsigned_abs());
}

pub fn write_json_str(out: &mut String, s: &str) {
    let mut tmp = Vec::with_capacity(s.len() + 2);
    write_json_str_bytes(&mut tmp, s);
    if let Ok(escaped) = std::str::from_utf8(&tmp) {
        out.push_str(escaped);
    }
}

/// Compact, bounded JSON writer with automatic comma management and 2-decimal
/// finite number formatting (never emitting `NaN` or `Infinity`).
pub struct JsonWriter {
    buf: Vec<u8>,
    max_bytes: usize,
    overflow: bool,
    need_comma: [bool; MAX_JSON_DEPTH + 1],
    depth: usize,
}

impl Default for JsonWriter {
    fn default() -> Self {
        Self::new()
    }
}

impl JsonWriter {
    pub fn new() -> Self {
        Self::with_max_bytes(MAX_OUTPUT_BYTES)
    }

    pub fn with_max_bytes(max_bytes: usize) -> Self {
        Self {
            buf: Vec::new(),
            max_bytes,
            overflow: false,
            need_comma: [false; MAX_JSON_DEPTH + 1],
            depth: 0,
        }
    }

    pub fn is_overflow(&self) -> bool {
        self.overflow
    }

    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.buf).unwrap_or("")
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.buf
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.buf
    }

    pub fn into_string(self) -> String {
        String::from_utf8(self.buf).unwrap_or_default()
    }

    fn push_byte(&mut self, b: u8) {
        if self.overflow {
            return;
        }
        if self.buf.len().saturating_add(1) > self.max_bytes {
            self.overflow = true;
            return;
        }
        self.buf.push(b);
    }

    fn push_str(&mut self, s: &str) {
        if self.overflow {
            return;
        }
        if self.buf.len().saturating_add(s.len()) > self.max_bytes {
            self.overflow = true;
            return;
        }
        self.buf.extend_from_slice(s.as_bytes());
    }

    fn maybe_comma(&mut self) {
        if self.depth > 0 && self.need_comma.get(self.depth).copied().unwrap_or(false) {
            self.push_byte(b',');
        }
    }

    fn mark_item(&mut self) {
        if self.depth > 0
            && let Some(slot) = self.need_comma.get_mut(self.depth)
        {
            *slot = true;
        }
    }

    pub fn begin_obj(&mut self) {
        self.maybe_comma();
        self.push_byte(b'{');
        if self.depth < MAX_JSON_DEPTH {
            self.depth += 1;
            if let Some(slot) = self.need_comma.get_mut(self.depth) {
                *slot = false;
            }
        } else {
            self.overflow = true;
        }
    }

    pub fn end_obj(&mut self) {
        if self.depth > 0 {
            self.depth -= 1;
        }
        self.push_byte(b'}');
        self.mark_item();
    }

    pub fn begin_arr(&mut self) {
        self.maybe_comma();
        self.push_byte(b'[');
        if self.depth < MAX_JSON_DEPTH {
            self.depth += 1;
            if let Some(slot) = self.need_comma.get_mut(self.depth) {
                *slot = false;
            }
        } else {
            self.overflow = true;
        }
    }

    pub fn end_arr(&mut self) {
        if self.depth > 0 {
            self.depth -= 1;
        }
        self.push_byte(b']');
        self.mark_item();
    }

    pub fn key(&mut self, k: &str) {
        self.maybe_comma();
        self.write_escaped_str(k);
        self.push_byte(b':');
        if self.depth > 0
            && let Some(slot) = self.need_comma.get_mut(self.depth)
        {
            *slot = false;
        }
    }

    fn write_escaped_str(&mut self, s: &str) {
        if self.overflow {
            return;
        }
        if self.buf.len().saturating_add(s.len() + 2) > self.max_bytes {
            self.overflow = true;
            return;
        }
        let start_len = self.buf.len();
        write_json_str_bytes(&mut self.buf, s);
        if self.buf.len() > self.max_bytes {
            self.buf.truncate(start_len);
            self.overflow = true;
        }
    }

    pub fn val_str(&mut self, s: &str) {
        self.maybe_comma();
        self.write_escaped_str(s);
        self.mark_item();
    }

    pub fn val_num(&mut self, v: f64) {
        self.maybe_comma();
        if !self.overflow {
            let start_len = self.buf.len();
            fmt_num_bytes(&mut self.buf, v);
            if self.buf.len() > self.max_bytes {
                self.buf.truncate(start_len);
                self.overflow = true;
            }
        }
        self.mark_item();
    }

    pub fn val_i64(&mut self, n: i64) {
        self.maybe_comma();
        if !self.overflow {
            let start_len = self.buf.len();
            push_i64_bytes(&mut self.buf, n);
            if self.buf.len() > self.max_bytes {
                self.buf.truncate(start_len);
                self.overflow = true;
            }
        }
        self.mark_item();
    }

    pub fn val_u64(&mut self, n: u64) {
        self.maybe_comma();
        if !self.overflow {
            let start_len = self.buf.len();
            push_u64_bytes(&mut self.buf, n);
            if self.buf.len() > self.max_bytes {
                self.buf.truncate(start_len);
                self.overflow = true;
            }
        }
        self.mark_item();
    }

    pub fn val_usize(&mut self, n: usize) {
        self.val_u64(n as u64);
    }

    pub fn val_bool(&mut self, b: bool) {
        self.maybe_comma();
        self.push_str(if b { "true" } else { "false" });
        self.mark_item();
    }

    pub fn val_null(&mut self) {
        self.maybe_comma();
        self.push_str("null");
        self.mark_item();
    }

    #[inline(never)]
    pub fn field_str(&mut self, k: &str, v: &str) {
        self.key(k);
        self.val_str(v);
    }

    #[inline(never)]
    pub fn field_num(&mut self, k: &str, v: f64) {
        self.key(k);
        self.val_num(v);
    }

    #[inline(never)]
    pub fn field_i64(&mut self, k: &str, v: i64) {
        self.key(k);
        self.val_i64(v);
    }

    #[inline(never)]
    pub fn field_usize(&mut self, k: &str, v: usize) {
        self.key(k);
        self.val_usize(v);
    }

    #[inline(never)]
    pub fn field_bool(&mut self, k: &str, v: bool) {
        self.key(k);
        self.val_bool(v);
    }

    #[inline(never)]
    pub fn field_null(&mut self, k: &str) {
        self.key(k);
        self.val_null();
    }

    #[inline(never)]
    pub fn field_arr(&mut self, k: &str) {
        self.key(k);
        self.begin_arr();
    }

    #[inline(never)]
    pub fn field_obj(&mut self, k: &str) {
        self.key(k);
        self.begin_obj();
    }
}

struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
    nodes: usize,
}

impl<'a> Parser<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            bytes: input.as_bytes(),
            pos: 0,
            nodes: 0,
        }
    }

    fn bump_node(&mut self) -> Result<(), JsonError> {
        self.nodes += 1;
        if self.nodes > MAX_JSON_NODES {
            return Err(JsonError::Limit);
        }
        Ok(())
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

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn next(&mut self) -> Option<u8> {
        let b = self.peek()?;
        self.pos += 1;
        Some(b)
    }

    fn expect_bytes(&mut self, expected: &[u8]) -> Result<(), JsonError> {
        let end = self
            .pos
            .checked_add(expected.len())
            .ok_or(JsonError::Syntax)?;
        if self.bytes.get(self.pos..end) == Some(expected) {
            self.pos = end;
            Ok(())
        } else {
            Err(JsonError::Syntax)
        }
    }

    fn parse_value(&mut self, depth: usize) -> Result<JsonVal, JsonError> {
        if depth > MAX_JSON_DEPTH {
            return Err(JsonError::Limit);
        }
        self.bump_node()?;
        self.skip_ws();
        match self.peek().ok_or(JsonError::Syntax)? {
            b'n' => {
                self.expect_bytes(b"null")?;
                Ok(JsonVal::Null)
            }
            b't' => {
                self.expect_bytes(b"true")?;
                Ok(JsonVal::Bool(true))
            }
            b'f' => {
                self.expect_bytes(b"false")?;
                Ok(JsonVal::Bool(false))
            }
            b'"' => self.parse_string().map(JsonVal::Str),
            b'[' => self.parse_array(depth + 1),
            b'{' => self.parse_object(depth + 1),
            b'-' | b'0'..=b'9' => self.parse_number(),
            _ => Err(JsonError::Syntax),
        }
    }

    fn parse_string(&mut self) -> Result<String, JsonError> {
        if self.next() != Some(b'"') {
            return Err(JsonError::Syntax);
        }
        let mut out = String::new();
        while let Some(b) = self.next() {
            match b {
                b'"' => return Ok(out),
                b'\\' => {
                    let esc = self.next().ok_or(JsonError::Syntax)?;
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
                                self.expect_bytes(b"\\u")?;
                                let low = self.parse_hex4()?;
                                if !(0xDC00..=0xDFFF).contains(&low) {
                                    return Err(JsonError::Syntax);
                                }
                                let cp = 0x10000
                                    + (((u32::from(code) - 0xD800) << 10)
                                        | (u32::from(low) - 0xDC00));
                                let ch = char::from_u32(cp).ok_or(JsonError::Syntax)?;
                                out.push(ch);
                            } else if (0xDC00..=0xDFFF).contains(&code) {
                                return Err(JsonError::Syntax);
                            } else {
                                let ch =
                                    char::from_u32(u32::from(code)).ok_or(JsonError::Syntax)?;
                                out.push(ch);
                            }
                        }
                        _ => return Err(JsonError::Syntax),
                    }
                }
                c if c < 0x20 => return Err(JsonError::Syntax),
                c if c < 0x80 => out.push(c as char),
                _ => {
                    let start = self.pos - 1;
                    while let Some(&next_b) = self.bytes.get(self.pos) {
                        if (next_b & 0xC0) == 0x80 {
                            self.pos += 1;
                        } else {
                            break;
                        }
                    }
                    let slice = self
                        .bytes
                        .get(start..self.pos)
                        .and_then(|s| std::str::from_utf8(s).ok())
                        .ok_or(JsonError::Syntax)?;
                    out.push_str(slice);
                }
            }
            if out.len() > MAX_JSON_STR_BYTES {
                return Err(JsonError::Limit);
            }
        }
        Err(JsonError::Syntax)
    }

    fn parse_hex4(&mut self) -> Result<u16, JsonError> {
        let mut val = 0u16;
        for _ in 0..4 {
            let b = self.next().ok_or(JsonError::Syntax)?;
            let d = match b {
                b'0'..=b'9' => u16::from(b - b'0'),
                b'a'..=b'f' => u16::from(b - b'a' + 10),
                b'A'..=b'F' => u16::from(b - b'A' + 10),
                _ => return Err(JsonError::Syntax),
            };
            val = (val << 4) | d;
        }
        Ok(val)
    }

    fn parse_number(&mut self) -> Result<JsonVal, JsonError> {
        let neg = if self.peek() == Some(b'-') {
            self.pos += 1;
            true
        } else {
            false
        };

        let mut mantissa: u64 = 0;
        let mut sig_digits: u32 = 0;
        let mut exp10: i32 = 0;

        let mut feed_digit = |d: u8, is_frac: bool| {
            if sig_digits == 0 && d == 0 {
                if is_frac {
                    exp10 = exp10.saturating_sub(1);
                }
                return;
            }
            if sig_digits < 18 {
                mantissa = mantissa * 10 + u64::from(d);
                sig_digits += 1;
                if is_frac {
                    exp10 = exp10.saturating_sub(1);
                }
            } else if !is_frac {
                exp10 = exp10.saturating_add(1);
            }
        };

        match self.peek() {
            Some(b'0') => {
                self.pos += 1;
            }
            Some(b'1'..=b'9') => {
                while let Some(b @ b'0'..=b'9') = self.peek() {
                    self.pos += 1;
                    feed_digit(b - b'0', false);
                }
            }
            _ => return Err(JsonError::Syntax),
        }

        if self.peek() == Some(b'.') {
            self.pos += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(JsonError::Syntax);
            }
            while let Some(b @ b'0'..=b'9') = self.peek() {
                self.pos += 1;
                feed_digit(b - b'0', true);
            }
        }

        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            let exp_neg = match self.peek() {
                Some(b'-') => {
                    self.pos += 1;
                    true
                }
                Some(b'+') => {
                    self.pos += 1;
                    false
                }
                _ => false,
            };
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(JsonError::Syntax);
            }
            let mut explicit_exp: i32 = 0;
            while let Some(b @ b'0'..=b'9') = self.peek() {
                self.pos += 1;
                explicit_exp = explicit_exp
                    .saturating_mul(10)
                    .saturating_add(i32::from(b - b'0'));
            }
            if exp_neg {
                exp10 = exp10.saturating_sub(explicit_exp);
            } else {
                exp10 = exp10.saturating_add(explicit_exp);
            }
        }

        let val = if mantissa == 0 {
            0.0
        } else {
            let scaled = scale_pow10(mantissa as f64, exp10);
            if !scaled.is_finite() {
                return Err(JsonError::Syntax);
            }
            if neg { -scaled } else { scaled }
        };
        Ok(JsonVal::Num(val))
    }

    fn parse_array(&mut self, depth: usize) -> Result<JsonVal, JsonError> {
        self.pos += 1;
        self.skip_ws();
        let mut items = Vec::new();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(JsonVal::Array(items));
        }
        loop {
            items.push(self.parse_value(depth)?);
            self.skip_ws();
            match self.next() {
                Some(b',') => continue,
                Some(b']') => return Ok(JsonVal::Array(items)),
                _ => return Err(JsonError::Syntax),
            }
        }
    }

    fn parse_object(&mut self, depth: usize) -> Result<JsonVal, JsonError> {
        self.pos += 1;
        self.skip_ws();
        let mut fields: Vec<(String, JsonVal)> = Vec::new();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(JsonVal::Object(fields));
        }
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return Err(JsonError::Syntax);
            }
            let key = self.parse_string()?;
            self.bump_node()?;
            self.skip_ws();
            if self.next() != Some(b':') {
                return Err(JsonError::Syntax);
            }
            let val = self.parse_value(depth)?;
            fields.push((key, val));
            self.skip_ws();
            match self.next() {
                Some(b',') => continue,
                Some(b'}') => return Ok(JsonVal::Object(fields)),
                _ => return Err(JsonError::Syntax),
            }
        }
    }
}

fn pow10_u32(mut exp: u32) -> f64 {
    let mut base = 10.0_f64;
    let mut acc = 1.0_f64;
    while exp > 0 {
        if (exp & 1) != 0 {
            acc *= base;
        }
        exp >>= 1;
        if exp > 0 {
            base *= base;
        }
    }
    acc
}

fn scale_pow10(mut v: f64, exp: i32) -> f64 {
    if exp == 0 {
        return v;
    }
    if exp > 0 {
        if exp > 325 {
            return f64::INFINITY;
        }
        let mut rem = exp as u32;
        while rem > 0 {
            let step = rem.min(300);
            v *= pow10_u32(step);
            rem -= step;
        }
        v
    } else {
        if exp < -340 {
            return 0.0;
        }
        let mut rem = exp.unsigned_abs();
        while rem > 0 {
            let step = rem.min(300);
            v /= pow10_u32(step);
            rem -= step;
        }
        v
    }
}

pub fn parse(input: &str) -> Result<JsonVal, JsonError> {
    let mut p = Parser::new(input);
    let val = p.parse_value(0)?;
    p.skip_ws();
    if p.pos != p.bytes.len() {
        return Err(JsonError::Syntax);
    }
    Ok(val)
}
