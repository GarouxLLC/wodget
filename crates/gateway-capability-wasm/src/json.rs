//! Bounded, panic-free RFC 8259 JSON parser, canonical serializer, and
//! projection/envelope unwrapping helpers with zero external dependencies.

pub const MAX_JSON_DEPTH: usize = 32;
pub const MAX_WRITE_JSON_DEPTH: usize = MAX_JSON_DEPTH + 4;
pub const MAX_JSON_NODES: usize = 32_768;
pub const COMPLETE_MAX_JSON_NODES: usize = 1_048_576;
pub const MAX_JSON_STR_BYTES: usize = 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JsonValue {
    Null,
    Bool(bool),
    Int(i64),
    RawNum(String),
    Str(String),
    Array(Vec<JsonValue>),
    Object(Vec<(String, JsonValue)>),
}

impl JsonValue {
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Int(n) if *n >= 0 => Some(*n as u64),
            _ => None,
        }
    }

    pub fn as_u32(&self) -> Option<u32> {
        self.as_u64().and_then(|n| u32::try_from(n).ok())
    }

    pub fn as_usize(&self) -> Option<usize> {
        self.as_u64().and_then(|n| usize::try_from(n).ok())
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[JsonValue]> {
        match self {
            Self::Array(items) => Some(items.as_slice()),
            _ => None,
        }
    }

    pub fn as_object(&self) -> Option<&[(String, JsonValue)]> {
        match self {
            Self::Object(fields) => Some(fields.as_slice()),
            _ => None,
        }
    }

    pub fn get(&self, key: &str) -> Option<&JsonValue> {
        self.as_object()?
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v)
    }

    pub fn get_path(&self, path: &[String]) -> Option<&JsonValue> {
        let mut current = self;
        for seg in path {
            current = current.get(seg)?;
        }
        Some(current)
    }

    pub fn take_path(self, path: &[String]) -> Option<JsonValue> {
        let mut current = self;
        for seg in path {
            current = match current {
                JsonValue::Object(fields) => {
                    fields.into_iter().find(|(k, _)| k == seg).map(|(_, v)| v)?
                }
                _ => return None,
            };
        }
        Some(current)
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    /// Formats a scalar value to string for path/query/header substitution.
    /// Objects, arrays, and null return `None`.
    pub fn to_param_string(&self) -> Option<String> {
        match self {
            Self::Str(s) => Some(s.clone()),
            Self::Int(n) => {
                let mut out = String::new();
                push_i64(&mut out, *n);
                Some(out)
            }
            Self::RawNum(s) => Some(s.clone()),
            Self::Bool(true) => Some("true".to_owned()),
            Self::Bool(false) => Some("false".to_owned()),
            _ => None,
        }
    }

    /// Canonical UTF-8 JSON with object keys sorted lexicographically.
    /// Fails closed with `JsonError::Limit` if nesting exceeds `MAX_WRITE_JSON_DEPTH`.
    pub fn try_to_canonical_json(&self) -> Result<String, JsonError> {
        let mut out = String::new();
        self.try_write_json(&mut out, true, 0)?;
        Ok(out)
    }

    /// Standard JSON preserving key insertion order.
    /// Fails closed with `JsonError::Limit` if nesting exceeds `MAX_WRITE_JSON_DEPTH`.
    pub fn try_to_json_string(&self) -> Result<String, JsonError> {
        let mut out = String::new();
        self.try_write_json(&mut out, false, 0)?;
        Ok(out)
    }

    /// Canonical UTF-8 JSON with object keys sorted lexicographically.
    pub fn to_canonical_json(&self) -> String {
        self.try_to_canonical_json()
            .unwrap_or_else(|_| "null".to_owned())
    }

    /// Standard JSON preserving key insertion order.
    pub fn to_json_string(&self) -> String {
        self.try_to_json_string()
            .unwrap_or_else(|_| "null".to_owned())
    }

    fn try_write_json(
        &self,
        out: &mut String,
        sort_keys: bool,
        depth: usize,
    ) -> Result<(), JsonError> {
        if depth > MAX_WRITE_JSON_DEPTH {
            return Err(JsonError::Limit);
        }
        match self {
            Self::Null => out.push_str("null"),
            Self::Bool(true) => out.push_str("true"),
            Self::Bool(false) => out.push_str("false"),
            Self::Int(n) => push_i64(out, *n),
            Self::RawNum(s) => out.push_str(s),
            Self::Str(s) => write_json_str(out, s),
            Self::Array(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    item.try_write_json(out, sort_keys, depth + 1)?;
                }
                out.push(']');
            }
            Self::Object(fields) => {
                out.push('{');
                if sort_keys {
                    let mut pairs: Vec<(&str, &JsonValue)> =
                        fields.iter().map(|(k, v)| (k.as_str(), v)).collect();
                    pairs.sort_by_key(|(a, _)| *a);
                    for (pos, (k, v)) in pairs.into_iter().enumerate() {
                        if pos > 0 {
                            out.push(',');
                        }
                        write_json_str(out, k);
                        out.push(':');
                        v.try_write_json(out, sort_keys, depth + 1)?;
                    }
                } else {
                    for (i, (k, v)) in fields.iter().enumerate() {
                        if i > 0 {
                            out.push(',');
                        }
                        write_json_str(out, k);
                        out.push(':');
                        v.try_write_json(out, sort_keys, depth + 1)?;
                    }
                }
                out.push('}');
            }
        }
        Ok(())
    }
}

pub fn push_u64(out: &mut String, mut n: u64) {
    if n == 0 {
        out.push('0');
        return;
    }
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    while n > 0 {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
    }
    if let Ok(s) = std::str::from_utf8(&buf[i..]) {
        out.push_str(s);
    }
}

pub fn push_i64(out: &mut String, n: i64) {
    if n < 0 {
        out.push('-');
    }
    push_u64(out, n.unsigned_abs());
}

fn parse_i64_ascii(bytes: &[u8]) -> Option<i64> {
    let (&first, rest) = bytes.split_first()?;
    let (neg, digits) = if first == b'-' {
        (true, rest)
    } else {
        (false, bytes)
    };
    if digits.is_empty() {
        return None;
    }
    let mut acc: u64 = 0;
    for &b in digits {
        if !b.is_ascii_digit() {
            return None;
        }
        acc = acc.checked_mul(10)?.checked_add(u64::from(b - b'0'))?;
    }
    if neg {
        if acc == (i64::MAX as u64) + 1 {
            Some(i64::MIN)
        } else {
            i64::try_from(acc).ok().map(|v| -v)
        }
    } else {
        i64::try_from(acc).ok()
    }
}

pub fn write_json_str(out: &mut String, s: &str) {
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
                let b = c as u8;
                out.push_str("\\u00");
                const HEX: &[u8; 16] = b"0123456789abcdef";
                out.push(HEX[(b >> 4) as usize] as char);
                out.push(HEX[(b & 0x0f) as usize] as char);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JsonError {
    Syntax,
    Limit,
}

struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
    nodes: usize,
    max_depth: usize,
    max_nodes: usize,
    max_str_bytes: usize,
}

impl<'a> Parser<'a> {
    fn new(input: &'a str, max_depth: usize, max_nodes: usize, max_str_bytes: usize) -> Self {
        Self {
            bytes: input.as_bytes(),
            pos: 0,
            nodes: 0,
            max_depth,
            max_nodes,
            max_str_bytes,
        }
    }

    fn bump_node(&mut self) -> Result<(), JsonError> {
        self.nodes += 1;
        if self.nodes > self.max_nodes {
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

    fn parse_value(&mut self, depth: usize) -> Result<JsonValue, JsonError> {
        if depth > self.max_depth {
            return Err(JsonError::Limit);
        }
        self.bump_node()?;
        self.skip_ws();
        match self.peek().ok_or(JsonError::Syntax)? {
            b'n' => {
                self.expect_bytes(b"null")?;
                Ok(JsonValue::Null)
            }
            b't' => {
                self.expect_bytes(b"true")?;
                Ok(JsonValue::Bool(true))
            }
            b'f' => {
                self.expect_bytes(b"false")?;
                Ok(JsonValue::Bool(false))
            }
            b'"' => self.parse_string().map(JsonValue::Str),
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
                    // Valid UTF-8 multibyte character (input is &str).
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
            if out.len() > self.max_str_bytes {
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

    fn parse_number(&mut self) -> Result<JsonValue, JsonError> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        match self.peek() {
            Some(b'0') => self.pos += 1,
            Some(b'1'..=b'9') => {
                self.pos += 1;
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => return Err(JsonError::Syntax),
        }
        let mut is_float = false;
        if self.peek() == Some(b'.') {
            is_float = true;
            self.pos += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(JsonError::Syntax);
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            is_float = true;
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(JsonError::Syntax);
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        let raw_bytes = self.bytes.get(start..self.pos).ok_or(JsonError::Syntax)?;
        if !is_float
            && raw_bytes != b"-0"
            && let Some(i) = parse_i64_ascii(raw_bytes)
        {
            return Ok(JsonValue::Int(i));
        }
        let raw = std::str::from_utf8(raw_bytes).map_err(|_| JsonError::Syntax)?;
        Ok(JsonValue::RawNum(raw.to_owned()))
    }

    fn parse_array(&mut self, depth: usize) -> Result<JsonValue, JsonError> {
        self.pos += 1; // '['
        self.skip_ws();
        let mut items = Vec::new();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(JsonValue::Array(items));
        }
        loop {
            items.push(self.parse_value(depth)?);
            self.skip_ws();
            match self.next() {
                Some(b',') => continue,
                Some(b']') => return Ok(JsonValue::Array(items)),
                _ => return Err(JsonError::Syntax),
            }
        }
    }

    fn parse_object(&mut self, depth: usize) -> Result<JsonValue, JsonError> {
        self.pos += 1; // '{'
        self.skip_ws();
        let mut fields: Vec<(String, JsonValue)> = Vec::new();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(JsonValue::Object(fields));
        }
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return Err(JsonError::Syntax);
            }
            let key = self.parse_string()?;
            self.skip_ws();
            if self.next() != Some(b':') {
                return Err(JsonError::Syntax);
            }
            let val = self.parse_value(depth)?;
            fields.push((key, val));
            self.skip_ws();
            match self.next() {
                Some(b',') => continue,
                Some(b'}') => {
                    dedup_object_fields(&mut fields);
                    return Ok(JsonValue::Object(fields));
                }
                _ => return Err(JsonError::Syntax),
            }
        }
    }
}

/// Deduplicates object keys in O(N log N) time with zero key clones, preserving
/// first-seen key order and last-key-wins value semantics.
fn dedup_object_fields(fields: &mut Vec<(String, JsonValue)>) {
    if fields.len() <= 1 {
        return;
    }
    let mut order: Vec<usize> = (0..fields.len()).collect();
    order.sort_by(|&a, &b| {
        let ka = fields.get(a).map(|(k, _)| k.as_str()).unwrap_or("");
        let kb = fields.get(b).map(|(k, _)| k.as_str()).unwrap_or("");
        ka.cmp(kb).then_with(|| a.cmp(&b))
    });
    let has_dups = order.windows(2).any(|w| {
        let Some(&a) = w.first() else {
            return false;
        };
        let Some(&b) = w.get(1) else {
            return false;
        };
        fields.get(a).map(|(k, _)| k.as_str()) == fields.get(b).map(|(k, _)| k.as_str())
    });
    if !has_dups {
        return;
    }
    let mut removed = vec![false; fields.len()];
    let mut run_start = 0usize;
    while run_start < order.len() {
        let Some(&first) = order.get(run_start) else {
            break;
        };
        let mut run_end = run_start + 1;
        while let Some(&cur) = order.get(run_end) {
            if fields.get(first).map(|(k, _)| k.as_str())
                == fields.get(cur).map(|(k, _)| k.as_str())
            {
                run_end += 1;
            } else {
                break;
            }
        }
        if run_end - run_start > 1 {
            if let Some(&last) = order.get(run_end - 1)
                && first < last
                && let Some((head, tail)) = fields.split_at_mut_checked(last)
                && let (Some((_, dst)), Some((_, src))) = (head.get_mut(first), tail.first_mut())
            {
                std::mem::swap(dst, src);
            }
            for &dup_idx in order.get(run_start + 1..run_end).unwrap_or(&[]) {
                if let Some(slot) = removed.get_mut(dup_idx) {
                    *slot = true;
                }
            }
        }
        run_start = run_end;
    }
    let mut idx = 0usize;
    fields.retain(|_| {
        let keep = !removed.get(idx).copied().unwrap_or(false);
        idx += 1;
        keep
    });
}

pub fn parse_json(input: &str) -> Result<JsonValue, JsonError> {
    parse_json_with_limits(input, MAX_JSON_DEPTH, MAX_JSON_NODES, MAX_JSON_STR_BYTES)
}

pub fn parse_json_with_limits(
    input: &str,
    max_depth: usize,
    max_nodes: usize,
    max_str_bytes: usize,
) -> Result<JsonValue, JsonError> {
    let mut p = Parser::new(input, max_depth, max_nodes, max_str_bytes);
    let val = p.parse_value(0)?;
    p.skip_ws();
    if p.pos != p.bytes.len() {
        return Err(JsonError::Syntax);
    }
    Ok(val)
}

/// Unwraps a dot-separated envelope path (e.g. `"data"` or `"result.items"`)
/// and optionally projects selected fields on an object or every object in an array.
pub fn unwrap_and_project(
    value: JsonValue,
    unwrap_path: Option<&[String]>,
    project_fields: Option<&[String]>,
) -> Result<JsonValue, &'static str> {
    let mut current = value;
    if let Some(path) = unwrap_path {
        for seg in path {
            let next = match current {
                JsonValue::Object(fields) => {
                    fields.into_iter().find(|(k, _)| k == seg).map(|(_, v)| v)
                }
                _ => None,
            };
            let Some(found) = next else {
                return Err("response missing expected envelope field");
            };
            current = found;
        }
    }
    if let Some(keep) = project_fields {
        current = match current {
            JsonValue::Object(fields) => project_object(fields, keep),
            JsonValue::Array(items) => {
                let mut projected = Vec::with_capacity(items.len());
                for item in items {
                    match item {
                        JsonValue::Object(fields) => projected.push(project_object(fields, keep)),
                        other => projected.push(other),
                    }
                }
                JsonValue::Array(projected)
            }
            other => other,
        };
    }
    Ok(current)
}

fn project_object(fields: Vec<(String, JsonValue)>, keep: &[String]) -> JsonValue {
    let mut out = Vec::with_capacity(keep.len().min(fields.len()));
    for (k, v) in fields {
        if keep.iter().any(|allowed| allowed == &k) {
            out.push((k, v));
        }
    }
    JsonValue::Object(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_keys_preserve_first_order_and_last_value_n_log_n() {
        let parsed = parse_json(r#"{"b":1,"a":2,"b":3,"c":4,"a":5,"b":6}"#).expect("parse dups");
        assert_eq!(parsed.to_json_string(), r#"{"b":6,"a":5,"c":4}"#);
        assert_eq!(parsed.to_canonical_json(), r#"{"a":5,"b":6,"c":4}"#);

        // Large Complete-profile object with reverse-ordered keys + duplicate overwrites.
        let mut raw = String::from("{");
        for i in (0..4_000usize).rev() {
            if raw.len() > 1 {
                raw.push(',');
            }
            raw.push_str(&format!(r#""k_{i:04}":{i}"#));
        }
        raw.push_str(r#","k_0000":99999,"k_3999":88888}"#);
        let big = parse_json_with_limits(
            &raw,
            MAX_JSON_DEPTH,
            COMPLETE_MAX_JSON_NODES,
            MAX_JSON_STR_BYTES,
        )
        .expect("parse large object");
        assert_eq!(big.as_object().map(<[_]>::len), Some(4_000));
        assert_eq!(big.get("k_0000"), Some(&JsonValue::Int(99_999)));
        assert_eq!(big.get("k_3999"), Some(&JsonValue::Int(88_888)));
        let canonical = big.try_to_canonical_json().expect("canonical large object");
        assert!(canonical.starts_with(r#"{"k_0000":99999,"k_0001":1,"#));
        assert!(canonical.ends_with(r#","k_3999":88888}"#));
    }

    #[test]
    fn write_depth_supports_wrapper_headroom_and_fails_closed_above_limit() {
        let mut v36 = JsonValue::Str("ok".to_owned());
        for _ in 0..MAX_WRITE_JSON_DEPTH {
            v36 = JsonValue::Object(vec![("n".to_owned(), v36)]);
        }
        let s36 = v36
            .try_to_canonical_json()
            .expect("depth == MAX_WRITE_JSON_DEPTH must serialize");
        assert!(s36.contains(r#""ok""#));
        assert!(!s36.contains("null"));

        let v37 = JsonValue::Object(vec![("n".to_owned(), v36)]);
        assert_eq!(v37.try_to_canonical_json(), Err(JsonError::Limit));
        assert_eq!(v37.try_to_json_string(), Err(JsonError::Limit));
    }
}
