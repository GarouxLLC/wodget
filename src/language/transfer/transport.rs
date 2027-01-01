//! Pure T1.2 review of upload and portable control protocols. No descriptor or request
//! value is part of a plan. Only a successful predecessor advances a step.
use crate::{Diagnostic, backends::web::host_adapters::is_valid_csp_origin, check::err};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

const CONTROL_BYTES: u32 = 32 * 1024;
const FILE_BYTES: u32 = 10 * 1024 * 1024;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Protocol {
    schema_version: u32,
    profile: Profile,
    fetch: FetchPolicy,
    on_error: String,
    steps: Vec<Step>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Profile {
    Control,
    Direct,
    Delegated,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FetchPolicy {
    mode: String,
    redirect: String,
    referrer_policy: String,
    cache: String,
    keepalive: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Step {
    id: String,
    after: String,
    origin: String,
    path_kind: String,
    path: String,
    route_fields: Vec<String>,
    method: String,
    credentials: String,
    headers: Vec<Header>,
    body: String,
    discloses: Vec<String>,
    success_statuses: Vec<u16>,
    result: String,
    max_requests: u32,
    max_request_bytes: u32,
    max_response_bytes: u32,
    timeout_seconds: u32,
}

// A list, so duplicate names cannot disappear during map deserialization.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Header {
    ContentType(String),
    IfNoneMatch(String),
}

// Each role fixes both the source of the body and the consumer of the reply.
// The only additional inputs are the portable route arguments and, when
// authorized, the sanitized display name on the first application request.
struct Role {
    id: &'static str,
    after: &'static str,
    method: &'static str,
    body: &'static str,
    result: &'static str,
    disclosures: &'static [&'static str],
}

const CONTROL: Role = Role {
    id: "control",
    after: "commit",
    method: "POST",
    body: "metadata",
    result: "portable_result",
    disclosures: &[],
};
const DIRECT: Role = Role {
    id: "direct",
    after: "commit",
    method: "POST",
    body: "file",
    result: "portable_result",
    disclosures: &["file_content", "size", "media_type"],
};
const PREPARE: Role = Role {
    id: "prepare",
    after: "commit",
    method: "POST",
    body: "metadata",
    result: "private_descriptor",
    disclosures: &["request_id", "purpose", "size", "media_type"],
};
const PUT: Role = Role {
    id: "put",
    after: "prepare",
    method: "PUT",
    body: "file",
    result: "private_storage_status",
    disclosures: &["file_content", "size", "media_type"],
};
const CONFIRM: Role = Role {
    id: "confirm",
    after: "put",
    method: "POST",
    body: "metadata",
    result: "portable_result",
    disclosures: &["request_id", "upload_id"],
};

fn invalid(reason: &str) -> Diagnostic {
    err("TRANSFER_PROTOCOL", reason)
}

/// Route facts retained after independent review. Method, body, headers
/// and result are fixed by the corresponding broker step kind.
pub struct ReviewedRoute {
    pub origin: String,
    pub path: String,
    pub fields: Vec<String>,
    pub same_origin: bool,
    pub send_name: bool,
}

impl Protocol {
    pub(super) fn routes(&self) -> Vec<ReviewedRoute> {
        self.steps
            .iter()
            .map(|step| ReviewedRoute {
                origin: step.origin.clone(),
                path: step.path.clone(),
                fields: step.route_fields.clone(),
                same_origin: step.credentials == "same_origin",
                send_name: step.discloses.iter().any(|v| v == "name"),
            })
            .collect()
    }

    pub(super) fn decisions(&self, query: bool) -> Result<Vec<transfer_core::Step>, Diagnostic> {
        use sha2::{Digest, Sha256};
        use transfer_core::Kind;
        self.steps
            .iter()
            .map(|s| {
                let kind = match s.id.as_str() {
                    "direct" => Kind::Direct,
                    "prepare" => Kind::Prepare,
                    "put" => Kind::Put,
                    "confirm" => Kind::Confirm,
                    "control" if query => Kind::Query,
                    "control" => Kind::Mutation,
                    _ => return Err(invalid("unmodeled transfer decision")),
                };
                let encoded =
                    serde_json::to_vec(s).map_err(|_| invalid("cannot normalize step"))?;
                Ok(transfer_core::Step {
                    kind,
                    fingerprint: Sha256::digest(encoded).into(),
                    request_bytes: s.max_request_bytes,
                    response_bytes: s.max_response_bytes,
                    timeout: s.timeout_seconds,
                    statuses: s.success_statuses.clone(),
                })
            })
            .collect()
    }

    pub fn is_control(&self) -> bool {
        self.profile == Profile::Control
    }

    pub fn max_upload_bytes(&self) -> Option<u64> {
        self.steps
            .iter()
            .find(|step| step.body == "file")
            .map(|step| u64::from(step.max_request_bytes))
    }

    pub fn validate(&self, fields: &BTreeSet<String>, send_name: bool) -> Result<(), Diagnostic> {
        if self.schema_version != 1
            || self.fetch.mode != "cors"
            || self.fetch.redirect != "error"
            || self.fetch.referrer_policy != "no-referrer"
            || self.fetch.cache != "no-store"
            || self.fetch.keepalive
            || self.on_error != "stop"
        {
            return Err(invalid(
                "expected transfer protocol v1 with bounded, non-redirecting fetch and terminal errors",
            ));
        }
        // Do not conflate author fields with registry facts or broker IDs.
        if !self.is_control()
            && fields.iter().any(|field| {
                matches!(
                    field.as_str(),
                    "file_content"
                        | "name"
                        | "size"
                        | "media_type"
                        | "request_id"
                        | "purpose"
                        | "upload_id"
                )
            })
        {
            return Err(invalid(
                "portable route argument shadows a transfer disclosure",
            ));
        }
        let roles: &[Role] = match (self.profile, self.steps.as_slice()) {
            (Profile::Control, [_]) if !send_name => &[CONTROL],
            (Profile::Direct, [_]) => &[DIRECT],
            (Profile::Delegated, [prepare, put, confirm]) => {
                if put.origin == prepare.origin || put.origin == confirm.origin {
                    return Err(invalid("delegated storage must have a separate origin"));
                }
                &[PREPARE, PUT, CONFIRM]
            }
            _ => {
                return Err(invalid(
                    "expected one control without file metadata, one direct step or prepare, put and confirm",
                ));
            }
        };
        for (step, role) in self.steps.iter().zip(roles) {
            step.validate(role, fields, send_name)?;
        }
        Ok(())
    }

    pub fn origins(&self) -> BTreeSet<String> {
        self.steps.iter().map(|step| step.origin.clone()).collect()
    }

    pub fn disclosures(&self) -> Vec<(String, Vec<String>)> {
        self.steps
            .iter()
            .map(|step| (step.id.clone(), step.discloses.clone()))
            .collect()
    }
}

impl Step {
    fn validate(
        &self,
        role: &Role,
        fields: &BTreeSet<String>,
        send_name: bool,
    ) -> Result<(), Diagnostic> {
        let reject = |reason: &str| invalid(&format!("{} step {reason}", role.id));
        if self.id != role.id
            || self.after != role.after
            || self.method != role.method
            || self.body != role.body
            || self.result != role.result
        {
            return Err(reject(
                "has an invalid transition, method, body or reply projection",
            ));
        }
        let storage = role.id == PUT.id;
        let file = role.body == "file";
        if !self.valid_route(storage) {
            return Err(reject(
                "requires a canonical HTTPS origin and a fixed, segment-bounded route",
            ));
        }
        let headers_ok = match self.headers.as_slice() {
            [Header::ContentType(value), Header::IfNoneMatch(condition)] if storage => {
                value == "file_media_type" && condition == "*"
            }
            [Header::ContentType(value)] if !storage => {
                value
                    == if file {
                        "file_media_type"
                    } else {
                        "application/json"
                    }
            }
            _ => false,
        };
        if !headers_ok
            || !(self.credentials == "omit" || !storage && self.credentials == "same_origin")
        {
            return Err(reject("has unsupported headers or credentials"));
        }
        let mut expected: BTreeSet<&str> = role.disclosures.iter().copied().collect();
        if role.id == CONTROL.id {
            if !self.route_fields.is_empty() {
                return Err(reject("expects all portable fields in its JSON body"));
            }
            expected.extend(fields.iter().map(String::as_str));
        } else if role.after == "commit" {
            if !self.route_fields.iter().eq(fields) {
                return Err(reject("requires the exact sorted portable route arguments"));
            }
            expected.extend(fields.iter().map(String::as_str));
            if send_name {
                expected.insert("name");
            }
        } else if !self.route_fields.is_empty() {
            return Err(reject("cannot take portable route arguments"));
        }
        if !self.discloses.iter().map(String::as_str).eq(expected) {
            return Err(reject("requires the exact sorted disclosures"));
        }
        if self.success_statuses.is_empty()
            || self
                .success_statuses
                .windows(2)
                .any(|pair| pair[0] >= pair[1])
            || !self
                .success_statuses
                .iter()
                .all(|status| matches!(status, 200 | 201) || storage && *status == 204)
        {
            return Err(reject(
                "requires a sorted set of supported success statuses",
            ));
        }
        let (max_bytes, max_seconds) = if file {
            (FILE_BYTES, 120)
        } else {
            (CONTROL_BYTES, 30)
        };
        if self.max_requests != 1
            || !(1..=max_bytes).contains(&self.max_request_bytes)
            || !(1..=CONTROL_BYTES).contains(&self.max_response_bytes)
            || !(1..=max_seconds).contains(&self.timeout_seconds)
        {
            return Err(reject(
                "requires one request and positive bounded byte limits and timeout",
            ));
        }
        Ok(())
    }

    fn valid_route(&self, storage: bool) -> bool {
        let Some(authority) = self.origin.strip_prefix("https://") else {
            return false;
        };
        let host = authority.split(':').next().unwrap_or_default();
        if !is_valid_csp_origin(&self.origin)
            || host.len() > 253
            || host.split('.').any(|label| label.starts_with("xn--"))
            || self.origin.len().saturating_add(self.path.len()) >= 8192
        {
            return false;
        }
        let path = match (storage, self.path_kind.as_str()) {
            (false, "exact") => Some(self.path.as_str()),
            (true, "staging_prefix") => self.path.strip_suffix('/'),
            _ => None,
        };
        let Some(path) = path.and_then(|p| p.strip_prefix('/')) else {
            return false;
        };
        let mut segments = path.split('/');
        segments.clone().count() <= crate::limits::provider_path_segments()
            && segments.all(|segment| {
                !segment.is_empty()
                    && segment.len() <= crate::limits::provider_token_bytes()
                    && segment
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    const ONE: &str = include_str!("../../../docs/t1-direct.steps.json");
    const THREE: &str = include_str!("../../../docs/t1-delegated.steps.json");

    fn fields() -> BTreeSet<String> {
        BTreeSet::from(["document_id".into()])
    }

    fn denied(raw: &str, path: &str, value: Value) {
        let mut plan: Value = serde_json::from_str(raw).unwrap();
        *plan.pointer_mut(path).unwrap() = value;
        let protocol: Protocol = serde_json::from_value(plan).unwrap();
        let error = protocol.validate(&fields(), false).expect_err(path);
        assert_eq!(error.code, "TRANSFER_PROTOCOL");
        assert!(!error.message.contains("SENTINEL"));
    }

    #[test]
    fn reports_match_each_authorized_request() {
        for (raw, ids, origins) in [
            (ONE, &["direct"][..], 1),
            (THREE, &["prepare", "put", "confirm"][..], 2),
        ] {
            let mut plan: Protocol = serde_json::from_str(raw).unwrap();
            plan.validate(&fields(), false).unwrap();
            assert_eq!(plan.origins().len(), origins);
            assert_eq!(plan.max_upload_bytes(), Some(u64::from(FILE_BYTES)));
            let report = plan.disclosures();
            assert!(
                report
                    .iter()
                    .map(|(id, _)| id.as_str())
                    .eq(ids.iter().copied())
            );
            assert_eq!(
                report
                    .iter()
                    .filter(|(_, names)| names.iter().any(|n| n == "file_content"))
                    .count(),
                1
            );
            assert!(plan.validate(&BTreeSet::new(), false).is_err());
            assert!(plan.validate(&fields(), true).is_err());
            plan.steps[0].discloses.push("name".into());
            plan.steps[0].discloses.sort();
            plan.validate(&fields(), true).unwrap();
            assert!(plan.validate(&fields(), false).is_err());
        }
    }

    #[test]
    fn independent_control_is_portable_only() {
        let mut plan: Protocol = serde_json::from_str(THREE).unwrap();
        plan.profile = Profile::Control;
        plan.steps.truncate(1);
        let step = &mut plan.steps[0];
        step.id = "control".into();
        step.path = "/documents/status".into();
        step.route_fields.clear();
        step.result = "portable_result".into();
        step.discloses = vec!["request_id".into()];
        let args = BTreeSet::from(["request_id".into()]);
        assert!(plan.is_control());
        assert_eq!(plan.max_upload_bytes(), None);
        plan.validate(&args, false).unwrap();
        assert!(plan.validate(&args, true).is_err());
        assert!(plan.validate(&fields(), false).is_err());
        plan.steps[0].body = "file".into();
        assert!(plan.validate(&args, false).is_err());
    }

    #[test]
    fn exact_shape_and_order_are_required() {
        for raw in [
            THREE.replace(
                "\"schema_version\": 1",
                "\"schema_version\": 1, \"schema_version\": 1",
            ),
            THREE.replace("\"id\": \"put\"", "\"id\": \"put\", \"url\": \"SENTINEL\""),
            THREE.replace("if-none-match", "authorization"),
            THREE.replace("content-type", "Content-Type"),
            THREE.replace("\"max_requests\": 1,", ""),
        ] {
            assert!(serde_json::from_str::<Protocol>(&raw).is_err());
        }
        let mut plan: Protocol = serde_json::from_str(THREE).unwrap();
        plan.steps.swap(0, 1);
        assert!(plan.validate(&fields(), false).is_err());
        plan.steps.swap(0, 1);
        plan.steps.push(plan.steps[1].clone());
        assert!(plan.validate(&fields(), false).is_err());
        plan.steps.truncate(2);
        assert!(plan.validate(&fields(), false).is_err());
    }

    #[test]
    fn no_ambiguous_or_unbounded_routes() {
        for origin in [
            "http://objects.example.invalid",
            "https://objects.example.invalid:443",
            "https://SENTINEL@objects.example.invalid",
            "https://objects.example.invalid/",
            "https://app.example.invalid",
            "https://*.example.invalid",
            "https://127.1",
            "https://xn--.invalid",
            "https://objects.example.invalid?SENTINEL",
        ] {
            denied(THREE, "/steps/1/origin", json!(origin));
        }
        for path in [
            "/",
            "//",
            "/stage",
            "/stage//",
            "/stage/../",
            "/stage/%2f/",
            "/stage/\\/",
            "/stage/?SENTINEL/",
            "/stage/#SENTINEL/",
            "/stage/{file}/",
        ] {
            denied(THREE, "/steps/1/path", json!(path));
        }
        denied(ONE, "/steps/0/path", json!("/upload?SENTINEL"));
        denied(ONE, "/steps/0/path_kind", json!("staging_prefix"));
    }

    #[test]
    fn every_step_is_bounded_and_discloses_only_its_approved_inputs() {
        for (path, value) in [
            ("/schema_version", json!(2)),
            ("/fetch/redirect", json!("follow")),
            ("/fetch/cache", json!("default")),
            ("/fetch/keepalive", json!(true)),
            ("/fetch/mode", json!("no-cors")),
            ("/fetch/referrer_policy", json!("unsafe-url")),
            ("/on_error", json!("retry")),
            ("/steps/0/max_request_bytes", json!(CONTROL_BYTES + 1)),
            ("/steps/0/timeout_seconds", json!(31)),
            ("/steps/0/result", json!("portable_result")),
            ("/steps/0/route_fields", json!([])),
            ("/steps/1/max_request_bytes", json!(FILE_BYTES + 1)),
            ("/steps/1/timeout_seconds", json!(121)),
            ("/steps/1/after", json!("commit")),
            ("/steps/1/method", json!("POST")),
            ("/steps/1/credentials", json!("same_origin")),
            (
                "/steps/1/headers",
                json!([{"content-type":"file_media_type"}]),
            ),
            ("/steps/1/headers/0", json!({"content-type":"SENTINEL"})),
            (
                "/steps/1/headers/1",
                json!({"content-type":"file_media_type"}),
            ),
            ("/steps/1/route_fields", json!(["document_id"])),
            (
                "/steps/1/discloses",
                json!(["document_id", "file_content", "media_type", "size"]),
            ),
            (
                "/steps/1/discloses",
                json!(["file_content", "media_type", "name", "size"]),
            ),
            ("/steps/1/success_statuses", json!([200, 412])),
            ("/steps/2/body", json!("file")),
            ("/steps/2/discloses", json!(["request_id"])),
            ("/steps/2/success_statuses", json!([204])),
        ] {
            denied(THREE, path, value);
        }
        for index in 0..3 {
            for (key, value) in [
                ("max_requests", json!(2)),
                ("max_request_bytes", json!(0)),
                ("max_response_bytes", json!(0)),
                ("max_response_bytes", json!(CONTROL_BYTES + 1)),
                ("timeout_seconds", json!(0)),
                ("success_statuses", json!([])),
                ("success_statuses", json!([200, 200])),
            ] {
                denied(THREE, &format!("/steps/{index}/{key}"), value);
            }
        }
    }
}
