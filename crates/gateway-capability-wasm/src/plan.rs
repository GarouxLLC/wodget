//! Declarative REST/JSON Gateway operation plan types, strict validation, and
//! closed `FailureCode` mapping.

use crate::json::{JsonValue, parse_json, write_json_str};

pub const PLAN_VERSION: u32 = 1;
pub const PLAN_SCHEMA_VERSION_V1: u32 = 1;
pub const PLAN_SCHEMA_VERSION_V2: u32 = 2;
pub const MAX_OPS: usize = 256;
pub const MAX_SEGMENTS: usize = 64;
pub const MAX_QUERY_PARAMS: usize = 64;
pub const MAX_HEADERS: usize = 32;
pub const MAX_PROJECT_FIELDS: usize = 128;
pub const MAX_ENVELOPE_FIELDS: usize = 64;
pub const MAX_STATUS_VARIANTS: usize = 64;
pub const DEFAULT_MAX_BODY_BYTES: usize = 65_536;
pub const DEFAULT_MAX_RESPONSE_BYTES: usize = 262_144;
pub const MAX_PAYLOAD_BYTES: usize = 1024 * 1024;
pub const MAX_COMPLETE_PAYLOAD_BYTES: usize = 32 * 1024 * 1024;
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EnvelopePairSource {
    Literal(String),
    ArgField {
        arg_field: String,
        required: bool,
        max_bytes: usize,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnvelopePairRule {
    pub name: String,
    pub source: EnvelopePairSource,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InnerBodyMode {
    None,
    Null,
    Arg,
    Field { field: String, required: bool },
    JsonStringOfArg,
    JsonStringOfField { field: String, required: bool },
}

#[derive(Clone, Debug, PartialEq)]
pub enum EnvelopeFieldSpec {
    Literal(JsonValue),
    InnerMethod(HttpMethod),
    InnerPath {
        segments: Vec<PathSegment>,
        max_param_bytes: usize,
    },
    QueryPairs(Vec<EnvelopePairRule>),
    HeaderPairs(Vec<EnvelopePairRule>),
    InnerBody(InnerBodyMode),
    ArgField {
        arg_field: String,
        required: bool,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct RequestEnvelopePlan {
    pub fields: Vec<(String, EnvelopeFieldSpec)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResponseEnvelopePlan {
    pub kind_field: Option<Vec<String>>,
    pub expected_kind: Option<String>,
    pub payload_path: Option<Vec<String>>,
    pub status_path: Option<Vec<String>>,
    pub status_header: Option<String>,
    pub body_path: Option<Vec<String>>,
    pub body_is_json_string: bool,
    pub allow_empty_body: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusVariantRule {
    pub status: u16,
    pub variant: String,
    pub unwrap_path: Option<Vec<String>>,
    pub project_fields: Option<Vec<String>>,
    pub unit: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OpPlan {
    pub op_id: u32,
    pub schema_version: u32,
    pub complete_profile: bool,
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
    pub request_envelope: Option<RequestEnvelopePlan>,
    pub response_envelope: Option<ResponseEnvelopePlan>,
    pub status_variants: Vec<StatusVariantRule>,
    pub default_variant: Option<String>,
    pub local_mode: LocalMode,
    pub local_result: JsonValue,
}

impl OpPlan {
    pub fn is_unbounded_response(&self) -> bool {
        self.max_response_bytes == 0
            && (self.schema_version >= PLAN_SCHEMA_VERSION_V2 || self.complete_profile)
    }

    pub fn is_unbounded_body(&self) -> bool {
        self.max_body_bytes == 0
            && (self.schema_version >= PLAN_SCHEMA_VERSION_V2 || self.complete_profile)
    }

    pub fn uses_typed_variants(&self) -> bool {
        !self.status_variants.is_empty() || self.default_variant.is_some()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct GatewayPlan {
    pub schema_version: u32,
    pub ops: Vec<OpPlan>,
}

impl GatewayPlan {
    pub fn find_op(&self, op_id: u32) -> Option<&OpPlan> {
        self.ops.iter().find(|op| op.op_id == op_id)
    }

    pub fn has_complete_unbounded_op(&self) -> bool {
        self.ops.iter().any(|op| {
            op.complete_profile
                || op.is_unbounded_response()
                || op.is_unbounded_body()
                || op.max_response_bytes > MAX_PAYLOAD_BYTES
                || op.max_body_bytes > MAX_PAYLOAD_BYTES
        })
    }

    pub fn parse_json_bytes(bytes: &[u8]) -> Result<Self, PlanError> {
        let text = std::str::from_utf8(bytes).map_err(|_| PlanError::Utf8)?;
        let root = parse_json(text).map_err(|_| PlanError::Invalid)?;
        let version_opt = match root.get("version") {
            None | Some(JsonValue::Null) => None,
            Some(v) => {
                let ver = v.as_u32().ok_or(PlanError::Invalid)?;
                if ver != PLAN_VERSION {
                    return Err(PlanError::Invalid);
                }
                Some(ver)
            }
        };
        let schema_version_opt = match root.get("schema_version") {
            None | Some(JsonValue::Null) => None,
            Some(v) => {
                let sv = v.as_u32().ok_or(PlanError::Invalid)?;
                if sv != PLAN_SCHEMA_VERSION_V1 && sv != PLAN_SCHEMA_VERSION_V2 {
                    return Err(PlanError::Invalid);
                }
                Some(sv)
            }
        };
        if version_opt.is_none() && schema_version_opt.is_none() {
            return Err(PlanError::Invalid);
        }
        let schema_version = schema_version_opt.unwrap_or(PLAN_SCHEMA_VERSION_V1);

        let Some(ops_arr) = root.get("ops").and_then(JsonValue::as_array) else {
            return Err(PlanError::Invalid);
        };
        if ops_arr.len() > MAX_OPS {
            return Err(PlanError::Limit);
        }
        let mut ops = Vec::with_capacity(ops_arr.len());
        for (idx, item) in ops_arr.iter().enumerate() {
            let op = parse_op_plan(item, idx as u32, schema_version)?;
            if ops
                .iter()
                .any(|existing: &OpPlan| existing.op_id == op.op_id)
            {
                return Err(PlanError::Invalid);
            }
            ops.push(op);
        }
        Ok(Self {
            schema_version,
            ops,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlanError {
    Utf8,
    Invalid,
    Limit,
}

fn parse_op_plan(
    val: &JsonValue,
    default_id: u32,
    root_schema_version: u32,
) -> Result<OpPlan, PlanError> {
    if val.as_object().is_none() {
        return Err(PlanError::Invalid);
    }
    let op_id = match val.get("op_id") {
        None | Some(JsonValue::Null) => default_id,
        Some(v) => v.as_u32().ok_or(PlanError::Invalid)?,
    };
    let schema_version = match val.get("schema_version") {
        None | Some(JsonValue::Null) => root_schema_version,
        Some(v) => {
            let sv = v.as_u32().ok_or(PlanError::Invalid)?;
            if sv != PLAN_SCHEMA_VERSION_V1 && sv != PLAN_SCHEMA_VERSION_V2 {
                return Err(PlanError::Invalid);
            }
            sv
        }
    };
    let complete_profile = match val.get("complete_profile") {
        None | Some(JsonValue::Null) => false,
        Some(v) => v.as_bool().ok_or(PlanError::Invalid)?,
    };
    let allow_unbounded = schema_version >= PLAN_SCHEMA_VERSION_V2 || complete_profile;
    let payload_ceiling = if allow_unbounded {
        MAX_COMPLETE_PAYLOAD_BYTES
    } else {
        MAX_PAYLOAD_BYTES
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
            if n > payload_ceiling {
                return Err(PlanError::Limit);
            }
            n
        }
    };
    let max_response_bytes = match val.get("max_response_bytes") {
        None | Some(JsonValue::Null) => DEFAULT_MAX_RESPONSE_BYTES,
        Some(v) => {
            let n = v.as_usize().ok_or(PlanError::Invalid)?;
            if (n == 0 && !allow_unbounded) || n > payload_ceiling {
                return Err(PlanError::Limit);
            }
            n
        }
    };

    let response_unwrap = match val.get("response_unwrap") {
        None | Some(JsonValue::Null) => None,
        Some(v) => Some(parse_json_field_path(v)?),
    };

    let response_project = match val.get("response_project") {
        None | Some(JsonValue::Null) => None,
        Some(v) => Some(parse_project_fields(v)?),
    };

    let request_envelope = match val.get("request_envelope") {
        None | Some(JsonValue::Null) => None,
        Some(v) => {
            if kind == OpKind::Local || method == HttpMethod::Get {
                return Err(PlanError::Invalid);
            }
            Some(parse_request_envelope(v)?)
        }
    };

    let response_envelope = match val.get("response_envelope") {
        None | Some(JsonValue::Null) => None,
        Some(v) => {
            if kind == OpKind::Local {
                return Err(PlanError::Invalid);
            }
            Some(parse_response_envelope(v)?)
        }
    };

    let status_variants = match val.get("status_variants") {
        None | Some(JsonValue::Null) => Vec::new(),
        Some(v) => parse_status_variants(v)?,
    };

    let default_variant = match val.get("default_variant") {
        None | Some(JsonValue::Null) => None,
        Some(v) => {
            let s = v.as_str().ok_or(PlanError::Invalid)?;
            if !is_valid_variant_name(s) {
                return Err(PlanError::Invalid);
            }
            Some(s.to_owned())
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
        schema_version,
        complete_profile,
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
        request_envelope,
        response_envelope,
        status_variants,
        default_variant,
        local_mode,
        local_result,
    })
}

fn parse_json_field_path(val: &JsonValue) -> Result<Vec<String>, PlanError> {
    if let Some(path) = val.as_str() {
        if path.is_empty() {
            return Err(PlanError::Invalid);
        }
        let parts: Vec<String> = path.split('.').map(str::to_owned).collect();
        if parts.iter().any(String::is_empty) || parts.len() > 16 {
            return Err(PlanError::Invalid);
        }
        return Ok(parts);
    }
    if let Some(arr) = val.as_array() {
        if arr.is_empty() || arr.len() > 16 {
            return Err(PlanError::Invalid);
        }
        let mut parts = Vec::with_capacity(arr.len());
        for item in arr {
            let seg = item.as_str().ok_or(PlanError::Invalid)?;
            if seg.is_empty() {
                return Err(PlanError::Invalid);
            }
            parts.push(seg.to_owned());
        }
        return Ok(parts);
    }
    Err(PlanError::Invalid)
}

fn parse_project_fields(val: &JsonValue) -> Result<Vec<String>, PlanError> {
    let arr = val.as_array().ok_or(PlanError::Invalid)?;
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
    Ok(fields)
}

fn parse_request_envelope(val: &JsonValue) -> Result<RequestEnvelopePlan, PlanError> {
    if val.as_object().is_none() {
        return Err(PlanError::Invalid);
    }
    let Some(fields_val) = val.get("fields") else {
        return Err(PlanError::Invalid);
    };
    let mut fields: Vec<(String, EnvelopeFieldSpec)> = Vec::new();
    if let Some(arr) = fields_val.as_array() {
        if arr.is_empty() {
            return Err(PlanError::Invalid);
        }
        if arr.len() > MAX_ENVELOPE_FIELDS {
            return Err(PlanError::Limit);
        }
        for item in arr {
            let name = item
                .get("name")
                .and_then(JsonValue::as_str)
                .ok_or(PlanError::Invalid)?;
            if name.is_empty() || fields.iter().any(|(existing, _)| existing == name) {
                return Err(PlanError::Invalid);
            }
            let spec = parse_envelope_field_spec(item)?;
            fields.push((name.to_owned(), spec));
        }
    } else if let Some(obj) = fields_val.as_object() {
        if obj.is_empty() {
            return Err(PlanError::Invalid);
        }
        if obj.len() > MAX_ENVELOPE_FIELDS {
            return Err(PlanError::Limit);
        }
        for (name, spec_val) in obj {
            if name.is_empty() || fields.iter().any(|(existing, _)| existing == name) {
                return Err(PlanError::Invalid);
            }
            let spec = parse_envelope_field_spec(spec_val)?;
            fields.push((name.clone(), spec));
        }
    } else {
        return Err(PlanError::Invalid);
    }
    Ok(RequestEnvelopePlan { fields })
}

fn parse_envelope_field_spec(val: &JsonValue) -> Result<EnvelopeFieldSpec, PlanError> {
    if val.as_object().is_none() {
        return Err(PlanError::Invalid);
    }
    if let Some(kind_val) = val.get("kind") {
        let kind = kind_val.as_str().ok_or(PlanError::Invalid)?;
        return match kind {
            "literal" => {
                let lit = val.get("value").cloned().ok_or(PlanError::Invalid)?;
                Ok(EnvelopeFieldSpec::Literal(lit))
            }
            "inner_method" => {
                let m_val = val
                    .get("method")
                    .or_else(|| val.get("value"))
                    .ok_or(PlanError::Invalid)?;
                let method = HttpMethod::parse(m_val).ok_or(PlanError::Invalid)?;
                Ok(EnvelopeFieldSpec::InnerMethod(method))
            }
            "inner_path" | "inner_path_template" => {
                let tmpl = val
                    .get("template")
                    .or_else(|| val.get("path_template"))
                    .or_else(|| val.get("value"))
                    .and_then(JsonValue::as_str)
                    .ok_or(PlanError::Invalid)?;
                let segments = parse_inner_path_template(tmpl)?;
                let max_param_bytes = parse_optional_max_bytes(
                    val.get("max_param_bytes").or_else(|| val.get("max_bytes")),
                )?;
                Ok(EnvelopeFieldSpec::InnerPath {
                    segments,
                    max_param_bytes,
                })
            }
            "query_pairs" => {
                let pairs_val = val.get("pairs").ok_or(PlanError::Invalid)?;
                let pairs = parse_envelope_pairs(pairs_val, false)?;
                Ok(EnvelopeFieldSpec::QueryPairs(pairs))
            }
            "header_pairs" => {
                let pairs_val = val.get("pairs").ok_or(PlanError::Invalid)?;
                let pairs = parse_envelope_pairs(pairs_val, true)?;
                Ok(EnvelopeFieldSpec::HeaderPairs(pairs))
            }
            "inner_body" => {
                let mode = parse_inner_body_spec(val)?;
                Ok(EnvelopeFieldSpec::InnerBody(mode))
            }
            "arg_field" => {
                let arg_field = val
                    .get("arg_field")
                    .or_else(|| val.get("field"))
                    .and_then(JsonValue::as_str)
                    .ok_or(PlanError::Invalid)?;
                if arg_field.is_empty() {
                    return Err(PlanError::Invalid);
                }
                let required = match val.get("required") {
                    None | Some(JsonValue::Null) => true,
                    Some(v) => v.as_bool().ok_or(PlanError::Invalid)?,
                };
                Ok(EnvelopeFieldSpec::ArgField {
                    arg_field: arg_field.to_owned(),
                    required,
                })
            }
            _ => Err(PlanError::Invalid),
        };
    }

    // Concise shorthand forms (exactly one shorthand key).
    if let Some(lit) = val.get("literal") {
        return Ok(EnvelopeFieldSpec::Literal(lit.clone()));
    }
    if let Some(m_val) = val.get("inner_method") {
        let method = HttpMethod::parse(m_val).ok_or(PlanError::Invalid)?;
        return Ok(EnvelopeFieldSpec::InnerMethod(method));
    }
    if let Some(p_val) = val
        .get("inner_path")
        .or_else(|| val.get("inner_path_template"))
    {
        let tmpl = p_val.as_str().ok_or(PlanError::Invalid)?;
        let segments = parse_inner_path_template(tmpl)?;
        let max_param_bytes =
            parse_optional_max_bytes(val.get("max_param_bytes").or_else(|| val.get("max_bytes")))?;
        return Ok(EnvelopeFieldSpec::InnerPath {
            segments,
            max_param_bytes,
        });
    }
    if let Some(q_val) = val.get("query_pairs") {
        let pairs = parse_envelope_pairs(q_val, false)?;
        return Ok(EnvelopeFieldSpec::QueryPairs(pairs));
    }
    if let Some(h_val) = val.get("header_pairs") {
        let pairs = parse_envelope_pairs(h_val, true)?;
        return Ok(EnvelopeFieldSpec::HeaderPairs(pairs));
    }
    if let Some(b_val) = val.get("inner_body") {
        let mode = parse_inner_body_value(b_val)?;
        return Ok(EnvelopeFieldSpec::InnerBody(mode));
    }
    if let Some(af_val) = val.get("arg_field") {
        let arg_field = af_val.as_str().ok_or(PlanError::Invalid)?;
        if arg_field.is_empty() {
            return Err(PlanError::Invalid);
        }
        let required = match val.get("required") {
            None | Some(JsonValue::Null) => true,
            Some(v) => v.as_bool().ok_or(PlanError::Invalid)?,
        };
        return Ok(EnvelopeFieldSpec::ArgField {
            arg_field: arg_field.to_owned(),
            required,
        });
    }

    Err(PlanError::Invalid)
}

fn parse_optional_max_bytes(val: Option<&JsonValue>) -> Result<usize, PlanError> {
    match val {
        None | Some(JsonValue::Null) => Ok(DEFAULT_MAX_FIELD_BYTES),
        Some(v) => {
            let n = v.as_usize().ok_or(PlanError::Invalid)?;
            Ok(n.min(MAX_PAYLOAD_BYTES))
        }
    }
}

fn parse_envelope_pairs(
    val: &JsonValue,
    is_header: bool,
) -> Result<Vec<EnvelopePairRule>, PlanError> {
    let arr = val.as_array().ok_or(PlanError::Invalid)?;
    let max_items = if is_header {
        MAX_HEADERS
    } else {
        MAX_QUERY_PARAMS
    };
    if arr.len() > max_items {
        return Err(PlanError::Limit);
    }
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        if let Some(pair) = item.as_array() {
            let [k_val, v_val] = pair else {
                return Err(PlanError::Invalid);
            };
            let name = k_val.as_str().ok_or(PlanError::Invalid)?;
            let value = v_val.as_str().ok_or(PlanError::Invalid)?;
            validate_envelope_pair_name(name, is_header)?;
            if !is_valid_field_bytes(value.as_bytes()) {
                return Err(PlanError::Invalid);
            }
            out.push(EnvelopePairRule {
                name: name.to_owned(),
                source: EnvelopePairSource::Literal(value.to_owned()),
            });
            continue;
        }
        if item.as_object().is_none() {
            return Err(PlanError::Invalid);
        }
        let name = item
            .get("name")
            .and_then(JsonValue::as_str)
            .ok_or(PlanError::Invalid)?;
        validate_envelope_pair_name(name, is_header)?;
        if let Some(lit_val) = item.get("literal") {
            if item.get("arg_field").is_some() {
                return Err(PlanError::Invalid);
            }
            let lit = lit_val.to_param_string().ok_or(PlanError::Invalid)?;
            if !is_valid_field_bytes(lit.as_bytes()) {
                return Err(PlanError::Invalid);
            }
            out.push(EnvelopePairRule {
                name: name.to_owned(),
                source: EnvelopePairSource::Literal(lit),
            });
        } else {
            let arg_field = match item.get("arg_field") {
                None | Some(JsonValue::Null) => name,
                Some(v) => v.as_str().ok_or(PlanError::Invalid)?,
            };
            if arg_field.is_empty() {
                return Err(PlanError::Invalid);
            }
            let required = match item.get("required") {
                None | Some(JsonValue::Null) => true,
                Some(v) => v.as_bool().ok_or(PlanError::Invalid)?,
            };
            let max_bytes = parse_optional_max_bytes(item.get("max_bytes"))?;
            out.push(EnvelopePairRule {
                name: name.to_owned(),
                source: EnvelopePairSource::ArgField {
                    arg_field: arg_field.to_owned(),
                    required,
                    max_bytes,
                },
            });
        }
    }
    Ok(out)
}

fn validate_envelope_pair_name(name: &str, is_header: bool) -> Result<(), PlanError> {
    if is_header {
        if !is_valid_header_name(name) || is_forbidden_actor_header(name) {
            return Err(PlanError::Invalid);
        }
    } else if name.is_empty() || !is_valid_field_bytes(name.as_bytes()) {
        return Err(PlanError::Invalid);
    }
    Ok(())
}

fn parse_inner_body_spec(val: &JsonValue) -> Result<InnerBodyMode, PlanError> {
    if let Some(mode_val) = val.get("mode") {
        if let Some(mode_str) = mode_val.as_str() {
            return match mode_str {
                "none" => Ok(InnerBodyMode::None),
                "null" => Ok(InnerBodyMode::Null),
                "arg" => Ok(InnerBodyMode::Arg),
                "json_string_of_arg" => Ok(InnerBodyMode::JsonStringOfArg),
                "field" => parse_inner_body_field(val, false),
                "json_string_of_field" => parse_inner_body_field(val, true),
                _ => Err(PlanError::Invalid),
            };
        }
        return parse_inner_body_value(mode_val);
    }
    parse_inner_body_value(val)
}

fn parse_inner_body_value(val: &JsonValue) -> Result<InnerBodyMode, PlanError> {
    if let Some(s) = val.as_str() {
        return match s {
            "none" => Ok(InnerBodyMode::None),
            "null" => Ok(InnerBodyMode::Null),
            "arg" => Ok(InnerBodyMode::Arg),
            "json_string_of_arg" => Ok(InnerBodyMode::JsonStringOfArg),
            _ => Err(PlanError::Invalid),
        };
    }
    if val.as_object().is_none() {
        return Err(PlanError::Invalid);
    }
    if let Some(flag) = val.get("json_string_of_arg") {
        return match flag.as_bool() {
            Some(true) => Ok(InnerBodyMode::JsonStringOfArg),
            _ => Err(PlanError::Invalid),
        };
    }
    if let Some(f_val) = val.get("json_string_of_field") {
        let field = f_val.as_str().ok_or(PlanError::Invalid)?;
        if field.is_empty() {
            return Err(PlanError::Invalid);
        }
        let required = match val.get("required") {
            None | Some(JsonValue::Null) => true,
            Some(v) => v.as_bool().ok_or(PlanError::Invalid)?,
        };
        return Ok(InnerBodyMode::JsonStringOfField {
            field: field.to_owned(),
            required,
        });
    }
    if val.get("field").is_some() {
        return parse_inner_body_field(val, false);
    }
    Err(PlanError::Invalid)
}

fn parse_inner_body_field(
    val: &JsonValue,
    as_json_string: bool,
) -> Result<InnerBodyMode, PlanError> {
    let field = val
        .get("field")
        .and_then(JsonValue::as_str)
        .ok_or(PlanError::Invalid)?;
    if field.is_empty() {
        return Err(PlanError::Invalid);
    }
    let required = match val.get("required") {
        None | Some(JsonValue::Null) => true,
        Some(v) => v.as_bool().ok_or(PlanError::Invalid)?,
    };
    if as_json_string {
        Ok(InnerBodyMode::JsonStringOfField {
            field: field.to_owned(),
            required,
        })
    } else {
        Ok(InnerBodyMode::Field {
            field: field.to_owned(),
            required,
        })
    }
}

fn parse_response_envelope(val: &JsonValue) -> Result<ResponseEnvelopePlan, PlanError> {
    if val.as_object().is_none() {
        return Err(PlanError::Invalid);
    }
    let kind_field = match val.get("kind_field") {
        None | Some(JsonValue::Null) => None,
        Some(v) => Some(parse_json_field_path(v)?),
    };
    let expected_kind = match val.get("expected_kind") {
        None | Some(JsonValue::Null) => None,
        Some(v) => {
            let s = v.as_str().ok_or(PlanError::Invalid)?;
            if s.is_empty() {
                return Err(PlanError::Invalid);
            }
            Some(s.to_owned())
        }
    };
    if kind_field.is_some() != expected_kind.is_some() {
        return Err(PlanError::Invalid);
    }
    let payload_path = match val.get("payload_path") {
        None | Some(JsonValue::Null) => None,
        Some(v) => Some(parse_json_field_path(v)?),
    };
    let status_path = match val.get("status_path") {
        None | Some(JsonValue::Null) => None,
        Some(v) => Some(parse_json_field_path(v)?),
    };
    let status_header = match val.get("status_header") {
        None | Some(JsonValue::Null) => None,
        Some(v) => {
            let s = v.as_str().ok_or(PlanError::Invalid)?;
            if !is_valid_response_header_name(s) {
                return Err(PlanError::Invalid);
            }
            Some(s.to_ascii_lowercase())
        }
    };
    if status_path.is_some() && status_header.is_some() {
        return Err(PlanError::Invalid);
    }
    let body_path = match val.get("body_path") {
        None | Some(JsonValue::Null) => None,
        Some(v) => Some(parse_json_field_path(v)?),
    };
    let body_is_json_string = match val.get("body_is_json_string") {
        None | Some(JsonValue::Null) => false,
        Some(v) => v.as_bool().ok_or(PlanError::Invalid)?,
    };
    let allow_empty_body = match val.get("allow_empty_body") {
        None | Some(JsonValue::Null) => true,
        Some(v) => v.as_bool().ok_or(PlanError::Invalid)?,
    };
    Ok(ResponseEnvelopePlan {
        kind_field,
        expected_kind,
        payload_path,
        status_path,
        status_header,
        body_path,
        body_is_json_string,
        allow_empty_body,
    })
}

fn parse_status_variants(val: &JsonValue) -> Result<Vec<StatusVariantRule>, PlanError> {
    let arr = val.as_array().ok_or(PlanError::Invalid)?;
    if arr.len() > MAX_STATUS_VARIANTS {
        return Err(PlanError::Limit);
    }
    let mut rules: Vec<StatusVariantRule> = Vec::with_capacity(arr.len());
    for item in arr {
        if item.as_object().is_none() {
            return Err(PlanError::Invalid);
        }
        let status_u64 = item
            .get("status")
            .and_then(JsonValue::as_u64)
            .ok_or(PlanError::Invalid)?;
        if !(100..=599).contains(&status_u64) {
            return Err(PlanError::Invalid);
        }
        let status = status_u64 as u16;
        if rules.iter().any(|existing| existing.status == status) {
            return Err(PlanError::Invalid);
        }
        let variant = item
            .get("variant")
            .and_then(JsonValue::as_str)
            .ok_or(PlanError::Invalid)?;
        if !is_valid_variant_name(variant) {
            return Err(PlanError::Invalid);
        }
        let unwrap_path = match item.get("unwrap_path") {
            None | Some(JsonValue::Null) => None,
            Some(v) => Some(parse_json_field_path(v)?),
        };
        let project_fields = match item.get("project_fields") {
            None | Some(JsonValue::Null) => None,
            Some(v) => Some(parse_project_fields(v)?),
        };
        let unit = match item.get("unit") {
            None | Some(JsonValue::Null) => false,
            Some(v) => v.as_bool().ok_or(PlanError::Invalid)?,
        };
        rules.push(StatusVariantRule {
            status,
            variant: variant.to_owned(),
            unwrap_path,
            project_fields,
            unit,
        });
    }
    Ok(rules)
}

fn parse_inner_path_template(tmpl: &str) -> Result<Vec<PathSegment>, PlanError> {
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
        if let Some(param) = raw
            .strip_prefix('{')
            .and_then(|s| s.strip_suffix('}'))
            .or_else(|| raw.strip_prefix(':'))
        {
            if param.is_empty()
                || !param
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            {
                return Err(PlanError::Invalid);
            }
            segments.push(PathSegment::Param(param.to_owned()));
        } else {
            if raw.contains('{') || raw.contains('}') || !is_valid_path_segment(raw) {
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

pub fn is_valid_variant_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    let Some((&first, rest)) = bytes.split_first() else {
        return false;
    };
    if bytes.len() > 128 || !(first.is_ascii_alphabetic() || first == b'_') {
        return false;
    }
    rest.iter().all(|&b| b.is_ascii_alphanumeric() || b == b'_')
}

pub fn is_valid_response_header_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name.bytes().all(|b| {
            b.is_ascii_alphabetic() || b.is_ascii_digit() || b"!#$%&'*+-.^_`|~".contains(&b)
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
