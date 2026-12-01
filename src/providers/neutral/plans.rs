//! Pure, independently approved host-facet plans. A plan contains no credentials,
//! callbacks or transport observations. Its digest is matched to checked ports.
use super::{Error, Result, contract::Limits};
use crate::boundary::model::FailureCode;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_PLAN_BYTES: usize = crate::limits::DEFAULT.provider_plan_bytes;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Family {
    Invocation,
    Session,
    Clock,
    Transport,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub schema_version: u32,
    pub family: Family,
    pub audience: String,
    pub destination: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transport: Option<Transport>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Method {
    GET,
    POST,
    PUT,
    PATCH,
    DELETE,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Credentials {
    Omit,
    SameOrigin,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Segment {
    Literal { value: String },
    Parameter { name: String },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Header {
    Fixed { value: String },
    Text { max_bytes: usize },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Transport {
    /// Canonical HTTPS origin, or HTTP loopback for local synthetic providers.
    pub origin: String,
    pub path: Vec<Segment>,
    /// Exact admitted query keys and per-value UTF-8 bounds. All are required;
    /// operations needing a different shape use a separately approved export.
    pub query: BTreeMap<String, usize>,
    pub method: Method,
    pub headers: BTreeMap<String, Header>,
    /// Host-supplied secret values are separate from the descriptor/artifacts.
    pub credential_headers: BTreeMap<String, usize>,
    pub credentials: Credentials,
    pub request_bytes: usize,
    pub response_bytes: usize,
    pub deadline_ms: u32,
    /// Explicit pn_stream1 negotiation; omitted plans retain buffered `pn_value1` bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream: Option<StreamPlan>,
    /// The implementation is a closed pure table, not arbitrary host callbacks.
    pub evaluator: Evaluator,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StreamPlan {
    pub abi: String,
    pub chunk_bytes: usize,
    pub chunks: usize,
    pub staging_bytes: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Applied,
    NotApplied,
    Indeterminate,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "tag", rename_all = "snake_case", deny_unknown_fields)]
pub enum Constraint {
    Ok { variant: Option<String> },
    End {},
    Failed { code: FailureCode },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub status: u16,
    pub body_sha256: Option<String>,
    pub headers: BTreeMap<String, String>,
    pub verdict: Verdict,
    pub completion: Constraint,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Evaluator {
    pub schema_version: u32,
    pub rules: Vec<Rule>,
}

#[derive(Clone, Debug)]
pub struct CheckedPlan {
    plan: Plan,
    canonical: Vec<u8>,
    digest: String,
}
impl CheckedPlan {
    pub fn plan(&self) -> &Plan {
        &self.plan
    }
    pub fn canonical_bytes(&self) -> &[u8] {
        &self.canonical
    }
    pub fn digest(&self) -> &str {
        &self.digest
    }
}

pub fn parse(raw: &str) -> Result<CheckedPlan> {
    if raw.len() > crate::limits::provider_plan_bytes() {
        return Err(Error::Budget);
    }
    let value = super::parse_tree(
        raw,
        crate::limits::provider_plan_nodes(),
        crate::limits::provider_plan_items(),
    )?;
    validate(serde_json::from_value(value).map_err(|_| Error::Schema)?)
}

pub fn validate(plan: Plan) -> Result<CheckedPlan> {
    if !matches!(plan.schema_version, 1 | 2) {
        return Err(Error::Version);
    }
    if plan.audience.is_empty()
        || plan.audience.len() > crate::limits::provider_plan_identity_bytes()
        || plan.destination.len() > crate::limits::provider_plan_identity_bytes()
    {
        return Err(Error::Schema);
    }
    match (&plan.family, &plan.transport) {
        (Family::Transport, Some(t)) => {
            validate_transport(t, plan.schema_version)?;
            // The destination is the exact origin, never a claimed unrelated
            // audience. Path/header authority remains pinned by the plan digest.
            if plan.destination != t.origin {
                return Err(Error::Identity);
            }
        }
        (Family::Transport, None) | (_, Some(_)) => return Err(Error::Schema),
        (family, None) => {
            let name = match family {
                Family::Invocation => "invocation",
                Family::Session => "session",
                Family::Clock => "clock",
                Family::Transport => unreachable!(),
            };
            if plan.audience != "current_invocation" || plan.destination != format!("host:{name}") {
                return Err(Error::Identity);
            }
        }
    }
    let canonical = super::canonical(&plan)?;
    if canonical.len() > crate::limits::provider_plan_bytes() {
        return Err(Error::Budget);
    }
    Ok(CheckedPlan {
        digest: crate::artifacts::digest(&canonical),
        plan,
        canonical,
    })
}

fn bounded(n: usize) -> bool {
    (1..=crate::limits::provider_header_bytes()).contains(&n)
}
fn key(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= crate::limits::provider_token_bytes()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}
fn header_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= crate::limits::provider_token_bytes()
        && s.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || b"!#$%&'*+-.^_`|~".contains(&b)
        })
}
fn header_value(s: &str) -> bool {
    s.len() <= crate::limits::provider_header_bytes() && s.bytes().all(|b| (32..=126).contains(&b))
}
fn forbidden_header(s: &str) -> bool {
    s.starts_with("sec-")
        || s.starts_with("proxy-")
        || [
            "accept-charset",
            "accept-encoding",
            "access-control-request-headers",
            "access-control-request-method",
            "connection",
            "content-length",
            "cookie",
            "cookie2",
            "date",
            "dnt",
            "expect",
            "host",
            "keep-alive",
            "origin",
            "permissions-policy",
            "referer",
            "set-cookie",
            "te",
            "trailer",
            "transfer-encoding",
            "upgrade",
            "via",
        ]
        .contains(&s)
}
fn origin(s: &str) -> bool {
    let (https, authority) = if let Some(a) = s.strip_prefix("https://") {
        (true, a)
    } else if let Some(a) = s.strip_prefix("http://") {
        (false, a)
    } else {
        return false;
    };
    if authority.is_empty() || authority.len() > crate::limits::provider_origin_bytes() {
        return false;
    }
    let (host, port) = match authority.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    if !https && !["localhost", "127.0.0.1"].contains(&host) {
        return false;
    }
    // Intentionally ASCII DNS/IPv4 only in v1; no URL normalization is implicit.
    if host.ends_with('.')
        || host.split('.').any(|p| {
            p.is_empty()
                || p.len() > 63
                || p.starts_with('-')
                || p.ends_with('-')
                || !p
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
    {
        return false;
    }
    let last = host.rsplit('.').next().unwrap_or("");
    if (last.bytes().all(|b| b.is_ascii_digit())
        || last
            .strip_prefix("0x")
            .is_some_and(|s| s.bytes().all(|b| b.is_ascii_hexdigit())))
        && !host
            .parse::<std::net::Ipv4Addr>()
            .is_ok_and(|ip| ip.to_string() == host)
    {
        return false;
    }
    if let Some(p) = port {
        let Ok(n) = p.parse::<u16>() else {
            return false;
        };
        if n == 0 || n.to_string() != p || n == if https { 443 } else { 80 } {
            return false;
        }
    }
    true
}

fn validate_transport(t: &Transport, revision: u32) -> Result<()> {
    if !origin(&t.origin)
        || t.path.is_empty()
        || t.path.len() > crate::limits::provider_path_segments()
        || t.query.len() > crate::limits::provider_headers()
        || t.headers.len() > crate::limits::provider_headers()
        || t.credential_headers.len() > crate::limits::provider_headers()
    {
        return Err(Error::Schema);
    }
    let complete = revision == 2 && t.stream.is_none();
    let valid_bytes = |n: usize| {
        if complete {
            // Compare as u64 so the JavaScript safe-integer bound also builds
            // where usize is 32 bits (wasm32); 64-bit behavior is unchanged.
            u64::try_from(n).is_ok_and(|n| n <= 9_007_199_254_740_991)
        } else {
            n > 0 && n <= Limits::default().bytes
        }
    };
    if !valid_bytes(t.request_bytes)
        || !valid_bytes(t.response_bytes)
        || t.deadline_ms == 0
        || t.deadline_ms as usize > crate::limits::provider_deadline_ms()
    {
        return Err(Error::Budget);
    }
    if let Some(stream) = &t.stream {
        if stream.abi != "pn_stream1" {
            return Err(Error::Version);
        }
        if stream.chunk_bytes == 0
            || stream.chunk_bytes > t.response_bytes
            || stream.chunks == 0
            || stream.chunks > crate::limits::provider_stream_chunks()
            || stream.staging_bytes < stream.chunk_bytes
            || stream.staging_bytes > t.response_bytes
        {
            return Err(Error::Budget);
        }
    }
    let mut names = BTreeSet::new();
    for segment in &t.path {
        match segment {
            Segment::Literal { value }
                if !value.is_empty()
                    && value.len() <= crate::limits::provider_plan_identity_bytes()
                    && value != "."
                    && value != ".."
                    && value
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b)) => {}
            Segment::Parameter { name } if key(name) && names.insert(name) => (),
            _ => return Err(Error::Schema),
        }
    }
    if t.query.iter().any(|(k, v)| !key(k) || !bounded(*v)) {
        return Err(Error::Schema);
    }
    for (name, rule) in &t.headers {
        if !header_name(name)
            || forbidden_header(name)
            || name == "authorization"
            || t.credential_headers.contains_key(name)
        {
            return Err(Error::Schema);
        }
        match rule {
            Header::Fixed { value } if header_value(value) => (),
            Header::Text { max_bytes } if bounded(*max_bytes) => (),
            _ => return Err(Error::Schema),
        }
    }
    if t.credential_headers
        .iter()
        .any(|(k, v)| !header_name(k) || forbidden_header(k) || !bounded(*v))
    {
        return Err(Error::Schema);
    }
    let e = &t.evaluator;
    if e.schema_version != 1 {
        return Err(Error::Version);
    }
    if e.rules.is_empty() || e.rules.len() > crate::limits::provider_evaluator_rules() {
        return Err(Error::Budget);
    }
    for rule in &e.rules {
        if !(200..=599).contains(&rule.status)
            || (300..=399).contains(&rule.status)
            || rule.headers.len() > crate::limits::provider_headers()
            || rule
                .headers
                .iter()
                .any(|(k, v)| !header_name(k) || !header_value(v) || k == "set-cookie")
            || rule
                .body_sha256
                .as_deref()
                .is_some_and(|d| !crate::boundary::admission::digest(d))
        {
            return Err(Error::Schema);
        }
        if let Constraint::Ok { variant: Some(v) } = &rule.completion
            && !super::contract::identifier(v)
        {
            return Err(Error::Schema);
        }
        if rule.verdict == Verdict::NotApplied
            && (rule.body_sha256.is_none()
                || matches!(
                    rule.completion,
                    Constraint::Ok { variant: None } | Constraint::End {}
                ))
        {
            return Err(Error::Schema);
        }
    }
    Ok(())
}

/// Receipts and typed completions are supplied by the host. Matching no rule or
/// more than one rule is a protocol error, never safe refusal. The approved
/// server/decoder interpretation remains a semantic trust premise.
pub fn evaluate(
    plan: &CheckedPlan,
    offer: &super::abi::TransportOffer,
    completion: &super::abi::Completion,
) -> Result<Verdict> {
    let transport = plan.plan.transport.as_ref().ok_or(Error::Schema)?;
    let e = &transport.evaluator;
    offer.validate_effective(
        if plan.plan.schema_version == 2 && transport.response_bytes == 0 {
            usize::MAX
        } else {
            transport.response_bytes
        },
    )?;
    let body_hash = crate::artifacts::digest(&offer.body);
    let mut matched = None;
    for r in &e.rules {
        if r.status != offer.status
            || r.body_sha256.as_ref().is_some_and(|h| h != &body_hash)
            || !r
                .headers
                .iter()
                .all(|(k, v)| offer.headers.get(k) == Some(v))
        {
            continue;
        }
        let consistent = match (&r.completion, completion) {
            (Constraint::End {}, super::abi::Completion::End) => true,
            (Constraint::Failed { code: a }, super::abi::Completion::Failed(b)) => a == b,
            (Constraint::Ok { variant: None }, super::abi::Completion::Ok(_)) => true,
            (
                Constraint::Ok { variant: Some(a) },
                super::abi::Completion::Ok(crate::ast::Value::Object(v)),
            ) => matches!(v.get("tag"), Some(crate::ast::Value::Text(b)) if a==b),
            _ => false,
        };
        if !consistent || matched.is_some() {
            return Err(Error::Value);
        }
        matched = Some(r.verdict);
    }
    matched.ok_or(Error::Value)
}
