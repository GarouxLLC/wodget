//! Bounded schema-directed JSON decoding. Numeric lexemes are retained by serde_json.
use crate::{
    ast::{Program, Type, Value},
    values::scalar,
};
pub const MAX_BYTES: usize = crate::limits::DEFAULT.value_bytes;
pub const MAX_NODES: usize = crate::limits::DEFAULT.value_nodes;
/// Frames containing declared special document fields have a separate ceiling.
/// Ordinary subtrees still enforce their unchanged list/node/text/byte budgets.
pub const MAX_CONTENT_BYTES: usize = crate::limits::DEFAULT.content_wire_bytes;
pub fn decode(p: &Program, t: &Type, raw: &str) -> Result<Value, String> {
    decode_with_links(p, t, raw, &super::documents::NoLinks)
}
pub fn decode_with_links(
    p: &Program,
    t: &Type,
    raw: &str,
    policy: &impl super::documents::LinkAdmission,
) -> Result<Value, String> {
    let frame_limit = super::documents::frame_limit(p, t)?;
    let content = super::documents::contains(p, t)?;
    if raw.len() > frame_limit {
        return Err("wire byte budget".into());
    }
    let (v, oversized_objects) = if content {
        parse_bounded_spans(
            raw,
            crate::limits::content_wire_nodes(),
            crate::limits::document_nodes(),
        )?
    } else {
        (parse(raw)?, vec![])
    };
    let value = convert(p, t, &v, 0, &mut 0, &mut 0, policy)?;
    // The response frame can exceed a document's own raw-input ceiling. Keep
    // original object spans, including whitespace/escape spelling, independently
    // of the normalized representation used by the document codec.
    for path in oversized_objects {
        let mut at = Some(&value);
        for key in path {
            at = match at {
                Some(Value::Object(fields)) => fields.get(&key),
                Some(Value::List(items)) => key.parse::<usize>().ok().and_then(|i| items.get(i)),
                _ => None,
            };
        }
        if matches!(at, Some(Value::Document(_))) {
            return Err("document raw byte budget".into());
        }
    }
    preflight(&value, 0, &mut 0, &mut 0)?;
    if content
        && serde_json::to_vec(&ordinary(&value))
            .map_err(|_| "wire encoding")?
            .len()
            > crate::limits::value_bytes()
    {
        return Err("ordinary wire byte budget".into());
    }
    Ok(value)
}

fn ordinary(value: &Value) -> serde_json::Value {
    match value {
        Value::Document(_) | Value::DocumentValue(_) | Value::DocText(_) => serde_json::Value::Null,
        Value::List(items) => serde_json::Value::Array(items.iter().map(ordinary).collect()),
        Value::Object(fields) => serde_json::Value::Object(
            fields
                .iter()
                .map(|(k, v)| (k.clone(), ordinary(v)))
                .collect(),
        ),
        _ => serde_json::to_value(value).expect("admitted primitive value"),
    }
}
/// Closed JSON reader, shared limits with the emitted reader. In particular,
/// duplicate object keys reject instead of silently overwriting earlier fields.
fn parse(raw: &str) -> Result<serde_json::Value, String> {
    parse_bounded(
        raw,
        crate::limits::value_nodes(),
        crate::limits::list_items(),
    )
}
/// Internal schema-specific readers may select their own traversal/list budget.
/// Ordinary decode still uses crate::limits::value_nodes()/1000 and its unchanged frame ceiling.
pub(crate) fn parse_bounded(
    raw: &str,
    max_nodes: usize,
    max_items: usize,
) -> Result<serde_json::Value, String> {
    Ok(parse_bounded_spans(raw, max_nodes, max_items)?.0)
}
/// Internal tagged protocols need additional JSON envelope depth; legacy wire
/// admission retains its original depth limit and all original call sites.
pub(crate) fn parse_tagged(
    raw: &str,
    max_nodes: usize,
    max_items: usize,
) -> Result<serde_json::Value, String> {
    Ok(parse_with_depth(raw, max_nodes, max_items, crate::limits::json_depth())?.0)
}
type ParsedSpans = (serde_json::Value, Vec<Vec<String>>);
fn parse_bounded_spans(
    raw: &str,
    max_nodes: usize,
    max_items: usize,
) -> Result<ParsedSpans, String> {
    parse_with_depth(raw, max_nodes, max_items, crate::limits::value_depth())
}
fn parse_with_depth(
    raw: &str,
    max_nodes: usize,
    max_items: usize,
    max_depth: usize,
) -> Result<ParsedSpans, String> {
    struct Reader<'a> {
        raw: &'a str,
        at: usize,
        nodes: usize,
        max_nodes: usize,
        max_items: usize,
        max_depth: usize,
        path: Vec<String>,
        oversized_objects: Vec<Vec<String>>,
    }
    impl Reader<'_> {
        fn ws(&mut self) {
            while self
                .raw
                .as_bytes()
                .get(self.at)
                .is_some_and(|c| b" \t\r\n".contains(c))
            {
                self.at += 1;
            }
        }
        fn string(&mut self) -> Result<String, String> {
            let start = self.at;
            self.at += 1;
            while self.at < self.raw.len() {
                let c = self.raw.as_bytes()[self.at];
                self.at += 1;
                if c == b'"' {
                    return serde_json::from_str(&self.raw[start..self.at])
                        .map_err(|_| "invalid JSON string".into());
                }
                if c == b'\\' {
                    self.at += 1;
                }
            }
            Err("unterminated JSON string".into())
        }
        fn value(&mut self, depth: usize) -> Result<serde_json::Value, String> {
            self.nodes += 1;
            if depth > self.max_depth || self.nodes > self.max_nodes {
                return Err("wire work budget".into());
            }
            self.ws();
            match self.raw.as_bytes().get(self.at).copied() {
                Some(b'"') => Ok(serde_json::Value::String(self.string()?)),
                Some(b'[') => {
                    self.at += 1;
                    let mut items = vec![];
                    self.ws();
                    if self.raw.as_bytes().get(self.at) == Some(&b']') {
                        self.at += 1;
                        return Ok(serde_json::Value::Array(items));
                    }
                    loop {
                        if items.len() >= self.max_items {
                            return Err("wire list budget".into());
                        }
                        self.path.push(items.len().to_string());
                        items.push(self.value(depth + 1)?);
                        self.path.pop();
                        self.ws();
                        match self.raw.as_bytes().get(self.at) {
                            Some(b']') => {
                                self.at += 1;
                                return Ok(serde_json::Value::Array(items));
                            }
                            Some(b',') => self.at += 1,
                            _ => return Err("invalid JSON array".into()),
                        }
                    }
                }
                Some(b'{') => {
                    let start = self.at;
                    self.at += 1;
                    let mut fields = serde_json::Map::new();
                    self.ws();
                    if self.raw.as_bytes().get(self.at) == Some(&b'}') {
                        self.at += 1;
                        return Ok(serde_json::Value::Object(fields));
                    }
                    loop {
                        self.ws();
                        if self.raw.as_bytes().get(self.at) != Some(&b'"') {
                            return Err("invalid JSON key".into());
                        }
                        let name = self.string()?;
                        self.ws();
                        if self.raw.as_bytes().get(self.at) != Some(&b':') {
                            return Err("invalid JSON object".into());
                        }
                        self.at += 1;
                        self.path.push(name.clone());
                        let v = self.value(depth + 1)?;
                        self.path.pop();
                        if fields.insert(name, v).is_some() {
                            return Err("duplicate JSON key".into());
                        }
                        self.ws();
                        match self.raw.as_bytes().get(self.at) {
                            Some(b'}') => {
                                self.at += 1;
                                if self.at - start > crate::limits::document_wire_bytes() {
                                    self.oversized_objects.push(self.path.clone());
                                }
                                return Ok(serde_json::Value::Object(fields));
                            }
                            Some(b',') => self.at += 1,
                            _ => return Err("invalid JSON object".into()),
                        }
                    }
                }
                _ => {
                    for (s, v) in [
                        ("null", serde_json::Value::Null),
                        ("true", serde_json::Value::Bool(true)),
                        ("false", serde_json::Value::Bool(false)),
                    ] {
                        if self.raw[self.at..].starts_with(s) {
                            self.at += s.len();
                            return Ok(v);
                        }
                    }
                    let start = self.at;
                    while self
                        .raw
                        .as_bytes()
                        .get(self.at)
                        .is_some_and(|c| b"-+0123456789.eE".contains(c))
                    {
                        self.at += 1;
                    }
                    if start == self.at {
                        return Err("invalid JSON value".into());
                    }
                    let number: serde_json::Number =
                        serde_json::from_str(&self.raw[start..self.at])
                            .map_err(|_| "invalid JSON number")?;
                    Ok(serde_json::Value::Number(number))
                }
            }
        }
    }
    let mut reader = Reader {
        raw,
        at: 0,
        nodes: 0,
        max_nodes,
        max_items,
        max_depth,
        path: vec![],
        oversized_objects: vec![],
    };
    let value = reader.value(0)?;
    reader.ws();
    if reader.at != raw.len() {
        return Err("trailing JSON input".into());
    }
    Ok((value, reader.oversized_objects))
}
fn convert(
    p: &Program,
    t: &Type,
    v: &serde_json::Value,
    depth: usize,
    nodes: &mut usize,
    special: &mut usize,
    policy: &impl super::documents::LinkAdmission,
) -> Result<Value, String> {
    *nodes += 1;
    if depth > crate::limits::value_depth() || *nodes > crate::limits::value_nodes() {
        return Err("wire work budget".into());
    }
    if matches!(t, Type::Document | Type::DocText) {
        *special += 1;
        if *special > crate::limits::content_slots() {
            return Err("document response field budget".into());
        }
    }
    if let Some(s) = scalar(p, t) {
        let raw = match (s, v) {
            (super::Scalar::Integer { .. }, serde_json::Value::Number(n)) => n.to_string(),
            (_, serde_json::Value::String(s)) => s.clone(),
            _ => return Err("scalar wire type".into()),
        };
        // Integer wire values must be JSON integer tokens, never quoted digits.
        if matches!(s, super::Scalar::Integer { .. }) && !v.is_number() {
            return Err("integer wire type".into());
        }
        return s
            .normalize(&raw)
            .map(Value::Text)
            .ok_or("scalar constraint".into());
    }
    if let Some(variants) = crate::language::builtins::variants(p, t) {
        let fields = v
            .as_object()
            .filter(|f| f.len() == 2)
            .ok_or("closed union fields")?;
        let tag = fields
            .get("tag")
            .and_then(|v| v.as_str())
            .ok_or("union tag")?;
        let (_, ty) = variants
            .iter()
            .find(|(name, _)| name == tag)
            .ok_or("unknown union tag")?;
        let payload = fields.get("value").ok_or("union value")?;
        let value = match ty {
            Some(ty) => convert(p, ty, payload, depth + 1, nodes, special, policy)?,
            None if payload.is_null() => Value::Null,
            None => return Err("unit union value".into()),
        };
        return Ok(Value::Object(std::collections::BTreeMap::from([
            ("tag".into(), Value::Text(tag.into())),
            ("value".into(), value),
        ])));
    }
    Ok(match (t, v) {
        (Type::Document, _) => Value::Document(
            super::documents::decode(&v.to_string(), policy)
                .map_err(|e| format!("document {e:?}"))?,
        ),
        (Type::DocText, serde_json::Value::String(s)) => Value::DocText(
            super::documents::DocText::new(s).map_err(|e| format!("doc_text {e:?}"))?,
        ),
        (Type::Patch(inner), serde_json::Value::Object(fields)) => {
            let Type::Record(name) = inner.as_ref() else {
                return Err("patch requires record".into());
            };
            let r = p
                .records
                .iter()
                .find(|r| &r.name == name)
                .ok_or("patch record")?;
            Value::Object(
                fields
                    .iter()
                    .map(|(k, v)| {
                        let f = r
                            .fields
                            .iter()
                            .find(|f| &f.name == k)
                            .ok_or("unknown patch field")?;
                        Ok((
                            k.clone(),
                            convert(p, &f.ty, v, depth + 1, nodes, special, policy)?,
                        ))
                    })
                    .collect::<Result<_, String>>()?,
            )
        }
        (Type::Option(_), serde_json::Value::Null) => Value::Null,
        (Type::Option(t), v) => return convert(p, t, v, depth + 1, nodes, special, policy),
        (Type::Text, serde_json::Value::String(s)) if s.len() <= crate::limits::text_bytes() => {
            Value::Text(s.clone())
        }
        (Type::Number, serde_json::Value::Number(n)) => Value::Number(
            n.as_f64()
                .filter(|n| n.is_finite())
                .ok_or("finite number required")?,
        ),
        (Type::Bool, serde_json::Value::Bool(b)) => Value::Bool(*b),
        (Type::List(t), serde_json::Value::Array(items))
            if items.len() <= crate::limits::list_items() =>
        {
            Value::List(
                items
                    .iter()
                    .map(|v| convert(p, t, v, depth + 1, nodes, special, policy))
                    .collect::<Result<_, _>>()?,
            )
        }
        (Type::Record(name), serde_json::Value::Object(fields)) => {
            let builtin = crate::language::builtins::record_for(p, name);
            let r = p
                .records
                .iter()
                .find(|r| &r.name == name)
                .or(builtin.as_ref())
                .ok_or("unsupported wire record")?;
            if fields.len() != r.fields.len() {
                return Err("closed record fields".into());
            }
            Value::Object(
                r.fields
                    .iter()
                    .map(|f| {
                        Ok((
                            f.name.clone(),
                            convert(
                                p,
                                &f.ty,
                                fields.get(&f.name).ok_or("missing field")?,
                                depth + 1,
                                nodes,
                                special,
                                policy,
                            )?,
                        ))
                    })
                    .collect::<Result<_, String>>()?,
            )
        }
        _ => return Err("wire shape mismatch".into()),
    })
}
pub(crate) fn preflight(
    v: &Value,
    depth: usize,
    nodes: &mut usize,
    bytes: &mut usize,
) -> Result<(), String> {
    *nodes += 1;
    if depth > crate::limits::value_depth() || *nodes > crate::limits::value_nodes() {
        return Err("wire work budget".into());
    }
    match v {
        Value::Text(s) => {
            *bytes += s.len();
            if *bytes > crate::limits::value_bytes() {
                return Err("wire byte budget".into());
            }
        }
        Value::List(items) => {
            if items.len() > crate::limits::list_items() {
                return Err("wire list budget".into());
            }
            for v in items {
                preflight(v, depth + 1, nodes, bytes)?;
            }
        }
        Value::Object(fields) => {
            for (k, v) in fields {
                *bytes += k.len();
                if *bytes > crate::limits::value_bytes() {
                    return Err("wire byte budget".into());
                }
                preflight(v, depth + 1, nodes, bytes)?;
            }
        }
        _ => (),
    }
    Ok(())
}
pub fn encode(p: &Program, t: &Type, value: &Value) -> Result<String, String> {
    encode_with_links(p, t, value, &super::documents::NoLinks)
}
pub fn encode_with_links(
    p: &Program,
    t: &Type,
    value: &Value,
    policy: &impl super::documents::LinkAdmission,
) -> Result<String, String> {
    preflight(value, 0, &mut 0, &mut 0)?;
    fn write(p: &Program, t: &Type, v: &Value) -> Result<serde_json::Value, String> {
        if let Some(variants) = crate::language::builtins::variants(p, t) {
            let Value::Object(fields) = v else {
                return Err("union representation".into());
            };
            let Some(Value::Text(tag)) = fields.get("tag") else {
                return Err("union tag".into());
            };
            let (_, ty) = variants
                .iter()
                .find(|(name, _)| name == tag)
                .ok_or("unknown union tag")?;
            let payload = fields.get("value").ok_or("union value")?;
            let value = match ty {
                Some(ty) => write(p, ty, payload)?,
                None if matches!(payload, Value::Null) => serde_json::Value::Null,
                None => return Err("unit union value".into()),
            };
            if fields.len() != 2 {
                return Err("closed union fields".into());
            }
            return Ok(serde_json::json!({"tag":tag,"value":value}));
        }
        match (t, v) {
            (Type::DocumentValue, _) | (_, Value::DocumentValue(_)) => {
                return Err("document_value is actor-local; use document_snapshot".into());
            }
            (Type::Document, Value::Document(document)) => {
                return serde_json::from_str(document.canonical())
                    .map_err(|_| "document encoding".into());
            }
            (Type::DocText, Value::DocText(text)) => {
                return Ok(serde_json::Value::String(text.as_str().to_owned()));
            }
            (Type::Document | Type::DocText, _) => {
                return Err("special document representation".into());
            }
            (Type::Option(_), _) => (),
            (_, Value::Document(_) | Value::DocText(_)) => {
                return Err("special document type mismatch".into());
            }
            _ => (),
        }
        if let Some(scalar) = scalar(p, t) {
            let Value::Text(s) = v else {
                return Err("scalar representation".into());
            };
            let s = scalar.normalize(s).ok_or("scalar encoding")?;
            return if matches!(scalar, super::Scalar::Integer { .. }) {
                serde_json::from_str(&s).map_err(|_| "integer encoding".into())
            } else {
                Ok(serde_json::Value::String(s))
            };
        }
        match (t, v) {
            (Type::Patch(inner), Value::Object(fields)) => {
                let Type::Record(name) = inner.as_ref() else {
                    return Err("patch requires record".into());
                };
                let r = p
                    .records
                    .iter()
                    .find(|r| &r.name == name)
                    .ok_or("patch record")?;
                Ok(serde_json::Value::Object(
                    fields
                        .iter()
                        .map(|(k, v)| {
                            let f = r
                                .fields
                                .iter()
                                .find(|f| &f.name == k)
                                .ok_or("unknown patch field")?;
                            Ok((k.clone(), write(p, &f.ty, v)?))
                        })
                        .collect::<Result<_, String>>()?,
                ))
            }
            (Type::Option(_), Value::Null) => Ok(serde_json::Value::Null),
            (Type::Option(t), v) => write(p, t, v),
            (Type::List(t), Value::List(items)) => Ok(serde_json::Value::Array(
                items
                    .iter()
                    .map(|v| write(p, t, v))
                    .collect::<Result<_, _>>()?,
            )),
            (Type::Record(name), Value::Object(fields)) => {
                let builtin = crate::language::builtins::record_for(p, name);
                let r = p
                    .records
                    .iter()
                    .find(|r| &r.name == name)
                    .or(builtin.as_ref())
                    .ok_or("wire record")?;
                if fields.len() != r.fields.len() {
                    return Err("closed record fields".into());
                }
                Ok(serde_json::Value::Object(
                    r.fields
                        .iter()
                        .map(|f| {
                            Ok((
                                f.name.clone(),
                                write(p, &f.ty, fields.get(&f.name).ok_or("missing field")?)?,
                            ))
                        })
                        .collect::<Result<_, String>>()?,
                ))
            }
            _ => serde_json::to_value(v).map_err(|_| "encoding".into()),
        }
    }
    let raw = serde_json::to_string(&write(p, t, value)?).map_err(|_| "encoding")?;
    // Check the same aggregate/depth constraints on both directions.
    decode_with_links(p, t, &raw, policy)?;
    Ok(raw)
}
