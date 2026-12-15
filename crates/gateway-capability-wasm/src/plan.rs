//! Declarative REST/JSON Gateway operation plan types, strict validation, and
//! closed `FailureCode` mapping.

use crate::json::{JsonValue, parse_json, write_json_str};

pub const PLAN_VERSION: u32 = 1;
pub const MAX_OPS: usize = 256;
pub const MAX_SEGMENTS: usize = 64;
pub const MAX_QUERY_PARAMS: usize = 64;
pub const MAX_HEADERS: usize = 32;
pub const MAX_PROJECT_FIELDS: usize = 128;
pub const DEFAULT_MAX_BODY_BYTES: usize = 65_536;
pub const DEFAULT_MAX_RESPONSE_BYTES: usize = 262_144;
pub const MAX_PAYLOAD_BYTES: usize = 1024 * 1024;
pub const DEFAULT_MAX_FIELD_BYTES: usize = 1024;

/// Closed 9-code `FailureCode` set matching `src/boundary/model.rs::FailureCode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureCode {
    Denied,
    Forbidden,
    NotFound,
    Conflict,
    SessionExpired,
    AuthRequired,
    Protocol,
    Budget,
    Unavailable,
}

impl FailureCode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Denied => "denied",
            Self::Forbidden => "forbidden",
            Self::NotFound => "not_found",
            Self::Conflict => "conflict",
            Self::SessionExpired => "session_expired",
            Self::AuthRequired => "auth_required",
            Self::Protocol => "protocol",
            Self::Budget => "budget",
            Self::Unavailable => "unavailable",
        }
    }

    pub fn from_http_status(status: u32) -> Option<Self> {
        match status {
            200..=299 => None,
            401 => Some(Self::AuthRequired),
            403 => Some(Self::Forbidden),
            404 | 410 => Some(Self::NotFound),
            409 | 412 | 422 => Some(Self::Conflict),
            413 | 429 => Some(Self::Budget),
            400..=499 => Some(Self::Protocol),
            500..=599 => Some(Self::Unavailable),
            _ => Some(Self::Protocol),
        }
    }

    pub fn to_error_json(self, message: &str) -> Vec<u8> {
        let mut out = String::with_capacity(32 + message.len());
        out.push_str("{\"code\":");
        write_json_str(&mut out, self.as_str());
        out.push_str(",\"message\":");
        write_json_str(&mut out, message);
        out.push('}');
        out.into_bytes()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpKind {
    Http,
    Local,
    Stream,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HttpMethod {
    Get = 0,
    Post = 1,
    Put = 2,
    Patch = 3,
    Delete = 4,
}

impl HttpMethod {
    pub const fn code(self) -> u8 {
        self as u8
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Patch => "PATCH",
            Self::Delete => "DELETE",
        }
    }

    pub fn parse(val: &JsonValue) -> Option<Self> {
        if let Some(s) = val.as_str() {
            match s {
                "GET" => Some(Self::Get),
                "POST" => Some(Self::Post),
                "PUT" => Some(Self::Put),
                "PATCH" => Some(Self::Patch),
                "DELETE" => Some(Self::Delete),
                _ => None,
            }
        } else if let Some(n) = val.as_u64() {
            match n {
                0 => Some(Self::Get),
                1 => Some(Self::Post),
                2 => Some(Self::Put),
                3 => Some(Self::Patch),
                4 => Some(Self::Delete),
                _ => None,
            }
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BodyMode {
    None,
    JsonArg,
    JsonField,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalMode {
    Echo,
    Static,
    Project,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PathSegment {
    Literal(String),
    Param(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryParamRule {
    pub name: String,
    pub arg_field: String,
    pub required: bool,
    pub max_bytes: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeaderRule {
    pub name: String,
    pub arg_field: String,
    pub max_bytes: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OpPlan {
    pub op_id: u32,
    pub kind: OpKind,
    pub origin_id: u32,
    pub origin: Option<String>,
    pub method: HttpMethod,
    pub credentials: u8,
    pub path_segments: Vec<PathSegment>,
    pub query_params: Vec<QueryParamRule>,
    pub fixed_headers: Vec<(String, String)>,
    pub allowed_headers: Vec<HeaderRule>,
    pub body_mode: BodyMode,
    pub body_field: Option<String>,
    pub max_body_bytes: usize,
    pub max_response_bytes: usize,
    pub response_unwrap: Option<Vec<String>>,
    pub response_project: Option<Vec<String>>,
    pub local_mode: LocalMode,
    pub local_result: JsonValue,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GatewayPlan {
    pub ops: Vec<OpPlan>,
}

impl GatewayPlan {
    pub fn find_op(&self, op_id: u32) -> Option<&OpPlan> {
        self.ops.iter().find(|op| op.op_id == op_id)
    }

    pub fn parse_json_bytes(bytes: &[u8]) -> Result<Self, PlanError> {
        let text = std::str::from_utf8(bytes).map_err(|_| PlanError::Utf8)?;
        let root = parse_json(text).map_err(|_| PlanError::Invalid)?;
        let Some(ver) = root.get("version").and_then(JsonValue::as_u32) else {
            return Err(PlanError::Invalid);
        };
        if ver != PLAN_VERSION {
            return Err(PlanError::Invalid);
        }
        let Some(ops_arr) = root.get("ops").and_then(JsonValue::as_array) else {
            return Err(PlanError::Invalid);
        };
        if ops_arr.len() > MAX_OPS {
            return Err(PlanError::Limit);
        }
        let mut ops = Vec::with_capacity(ops_arr.len());
        for (idx, item) in ops_arr.iter().enumerate() {
            let op = parse_op_plan(item, idx as u32)?;
            if ops
                .iter()
                .any(|existing: &OpPlan| existing.op_id == op.op_id)
            {
                return Err(PlanError::Invalid);
            }
            ops.push(op);
        }
        Ok(Self { ops })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlanError {
    Utf8,
    Invalid,
    Limit,
}

fn parse_op_plan(val: &JsonValue, default_id: u32) -> Result<OpPlan, PlanError> {
    if val.as_object().is_none() {
        return Err(PlanError::Invalid);
    }
    let op_id = match val.get("op_id") {
        None | Some(JsonValue::Null) => default_id,
        Some(v) => v.as_u32().ok_or(PlanError::Invalid)?,
    };
    let kind = match val.get("kind").and_then(JsonValue::as_str) {
        None | Some("http") => OpKind::Http,
        Some("local") => OpKind::Local,
        Some("stream") => OpKind::Stream,
        Some(_) => return Err(PlanError::Invalid),
    };
    let origin_id = match val.get("origin_id") {
        None | Some(JsonValue::Null) => {
            if kind == OpKind::Local {
                0
            } else {
                1
            }
        }
        Some(v) => v.as_u32().ok_or(PlanError::Invalid)?,
    };
    if kind != OpKind::Local && origin_id == 0 {
        return Err(PlanError::Invalid);
    }
    let origin = match val.get("origin") {
        None | Some(JsonValue::Null) => None,
        Some(v) => {
            if kind == OpKind::Local {
                return Err(PlanError::Invalid);
            }
            let s = v.as_str().ok_or(PlanError::Invalid)?;
            if !is_valid_origin(s) {
                return Err(PlanError::Invalid);
            }
            Some(s.to_owned())
        }
    };
    let method = match val.get("method") {
        None | Some(JsonValue::Null) => HttpMethod::Get,
        Some(v) => HttpMethod::parse(v).ok_or(PlanError::Invalid)?,
    };
    let credentials = match val.get("credentials") {
        None | Some(JsonValue::Null) => 0u8,
        Some(v) => {
            if let Some(s) = v.as_str() {
                match s {
                    "omit" => 0,
                    "same-origin" => 1,
                    _ => return Err(PlanError::Invalid),
                }
            } else if let Some(n) = v.as_u64() {
                match n {
                    0 => 0,
                    1 => 1,
                    _ => return Err(PlanError::Invalid),
                }
            } else {
                return Err(PlanError::Invalid);
            }
        }
    };

    let path_segments = if kind == OpKind::Local {
        Vec::new()
    } else {
        let tmpl = val
            .get("path_template")
            .and_then(JsonValue::as_str)
            .ok_or(PlanError::Invalid)?;
        parse_path_template(tmpl)?
    };

    let mut query_params = Vec::new();
    if let Some(qp_val) = val.get("query_params")
        && !qp_val.is_null()
    {
        let arr = qp_val.as_array().ok_or(PlanError::Invalid)?;
        if arr.len() > MAX_QUERY_PARAMS {
            return Err(PlanError::Limit);
        }
        for q in arr {
            let name = q
                .get("name")
                .and_then(JsonValue::as_str)
                .ok_or(PlanError::Invalid)?;
            if name.is_empty() || !is_valid_field_bytes(name.as_bytes()) {
                return Err(PlanError::Invalid);
            }
            let arg_field = q
                .get("arg_field")
                .and_then(JsonValue::as_str)
                .unwrap_or(name);
            if arg_field.is_empty() {
                return Err(PlanError::Invalid);
            }
            let required = match q.get("required") {
                None | Some(JsonValue::Null) => true,
                Some(v) => v.as_bool().ok_or(PlanError::Invalid)?,
            };
            let max_bytes = q
                .get("max_bytes")
                .and_then(JsonValue::as_usize)
                .unwrap_or(DEFAULT_MAX_FIELD_BYTES)
                .min(MAX_PAYLOAD_BYTES);
            query_params.push(QueryParamRule {
                name: name.to_owned(),
                arg_field: arg_field.to_owned(),
                required,
                max_bytes,
            });
        }
    }

    let mut fixed_headers = Vec::new();
    if let Some(fh_val) = val.get("fixed_headers")
        && !fh_val.is_null()
    {
        let arr = fh_val.as_array().ok_or(PlanError::Invalid)?;
        if arr.len() > MAX_HEADERS {
            return Err(PlanError::Limit);
        }
        for pair in arr {
            let items = pair.as_array().ok_or(PlanError::Invalid)?;
            let [k_val, v_val] = items else {
                return Err(PlanError::Invalid);
            };
            let k = k_val.as_str().ok_or(PlanError::Invalid)?;
            let v = v_val.as_str().ok_or(PlanError::Invalid)?;
            if !is_valid_header_name(k)
                || is_forbidden_actor_header(k)
                || !is_valid_field_bytes(v.as_bytes())
            {
                return Err(PlanError::Invalid);
            }
            if fixed_headers.iter().any(|(existing, _)| existing == k) {
                return Err(PlanError::Invalid);
            }
            fixed_headers.push((k.to_owned(), v.to_owned()));
        }
    }

    let mut allowed_headers: Vec<HeaderRule> = Vec::new();
    if let Some(ah_val) = val.get("allowed_headers")
        && !ah_val.is_null()
    {
        let arr = ah_val.as_array().ok_or(PlanError::Invalid)?;
        if fixed_headers.len() + arr.len() > MAX_HEADERS {
            return Err(PlanError::Limit);
        }
        for h in arr {
            let name = h
                .get("name")
                .and_then(JsonValue::as_str)
                .ok_or(PlanError::Invalid)?;
            if !is_valid_header_name(name)
                || is_forbidden_actor_header(name)
                || fixed_headers.iter().any(|(existing, _)| existing == name)
                || allowed_headers.iter().any(|existing| existing.name == name)
            {
                return Err(PlanError::Invalid);
            }
            let arg_field = h
                .get("arg_field")
                .and_then(JsonValue::as_str)
                .unwrap_or(name);
            if arg_field.is_empty() {
                return Err(PlanError::Invalid);
            }
            let max_bytes = h
                .get("max_bytes")
                .and_then(JsonValue::as_usize)
                .unwrap_or(DEFAULT_MAX_FIELD_BYTES)
                .min(MAX_PAYLOAD_BYTES);
            allowed_headers.push(HeaderRule {
                name: name.to_owned(),
                arg_field: arg_field.to_owned(),
                max_bytes,
            });
        }
    }

    let body_mode = match val.get("body_mode").and_then(JsonValue::as_str) {
        None => match method {
            HttpMethod::Get | HttpMethod::Delete => BodyMode::None,
            HttpMethod::Post | HttpMethod::Put | HttpMethod::Patch => BodyMode::JsonArg,
        },
        Some("none") => BodyMode::None,
        Some("json_arg") => BodyMode::JsonArg,
        Some("json_field") => BodyMode::JsonField,
        Some(_) => return Err(PlanError::Invalid),
    };
    if method == HttpMethod::Get && body_mode != BodyMode::None {
        return Err(PlanError::Invalid);
    }
    let body_field = match val.get("body_field") {
        None | Some(JsonValue::Null) => None,
        Some(v) => {
            let s = v.as_str().ok_or(PlanError::Invalid)?;
            if s.is_empty() {
                return Err(PlanError::Invalid);
            }
            Some(s.to_owned())
        }
    };
    if body_mode == BodyMode::JsonField && body_field.is_none() {
        return Err(PlanError::Invalid);
    }

    let max_body_bytes = match val.get("max_body_bytes") {
        None | Some(JsonValue::Null) => DEFAULT_MAX_BODY_BYTES,
        Some(v) => {
            let n = v.as_usize().ok_or(PlanError::Invalid)?;
            if n > MAX_PAYLOAD_BYTES {
                return Err(PlanError::Limit);
            }
            n
        }
    };
    let max_response_bytes = match val.get("max_response_bytes") {
        None | Some(JsonValue::Null) => DEFAULT_MAX_RESPONSE_BYTES,
        Some(v) => {
            let n = v.as_usize().ok_or(PlanError::Invalid)?;
            if n == 0 || n > MAX_PAYLOAD_BYTES {
                return Err(PlanError::Limit);
            }
            n
        }
    };

    let response_unwrap = match val.get("response_unwrap") {
        None | Some(JsonValue::Null) => None,
        Some(v) => {
            let path = v.as_str().ok_or(PlanError::Invalid)?;
            if path.is_empty() {
                return Err(PlanError::Invalid);
            }
            let parts: Vec<String> = path.split('.').map(str::to_owned).collect();
            if parts.iter().any(String::is_empty) || parts.len() > 16 {
                return Err(PlanError::Invalid);
            }
            Some(parts)
        }
    };

    let response_project = match val.get("response_project") {
        None | Some(JsonValue::Null) => None,
        Some(v) => {
            let arr = v.as_array().ok_or(PlanError::Invalid)?;
            if arr.len() > MAX_PROJECT_FIELDS {
                return Err(PlanError::Limit);
            }
            let mut fields = Vec::with_capacity(arr.len());
            for item in arr {
                let s = item.as_str().ok_or(PlanError::Invalid)?;
                if s.is_empty() {
                    return Err(PlanError::Invalid);
                }
                fields.push(s.to_owned());
            }
            Some(fields)
        }
    };

    let local_mode = match val.get("local_mode").and_then(JsonValue::as_str) {
        None | Some("echo") => LocalMode::Echo,
        Some("static") => LocalMode::Static,
        Some("project") => LocalMode::Project,
        Some(_) => return Err(PlanError::Invalid),
    };
    let local_result = val.get("local_result").cloned().unwrap_or(JsonValue::Null);

    Ok(OpPlan {
        op_id,
        kind,
        origin_id,
        origin,
        method,
        credentials,
        path_segments,
        query_params,
        fixed_headers,
        allowed_headers,
        body_mode,
        body_field,
        max_body_bytes,
        max_response_bytes,
        response_unwrap,
        response_project,
        local_mode,
        local_result,
    })
}

fn parse_path_template(tmpl: &str) -> Result<Vec<PathSegment>, PlanError> {
    let Some(rest) = tmpl.strip_prefix('/') else {
        return Err(PlanError::Invalid);
    };
    if rest.contains('?') || rest.contains('#') {
        return Err(PlanError::Invalid);
    }
    if rest.is_empty() {
        return Ok(Vec::new());
    }
    let mut segments = Vec::new();
    for raw in rest.split('/') {
        if raw.is_empty() {
            return Err(PlanError::Invalid);
        }
        if let Some(param) = raw.strip_prefix(':') {
            if param.is_empty()
                || !param
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            {
                return Err(PlanError::Invalid);
            }
            segments.push(PathSegment::Param(param.to_owned()));
        } else {
            if !is_valid_path_segment(raw) {
                return Err(PlanError::Invalid);
            }
            segments.push(PathSegment::Literal(raw.to_owned()));
        }
        if segments.len() > MAX_SEGMENTS {
            return Err(PlanError::Limit);
        }
    }
    Ok(segments)
}

/// Validates a canonical HTTP(S) origin string (`scheme://host[:port]`) with no
/// path, trailing slash, query, fragment, userinfo, whitespace, or control bytes.
pub fn is_valid_origin(origin: &str) -> bool {
    if origin.len() > 256 || !origin.bytes().all(|b| (0x21..=0x7e).contains(&b)) {
        return false;
    }
    let authority = if let Some(rest) = origin.strip_prefix("https://") {
        rest
    } else if let Some(rest) = origin.strip_prefix("http://") {
        rest
    } else {
        return false;
    };
    if authority.is_empty()
        || authority
            .bytes()
            .any(|b| matches!(b, b'/' | b'?' | b'#' | b'@' | b'\\'))
    {
        return false;
    }
    let (host, port_opt) = if let Some(rest) = authority.strip_prefix('[') {
        let Some((ipv6, tail)) = rest.split_once(']') else {
            return false;
        };
        if ipv6.is_empty()
            || !ipv6
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.')
        {
            return false;
        }
        if tail.is_empty() {
            (ipv6, None)
        } else if let Some(p) = tail.strip_prefix(':') {
            (ipv6, Some(p))
        } else {
            return false;
        }
    } else if let Some((h, p)) = authority.split_once(':') {
        (h, Some(p))
    } else {
        (authority, None)
    };
    if host.is_empty()
        || (!authority.starts_with('[')
            && !host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-'))
    {
        return false;
    }
    if let Some(port_str) = port_opt {
        if port_str.is_empty()
            || port_str.len() > 5
            || !port_str.bytes().all(|b| b.is_ascii_digit())
            || (port_str.len() > 1 && port_str.starts_with('0'))
        {
            return false;
        }
        let Ok(port) = port_str.parse::<u16>() else {
            return false;
        };
        if port == 0 {
            return false;
        }
    }
    true
}

/// Validates a path segment identically to `fetch_boundary_checked::dispatch::field_bytes(0, ...)`
/// plus rejects `?` and `#` query/fragment delimiters.
pub fn is_valid_path_segment(seg: &str) -> bool {
    let bytes = seg.as_bytes();
    if bytes.is_empty() || bytes == b"." || bytes == b".." {
        return false;
    }
    bytes.iter().all(|&b| {
        b >= 32 && b != 127 && b != b'/' && b != b'\\' && b != b'%' && b != b'?' && b != b'#'
    })
}

/// Validates query/header field value bytes identically to
/// `fetch_boundary_checked::dispatch::field_bytes(1|2, ...)`.
pub fn is_valid_field_bytes(bytes: &[u8]) -> bool {
    bytes.iter().all(|&b| b >= 32 && b != 127)
}

pub fn is_valid_header_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || b"!#$%&'*+-.^_`|~".contains(&b)
        })
}

fn is_forbidden_actor_header(name: &str) -> bool {
    matches!(
        name,
        "host"
            | "cookie"
            | "authorization"
            | "proxy-authorization"
            | "content-length"
            | "transfer-encoding"
            | "origin"
            | "referer"
    )
}
