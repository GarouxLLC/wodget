//! Provider-neutral SSR capability execution primitives:
//!
//! - Neutral HTTP response evaluation (`evaluate_neutral_response`), header/body
//!   byte budgets (`measure_response_headers`, `check_request_byte_budget`), and
//!   strict capability failure decoding (`decode_strict_cap_failure`) with exact
//!   parity against `src/backends/wasm/dom_shell/caps.rs`.
//! - Canonical broker-ready request builders (`build_canonical_cap_request`,
//!   `build_canonical_fetch_request`) enforcing path-segment safety, query/header
//!   binding, approved origin verification, and `local_only` refusal.
//! - Trusted host SSR capability trait (`SsrTrustedCapability`) with broker-mediated
//!   fetching (`SsrMediatedFetcher`, `SsrTrustedContext`).
//! - Confined WASM capability ABI v1 traits (`WasmCapabilityInstance`,
//!   `WasmCapabilityFactory`), authoritative manifest pin validation
//!   (`validate_wasm_cap_pins`), in-process `gateway-capability-wasm` backend
//!   (`InProcessGatewayCapability`), and `SsrCapabilityRegistry`.

#![forbid(unsafe_code)]

use crate::{
    host::{
        SsrCredentialModeKind, SsrHostContext, is_valid_http_header_name,
        is_valid_http_header_value,
    },
    stream::is_valid_csp_origin,
    transport::{SsrHttpResponse, SsrQueryOutcome, SsrQueryRequest, http_refusal_code},
};
use actor_broker_checked::{
    credentials::is_hex64_lower,
    neutral_response::{
        CompletionSpec as VerifiedCompletionSpec, CompletionTag as VerifiedCompletionTag,
        EvalResult as VerifiedEvalResult, HeaderMatch as VerifiedHeaderMatch,
        NeutralRule as VerifiedNeutralRule, ObservedCompletion as VerifiedObservedCompletion,
        ObservedResponse as VerifiedObservedResponse, Verdict as VerifiedVerdict,
        deduct_header_budget as verified_deduct_header_budget,
        evaluate_response as verified_evaluate_response,
        matches_completion as verified_matches_completion,
    },
    ssr_mediation::{
        admit_capability_pin as verified_admit_capability_pin,
        admit_forward_header as verified_admit_forward_header,
    },
};
use fetch_boundary_checked::dispatch::{Field, Request as BrokerRequest};
use fetch_broker_wasm::wire::{
    CHANNEL_PATH, METHOD_DELETE, METHOD_GET, METHOD_PATCH, METHOD_POST, METHOD_PUT, ORIGIN_NONE,
    ORIGIN_SAME, push_header_fields, push_optional_query_fields, push_query_fields,
};
use gateway_capability_wasm::{
    engine::{CAP_ABI_VERSION, GatewayEngine},
    plan::GatewayPlan,
};
use serde_json::Value as JsonValue;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    ops::{Deref, DerefMut},
    sync::{
        Arc, RwLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};
use wodget::wasm::{CapabilityBindingEntry, NeutralResponseRule, RouteRule};

/// Product-neutral alias for declarative HTTP capability plan definitions.
pub type HttpCapabilityPlan = GatewayPlan;

/// Product-neutral alias for [`InProcessGatewayCapability`].
pub type DeclarativeHttpCapability = InProcessGatewayCapability;

/// Product-neutral trait alias for [`WasmCapabilityFactory`].
pub use WasmCapabilityFactory as ProviderCapabilityFactory;

/// Default maximum response header count matching `dom_shell/caps.rs::DEFAULT_MAX_RESPONSE_HEADERS`.
pub const DEFAULT_MAX_RESPONSE_HEADERS: usize = 1024;

/// Maximum URL byte length for `Transport::Neutral` requests matching
/// `dom_shell/caps.rs::NEUTRAL_MAX_TRANSPORT_URL_BYTES`.
pub const NEUTRAL_MAX_TRANSPORT_URL_BYTES: usize = 65_536;

/// Maximum relative URL byte length for `Transport::Wire` requests matching
/// `dom_shell/caps.rs::WIRE_MAX_ROUTE_URL_BYTES`.
pub const WIRE_MAX_ROUTE_URL_BYTES: usize = 8192;

/// Default WASI import allowlist matching `dom_shell/caps.rs::DEFAULT_WASM_CAP_IMPORTS`.
pub const DEFAULT_WASM_CAP_IMPORTS: &[&str] = &[
    "wasi_snapshot_preview1.environ_get",
    "wasi_snapshot_preview1.environ_sizes_get",
    "wasi_snapshot_preview1.fd_write",
    "wasi_snapshot_preview1.proc_exit",
    "wasi_snapshot_preview1.fd_close",
    "wasi_snapshot_preview1.fd_seek",
];

/// Computes the lowercase hex SHA-256 digest of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for &b in &digest {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

/// Returns `true` when `route` is a Complete-profile buffered neutral route
/// whose `response_bytes == 0` encodes an unbounded response body budget
/// (matching `dom_shell/caps.rs::hasCompleteNeutralResponse`).
pub fn has_complete_neutral_response(route: &RouteRule) -> bool {
    route.transport.as_deref() == Some("neutral")
        && !route.local_only
        && route.stream_limits.is_none()
        && route.response_bytes == 0
}

/// Returns `true` when `route` has an active provider-neutral response
/// evaluator (matching `dom_shell/caps.rs::hasNeutralEvaluator`).
pub fn has_neutral_evaluator(route: &RouteRule) -> bool {
    route.transport.as_deref() == Some("neutral") && !route.neutral_responses.is_empty()
}

/// Returns the effective response byte limit for `route`, or `None` for
/// Complete-profile buffered neutral routes (`response_bytes == 0`).
///
/// Matches `dom_shell/caps.rs::getRouteResponseLimit` and
/// `stream.rs::route_response_limit`.
pub fn get_route_response_limit(route: &RouteRule) -> Option<usize> {
    if has_complete_neutral_response(route) {
        return None;
    }
    let wire_limit = route
        .wire_plan
        .as_ref()
        .map(|w| w.response_bytes)
        .filter(|&n| n > 0);
    if route.response_bytes > 0 {
        return Some(match wire_limit {
            Some(w) => route.response_bytes.min(w),
            None => route.response_bytes,
        });
    }
    if let Some(w) = wire_limit {
        return Some(w);
    }
    Some(route.response_bytes)
}

/// Trims outer HTTP whitespace (`' '` / `'\t'`) per WHATWG Fetch header
/// value normalization.
#[inline]
fn trim_http_whitespace(value: &str) -> &str {
    value.trim_matches(|c| c == ' ' || c == '\t')
}

/// Measures response header count and header byte usage against `route`'s
/// `max_response_headers` (defaulting to [`DEFAULT_MAX_RESPONSE_HEADERS`]) and
/// `max_response_bytes`, returning the remaining body byte budget.
///
/// Exact parity with `dom_shell/caps.rs::measureResponseHeaders` and WHATWG
/// Fetch `Headers` normalization:
/// - `Transport::Wire` routes skip header accounting and return `Ok(max_response_bytes)`.
/// - `set-cookie` headers (case-insensitive) are excluded from count and byte accounting.
/// - Duplicate header names are coalesced case-insensitively with outer HTTP
///   whitespace (`' '` / `'\t'`) trimmed per value and values joined with `", "`,
///   matching browser Fetch `Headers.entries()`.
/// - Returns `Err("RESPONSE_BUDGET_EXCEEDED: ...")` when normalized header
///   count or normalized header byte total exceeds the configured ceiling.
pub fn measure_response_headers(
    headers: &[(String, String)],
    route: &RouteRule,
    max_response_bytes: Option<usize>,
) -> Result<Option<usize>, String> {
    if route.transport.as_deref() == Some("wire") {
        return Ok(max_response_bytes);
    }
    let max_headers = route
        .max_response_headers
        .unwrap_or(DEFAULT_MAX_RESPONSE_HEADERS);
    let mut seen = BTreeSet::new();
    let mut header_count: usize = 0;
    let mut header_bytes: usize = 0;

    for (raw_k, raw_v) in headers {
        let lower_k = raw_k.to_ascii_lowercase();
        if lower_k == "set-cookie" {
            continue;
        }
        let trimmed_v = trim_http_whitespace(raw_v);
        if seen.insert(lower_k.clone()) {
            header_count = header_count.saturating_add(1);
            if header_count > max_headers {
                return Err(format!(
                    "RESPONSE_BUDGET_EXCEEDED: response header count {header_count} exceeded {max_headers}"
                ));
            }
            header_bytes = header_bytes
                .saturating_add(lower_k.len())
                .saturating_add(trimmed_v.len());
        } else {
            // Coalescing a duplicate Fetch header appends `", "` + trimmed value
            // to the existing normalized entry without adding a new header key.
            header_bytes = header_bytes
                .saturating_add(2)
                .saturating_add(trimmed_v.len());
        }
        if let Some(limit) = max_response_bytes
            && verified_deduct_header_budget(limit, header_bytes).is_none()
        {
            return Err(format!(
                "RESPONSE_BUDGET_EXCEEDED: response headers ({header_bytes} bytes) exceeded {limit} bytes"
            ));
        }
    }

    match max_response_bytes {
        Some(limit) => match verified_deduct_header_budget(limit, header_bytes) {
            Some(rem) => Ok(Some(rem)),
            None => Err(format!(
                "RESPONSE_BUDGET_EXCEEDED: response headers ({header_bytes} bytes) exceeded {limit} bytes"
            )),
        },
        None => Ok(None),
    }
}

/// Looks up a header value from raw response headers with WHATWG Fetch
/// `Headers.get(name)` semantics: ASCII case-insensitive name match, outer HTTP
/// whitespace (`' '` / `'\t'`) trimmed per value, duplicate headers joined
/// with `", "`, and `set-cookie` strictly excluded (`None`).
pub fn get_response_header(headers: &[(String, String)], name: &str) -> Option<String> {
    if name.eq_ignore_ascii_case("set-cookie") {
        return None;
    }
    let mut combined: Option<String> = None;
    for (k, v) in headers {
        if k.eq_ignore_ascii_case("set-cookie") {
            continue;
        }
        if k.eq_ignore_ascii_case(name) {
            let trimmed = trim_http_whitespace(v);
            match &mut combined {
                None => combined = Some(trimmed.to_owned()),
                Some(existing) => {
                    existing.push_str(", ");
                    existing.push_str(trimmed);
                }
            }
        }
    }
    combined
}

/// Returns `true` when every required `(name, value)` header in `rule_headers`
/// exactly equals the corresponding Fetch-normalized value in `resp_headers`.
///
/// Exact parity with `dom_shell/caps.rs::neutralHeadersMatch`.
pub fn neutral_headers_match(
    rule_headers: &BTreeMap<String, String>,
    resp_headers: &[(String, String)],
) -> bool {
    for (hk, hv) in rule_headers {
        match get_response_header(resp_headers, hk) {
            Some(actual) if actual == *hv => {}
            _ => return false,
        }
    }
    true
}

fn normalize_observed_headers(resp_headers: &[(String, String)]) -> Vec<VerifiedHeaderMatch> {
    let mut coalesced: BTreeMap<String, String> = BTreeMap::new();
    for (k, v) in resp_headers {
        if k.eq_ignore_ascii_case("set-cookie") {
            continue;
        }
        let lower = k.to_ascii_lowercase();
        let trimmed = trim_http_whitespace(v);
        match coalesced.get_mut(&lower) {
            Some(existing) => {
                existing.push_str(", ");
                existing.push_str(trimmed);
            }
            None => {
                coalesced.insert(lower, trimmed.to_owned());
            }
        }
    }
    coalesced
        .into_iter()
        .map(|(name, value)| VerifiedHeaderMatch {
            name: name.into_bytes(),
            value: value.into_bytes(),
        })
        .collect()
}

fn extract_json_ok_variant(payload: Option<&str>) -> Option<Vec<u8>> {
    let raw = payload?;
    let parsed = serde_json::from_str::<JsonValue>(raw).ok()?;
    parsed
        .as_object()
        .and_then(|o| o.get("tag"))
        .and_then(JsonValue::as_str)
        .map(|s| s.as_bytes().to_vec())
}

fn parse_verified_verdict(verdict: &str) -> Option<VerifiedVerdict> {
    match verdict {
        "applied" => Some(VerifiedVerdict::Applied),
        "not_applied" => Some(VerifiedVerdict::NotApplied),
        "indeterminate" => Some(VerifiedVerdict::Indeterminate),
        _ => None,
    }
}

fn build_verified_completion_spec(rule: &NeutralResponseRule) -> Option<VerifiedCompletionSpec> {
    let c = &rule.completion;
    let tag = match c.tag.as_str() {
        "ok" => VerifiedCompletionTag::Ok,
        "failed" => VerifiedCompletionTag::Failed,
        "end" => VerifiedCompletionTag::End,
        _ => return None,
    };
    let variant = c
        .variant
        .as_deref()
        .filter(|v| !v.is_empty())
        .map(|v| v.as_bytes().to_vec())
        .unwrap_or_default();
    let has_variant = !variant.is_empty();
    let code = c
        .code
        .as_deref()
        .map(|s| s.as_bytes().to_vec())
        .unwrap_or_default();
    Some(VerifiedCompletionSpec {
        tag,
        has_variant,
        variant,
        code,
    })
}

fn build_verified_observed_completion(
    completion_kind: Option<&str>,
    completion_payload: Option<&str>,
) -> Option<VerifiedObservedCompletion> {
    match completion_kind {
        None => Some(VerifiedObservedCompletion {
            present: false,
            tag: VerifiedCompletionTag::End,
            variant_or_code: Vec::new(),
        }),
        Some("end") => Some(VerifiedObservedCompletion {
            present: true,
            tag: VerifiedCompletionTag::End,
            variant_or_code: Vec::new(),
        }),
        Some("failed") => Some(VerifiedObservedCompletion {
            present: true,
            tag: VerifiedCompletionTag::Failed,
            variant_or_code: completion_payload
                .map(|s| s.as_bytes().to_vec())
                .unwrap_or_default(),
        }),
        Some("ok") => Some(VerifiedObservedCompletion {
            present: true,
            tag: VerifiedCompletionTag::Ok,
            variant_or_code: extract_json_ok_variant(completion_payload).unwrap_or_default(),
        }),
        Some(_) => None,
    }
}

/// Checks whether a capability completion `(kind, payload_or_code)` satisfies
/// `rule.completion` via the verified `actor_broker_checked::neutral_response::matches_completion`
/// kernel with exact parity against `dom_shell/caps.rs::matchesNeutralCompletion`.
///
/// - `kind == "end"` matches `completion.tag == "end"`.
/// - `kind == "failed"` matches `completion.tag == "failed"` and exact non-empty `completion.code`.
/// - `kind == "ok"` matches `completion.tag == "ok"`, and when `completion.variant`
///   is present and non-empty, requires `payload_or_code` to parse as a JSON object
///   whose `"tag"` string equals `completion.variant`.
pub fn matches_neutral_completion(
    rule: &NeutralResponseRule,
    kind: &str,
    payload_or_code: Option<&str>,
) -> bool {
    let Some(spec) = build_verified_completion_spec(rule) else {
        return false;
    };
    let Some(obs) = build_verified_observed_completion(Some(kind), payload_or_code) else {
        return false;
    };
    verified_matches_completion(&spec, &obs)
}

/// Outcome of evaluating an HTTP response against `route.neutral_responses`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NeutralEvalResult {
    /// Exactly one approved rule matched (and any supplied completion matched)
    /// with a determinate verdict (`"applied"` or `"not_applied"`).
    Matched(NeutralResponseRule),
    /// Exactly one approved rule matched, but its verdict is `"indeterminate"`
    /// (maps to `"unavailable"` on queries or `"unknown_completion"` on mutations).
    Indeterminate {
        rule: NeutralResponseRule,
        reason: String,
    },
    /// Zero rules matched, multiple rules matched ambiguously, or the supplied
    /// completion violated the matched rule's completion constraint (maps to
    /// `"protocol"`).
    ProtocolError {
        matched_count: usize,
        rule: Option<NeutralResponseRule>,
        reason: String,
    },
}

/// Evaluates `resp` (status, optional `body_sha256`, headers) and optional
/// capability completion `(completion_kind, completion_payload)` against
/// `route.neutral_responses` via the verified
/// `actor_broker_checked::neutral_response::evaluate_response` kernel (`FM-06`).
///
/// Exact parity with `dom_shell/caps.rs::evaluateNeutralResponse`:
/// - Requires exact status, lowercase hex SHA-256 of raw `resp.body` when
///   `rule.body_sha256` is present, and WHATWG Fetch-normalized [`neutral_headers_match`].
/// - 0 matches or >1 ambiguous matches -> [`NeutralEvalResult::ProtocolError`].
/// - Rejects `Applied` verdicts paired with `Failed` completions -> [`NeutralEvalResult::ProtocolError`].
/// - If `completion_kind` is `Some(kind)` and [`matches_neutral_completion`]
///   returns `false` -> [`NeutralEvalResult::ProtocolError`].
/// - If `rule.verdict == "indeterminate"` -> [`NeutralEvalResult::Indeterminate`].
/// - Otherwise -> [`NeutralEvalResult::Matched`].
pub fn evaluate_neutral_response(
    route: &RouteRule,
    resp: &SsrHttpResponse,
    completion_kind: Option<&str>,
    completion_payload: Option<&str>,
) -> NeutralEvalResult {
    let rules = &route.neutral_responses;
    let needs_body_hash = rules.iter().any(|r| r.body_sha256.is_some());
    let body_hash = needs_body_hash.then(|| sha256_hex(&resp.body));

    let observed_resp = VerifiedObservedResponse {
        status: resp.status,
        has_body_hash: body_hash.is_some(),
        body_hash: body_hash.map(String::into_bytes).unwrap_or_default(),
        headers: normalize_observed_headers(&resp.headers),
    };

    let mut verified_rules = Vec::with_capacity(rules.len());
    let mut rule_metadata_valid = Vec::with_capacity(rules.len());
    for rule in rules {
        let verdict_opt = parse_verified_verdict(&rule.verdict);
        let completion_opt = build_verified_completion_spec(rule);
        rule_metadata_valid.push(verdict_opt.is_some() && completion_opt.is_some());
        verified_rules.push(VerifiedNeutralRule {
            status: rule.status,
            has_body_hash: rule.body_sha256.is_some(),
            body_hash: rule
                .body_sha256
                .as_deref()
                .map(|h| h.to_ascii_lowercase().into_bytes())
                .unwrap_or_default(),
            headers: rule
                .headers
                .iter()
                .map(|(hk, hv)| VerifiedHeaderMatch {
                    name: hk.to_ascii_lowercase().into_bytes(),
                    value: hv.as_bytes().to_vec(),
                })
                .collect(),
            verdict: verdict_opt.unwrap_or(VerifiedVerdict::NotApplied),
            completion: completion_opt.unwrap_or(VerifiedCompletionSpec {
                tag: VerifiedCompletionTag::End,
                has_variant: false,
                variant: Vec::new(),
                code: Vec::new(),
            }),
        });
    }

    let (observed_completion, completion_kind_valid) =
        match build_verified_observed_completion(completion_kind, completion_payload) {
            Some(obs) => (obs, true),
            None => (
                VerifiedObservedCompletion {
                    present: false,
                    tag: VerifiedCompletionTag::End,
                    variant_or_code: Vec::new(),
                },
                false,
            ),
        };

    match verified_evaluate_response(&verified_rules, &observed_resp, &observed_completion) {
        VerifiedEvalResult::ProtocolError { matched_count } => {
            if matched_count == 0 {
                return NeutralEvalResult::ProtocolError {
                    matched_count: 0,
                    rule: None,
                    reason: format!(
                        "neutral response (HTTP {}) matched 0 approved evaluator rules",
                        resp.status
                    ),
                };
            }
            if matched_count > 1 {
                return NeutralEvalResult::ProtocolError {
                    matched_count,
                    rule: None,
                    reason: format!(
                        "neutral response (HTTP {}) matched {matched_count} ambiguous evaluator rules",
                        resp.status
                    ),
                };
            }
            let no_completion = VerifiedObservedCompletion {
                present: false,
                tag: VerifiedCompletionTag::End,
                variant_or_code: Vec::new(),
            };
            let matched_rule = rules
                .iter()
                .zip(verified_rules.iter())
                .find(|(_, vr)| {
                    !matches!(
                        verified_evaluate_response(
                            &vec![(*vr).clone()],
                            &observed_resp,
                            &no_completion,
                        ),
                        VerifiedEvalResult::ProtocolError { matched_count: 0 }
                    )
                })
                .map(|(r, _)| r.clone());
            let is_applied_failed = matched_rule.as_ref().is_some_and(|r| {
                r.verdict == "applied"
                    && (r.completion.tag == "failed" || completion_kind == Some("failed"))
            });
            let reason = if is_applied_failed {
                "neutral failed completion cannot use applied verdict".to_owned()
            } else if let Some(kind) = completion_kind {
                format!("capability completion ({kind}) violates approved neutral evaluator rule")
            } else {
                "neutral response violates approved neutral evaluator rule".to_owned()
            };
            NeutralEvalResult::ProtocolError {
                matched_count: 1,
                rule: matched_rule,
                reason,
            }
        }
        VerifiedEvalResult::Indeterminate { rule_index } => {
            let rule = rules[rule_index].clone();
            if !completion_kind_valid || !rule_metadata_valid[rule_index] {
                return NeutralEvalResult::ProtocolError {
                    matched_count: 1,
                    rule: Some(rule),
                    reason: match completion_kind {
                        Some(kind) => format!(
                            "capability completion ({kind}) violates approved neutral evaluator rule"
                        ),
                        None => "neutral evaluator rule has invalid verdict or completion tag"
                            .to_owned(),
                    },
                };
            }
            NeutralEvalResult::Indeterminate {
                rule,
                reason: "neutral evaluator verdict indeterminate".to_owned(),
            }
        }
        VerifiedEvalResult::Matched { rule_index, .. } => {
            let rule = rules[rule_index].clone();
            if !completion_kind_valid || !rule_metadata_valid[rule_index] {
                return NeutralEvalResult::ProtocolError {
                    matched_count: 1,
                    rule: Some(rule),
                    reason: match completion_kind {
                        Some(kind) => format!(
                            "capability completion ({kind}) violates approved neutral evaluator rule"
                        ),
                        None => "neutral evaluator rule has invalid verdict or completion tag"
                            .to_owned(),
                    },
                };
            }
            NeutralEvalResult::Matched(rule)
        }
    }
}

/// Evaluates a direct-broker HTTP response for a read-only SSR query against
/// `route.neutral_responses` with exact Web runtime parity (`provider.rs:291-295`):
///
/// - When a unique rule matches with `verdict == "applied"`, `"not_applied"`, or
///   `"indeterminate"` and `completion.tag == "ok"`: requires valid UTF-8, valid
///   JSON, and [`matches_neutral_completion`] (enforcing `variant` when declared),
///   delivering [`SsrQueryOutcome::OkJson`].
/// - When a unique rule matches with `verdict == "not_applied"` or
///   `"indeterminate"` and `completion.tag == "failed"`: delivers
///   [`SsrQueryOutcome::Error`] with `completion.code` (falling back to
///   [`http_refusal_code`]).
/// - Rejects `verdict == "applied"` with `completion.tag == "failed"`, 0 matches,
///   ambiguous multi-matches, or completion mismatches as `code = "protocol"`.
pub fn resolve_neutral_query_response(route: &RouteRule, resp: SsrHttpResponse) -> SsrQueryOutcome {
    let status = resp.status;
    let rule = match evaluate_neutral_response(route, &resp, None, None) {
        NeutralEvalResult::ProtocolError { reason, .. } => {
            return SsrQueryOutcome::Error {
                code: "protocol".to_owned(),
                message: reason,
            };
        }
        NeutralEvalResult::Matched(rule) | NeutralEvalResult::Indeterminate { rule, .. } => rule,
    };

    match rule.completion.tag.as_str() {
        "ok" => {
            let Ok(body_text) = String::from_utf8(resp.body) else {
                return SsrQueryOutcome::Error {
                    code: "protocol".to_owned(),
                    message: "neutral response body is not valid UTF-8".to_owned(),
                };
            };
            if !matches_neutral_completion(&rule, "ok", Some(&body_text))
                || serde_json::from_str::<JsonValue>(&body_text).is_err()
            {
                return SsrQueryOutcome::Error {
                    code: "protocol".to_owned(),
                    message: "neutral response completion violates approved evaluator rule"
                        .to_owned(),
                };
            }
            SsrQueryOutcome::OkJson(body_text)
        }
        "failed" => {
            if rule.verdict == "applied" {
                return SsrQueryOutcome::Error {
                    code: "protocol".to_owned(),
                    message: format!(
                        "neutral failed completion cannot use applied verdict (got {})",
                        rule.verdict
                    ),
                };
            }
            let code = rule
                .completion
                .code
                .unwrap_or_else(|| http_refusal_code(status).to_owned());
            SsrQueryOutcome::Error {
                code,
                message: format!("HTTP {status}"),
            }
        }
        other => SsrQueryOutcome::Error {
            code: "protocol".to_owned(),
            message: format!("unsupported neutral completion tag `{other}` for query"),
        },
    }
}

/// Computes the relative URL byte length (`pathname + search`, without fragment)
/// for Wire URL byte budget checks, matching `new URL(url).pathname + search`
/// in `dom_shell/caps.rs::checkRequestByteBudget`.
fn wire_rel_url_bytes(url: &str) -> Result<usize, String> {
    if url.is_empty() {
        return Ok(0);
    }
    let without_frag = url.split_once('#').map_or(url, |(before, _)| before);
    if without_frag.starts_with('/') {
        return Ok(without_frag.len());
    }
    let after_scheme = if let Some(rest) = without_frag.strip_prefix("https://") {
        rest
    } else if let Some(rest) = without_frag.strip_prefix("http://") {
        rest
    } else {
        return Err("REQUEST_BUDGET_EXCEEDED: malformed wire URL".to_owned());
    };
    if after_scheme.is_empty() {
        return Err("REQUEST_BUDGET_EXCEEDED: malformed wire URL".to_owned());
    }
    match after_scheme.find(['/', '?']) {
        Some(idx) if after_scheme.as_bytes()[idx] == b'/' => Ok(after_scheme[idx..].len()),
        Some(idx) => Ok(1usize.saturating_add(after_scheme[idx..].len())),
        None => Ok(1),
    }
}

/// Enforces `route`'s request byte budget against `url`, `headers`, and `body`
/// with exact parity against `dom_shell/caps.rs::checkRequestByteBudget`:
///
/// - For `Transport::Wire`: enforces [`WIRE_MAX_ROUTE_URL_BYTES`] (8192) on the
///   relative path+query and `rel_url_bytes + body.len() <= route.request_bytes`.
/// - For `Transport::Neutral`: unconditionally enforces
///   [`NEUTRAL_MAX_TRANSPORT_URL_BYTES`] (65536) on `url`, even for Complete-profile
///   routes (`!local_only && stream_limits.is_none() && request_bytes == 0`), which
///   otherwise permit unbounded request headers/body.
/// - For bounded non-wire routes: enforces
///   `url.len() + sum(k.len() + v.len()) + body.len() <= route.request_bytes`.
pub fn check_request_byte_budget(
    url: &str,
    headers: &[(String, String)],
    body: &[u8],
    route: &RouteRule,
) -> Result<(), String> {
    if route.transport.as_deref() == Some("wire") {
        let rel_url_len = wire_rel_url_bytes(url)?;
        if rel_url_len > WIRE_MAX_ROUTE_URL_BYTES {
            return Err(format!(
                "REQUEST_BUDGET_EXCEEDED: wire URL ({rel_url_len} bytes) exceeded {WIRE_MAX_ROUTE_URL_BYTES} bytes"
            ));
        }
        let total = rel_url_len.saturating_add(body.len());
        if total > route.request_bytes {
            return Err(format!(
                "REQUEST_BUDGET_EXCEEDED: wire request ({total} bytes) exceeded {} bytes",
                route.request_bytes
            ));
        }
        return Ok(());
    }

    let url_bytes = url.len();
    if route.transport.as_deref() == Some("neutral") && url_bytes > NEUTRAL_MAX_TRANSPORT_URL_BYTES
    {
        return Err(format!(
            "REQUEST_BUDGET_EXCEEDED: neutral URL ({url_bytes} bytes) exceeded {NEUTRAL_MAX_TRANSPORT_URL_BYTES} bytes"
        ));
    }

    let is_unbounded_neutral = route.transport.as_deref() == Some("neutral")
        && !route.local_only
        && route.stream_limits.is_none()
        && route.request_bytes == 0;
    if is_unbounded_neutral {
        return Ok(());
    }

    let header_bytes = headers.iter().fold(0usize, |acc, (k, v)| {
        acc.saturating_add(k.len()).saturating_add(v.len())
    });
    let total = url_bytes
        .saturating_add(header_bytes)
        .saturating_add(body.len());
    if total > route.request_bytes {
        return Err(format!(
            "REQUEST_BUDGET_EXCEEDED: request ({total} bytes) exceeded {} bytes",
            route.request_bytes
        ));
    }
    Ok(())
}

/// Enforces both [`check_request_byte_budget`] and the broker `wire_req.fields`
/// byte total (`sum(field.value.len()) + body.len() <= route.request_bytes`),
/// matching all checks in `dom_shell/caps.rs::checkRequestByteBudget`.
pub fn check_canonical_request_byte_budget(
    canonical: &CanonicalCapRequest,
    route: &RouteRule,
) -> Result<(), String> {
    let body = canonical.query_req.body.as_deref().unwrap_or(&[]);
    check_request_byte_budget(
        &canonical.query_req.url,
        &canonical.header_pairs,
        body,
        route,
    )?;

    if route.transport.as_deref() == Some("wire") {
        return Ok(());
    }
    let is_unbounded_neutral = route.transport.as_deref() == Some("neutral")
        && !route.local_only
        && route.stream_limits.is_none()
        && route.request_bytes == 0;
    if is_unbounded_neutral {
        return Ok(());
    }

    let field_total = canonical
        .wire_req
        .fields
        .iter()
        .fold(body.len(), |acc, f| acc.saturating_add(f.value.len()));
    if field_total > route.request_bytes {
        return Err(format!(
            "REQUEST_BUDGET_EXCEEDED: broker fields ({field_total} bytes) exceeded {} bytes",
            route.request_bytes
        ));
    }
    Ok(())
}

/// Strictly decodes a WASM capability error payload (`rc == 3`) into
/// `(code, message)` with exact parity against `dom_shell/caps.rs::decodeStrictCapFailure`.
///
/// Requires valid UTF-8 JSON object with a non-empty string `"code"`. An
/// optional non-empty string `"message"` is returned as-is (or `""` if absent,
/// empty, or non-string so callers can apply a fallback such as `"HTTP {status}"`).
pub fn decode_strict_cap_failure(bytes: &[u8]) -> Result<(String, String), String> {
    if bytes.is_empty() {
        return Err("empty capability failure payload".to_owned());
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|_| "capability failure payload is not valid UTF-8".to_owned())?;
    let parsed: JsonValue = serde_json::from_str(text)
        .map_err(|_| "capability failure payload is not valid JSON".to_owned())?;
    let Some(obj) = parsed.as_object() else {
        return Err("capability failure payload must be a JSON object".to_owned());
    };
    let Some(code) = obj
        .get("code")
        .and_then(JsonValue::as_str)
        .filter(|s| !s.is_empty())
    else {
        return Err("capability failure payload missing non-empty string code".to_owned());
    };
    let message = obj
        .get("message")
        .and_then(JsonValue::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("")
        .to_owned();
    Ok((code.to_owned(), message))
}

/// Error returned when canonical request construction fails validation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CanonicalRequestError {
    /// Wodget failure code (`"denied"`, `"protocol"`, or `"budget"`).
    pub code: &'static str,
    /// Human-readable diagnostic message.
    pub message: String,
}

impl CanonicalRequestError {
    pub fn denied(message: impl Into<String>) -> Self {
        Self {
            code: "denied",
            message: message.into(),
        }
    }

    pub fn protocol(message: impl Into<String>) -> Self {
        Self {
            code: "protocol",
            message: message.into(),
        }
    }

    pub fn budget(message: impl Into<String>) -> Self {
        Self {
            code: "budget",
            message: message.into(),
        }
    }
}

impl fmt::Display for CanonicalRequestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for CanonicalRequestError {}

/// Canonical broker-ready request paired with its corresponding
/// [`SsrQueryRequest`] and ordered broker-bound headers.
pub struct CanonicalCapRequest {
    /// Broker `Request` passed directly to `BrokerSession::issue`.
    pub wire_req: BrokerRequest,
    /// Canonical SSR request passed to [`crate::transport::SsrTransport::execute_http`].
    pub query_req: SsrQueryRequest,
    /// Ordered lowercase header pairs `(name, value)` emitted on `CHANNEL_HEADER`
    /// (excluding host-forwarded headers).
    pub header_pairs: Vec<(String, String)>,
}

impl fmt::Debug for CanonicalCapRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CanonicalCapRequest")
            .field("origin", &self.wire_req.origin)
            .field("method", &self.wire_req.method)
            .field("credentials", &self.wire_req.credentials)
            .field("field_count", &self.wire_req.fields.len())
            .field("has_body", &self.wire_req.has_body)
            .field("query_req", &self.query_req)
            .field("header_pairs", &self.header_pairs)
            .finish()
    }
}

/// Normalized HTTP request JSON emitted by a `confined_wasm` capability's
/// `cap_start` export when returning `STATUS_NEED_TRANSPORT (1)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NormalizedCapRequest {
    pub origin_id: usize,
    pub origin: Option<String>,
    pub method: u8,
    pub credentials: u8,
    pub path_segments: Vec<String>,
    pub query_pairs: Vec<(String, Option<String>)>,
    pub header_pairs: Vec<(String, String)>,
    pub has_body: bool,
    pub body_bytes: Vec<u8>,
}

fn json_scalar_string(val: &JsonValue) -> Option<String> {
    match val {
        JsonValue::String(s) => Some(s.clone()),
        JsonValue::Number(n) => Some(n.to_string()),
        JsonValue::Bool(b) => Some(if *b { "true" } else { "false" }.to_owned()),
        JsonValue::Null | JsonValue::Array(_) | JsonValue::Object(_) => None,
    }
}

impl NormalizedCapRequest {
    /// Parses a normalized capability request JSON payload emitted by `cap_start`.
    pub fn from_json_bytes(bytes: &[u8]) -> Result<Self, CanonicalRequestError> {
        let text = std::str::from_utf8(bytes).map_err(|_| {
            CanonicalRequestError::protocol("capability request is not valid UTF-8")
        })?;
        let root: JsonValue = serde_json::from_str(text)
            .map_err(|_| CanonicalRequestError::protocol("malformed capability request JSON"))?;
        let Some(obj) = root.as_object() else {
            return Err(CanonicalRequestError::protocol(
                "capability request must be a JSON object",
            ));
        };

        let origin_id = match obj.get("origin_id") {
            Some(v) => v
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .unwrap_or(ORIGIN_NONE),
            None => ORIGIN_NONE,
        };

        let origin = match obj.get("origin") {
            None | Some(JsonValue::Null) => None,
            Some(JsonValue::String(s)) => Some(s.clone()),
            Some(_) => {
                return Err(CanonicalRequestError::protocol(
                    "capability request origin must be a string",
                ));
            }
        };

        let method = match obj.get("method") {
            Some(v) => match v.as_u64() {
                Some(n) if n <= 4 => n as u8,
                _ => 99,
            },
            None => 99,
        };

        let credentials = match obj.get("credentials") {
            None | Some(JsonValue::Null) => 0,
            Some(v) => v.as_u64().and_then(|n| u8::try_from(n).ok()).unwrap_or(255),
        };

        let mut path_segments = Vec::new();
        if let Some(segs_val) = obj.get("path_segments")
            && !segs_val.is_null()
        {
            let Some(arr) = segs_val.as_array() else {
                return Err(CanonicalRequestError::protocol(
                    "capability request path_segments must be an array",
                ));
            };
            path_segments.reserve(arr.len());
            for item in arr {
                let Some(s) = json_scalar_string(item) else {
                    return Err(CanonicalRequestError::protocol(
                        "capability path segment must be a scalar",
                    ));
                };
                path_segments.push(s);
            }
        }

        let mut query_pairs = Vec::new();
        if let Some(qp_val) = obj.get("query_pairs")
            && !qp_val.is_null()
        {
            let Some(arr) = qp_val.as_array() else {
                return Err(CanonicalRequestError::protocol(
                    "capability request query_pairs must be an array",
                ));
            };
            query_pairs.reserve(arr.len());
            for item in arr {
                let Some(pair) = item.as_array() else {
                    return Err(CanonicalRequestError::protocol(
                        "capability query_pairs entry must be a 2-element array",
                    ));
                };
                let key = pair
                    .first()
                    .and_then(json_scalar_string)
                    .unwrap_or_default();
                let val = match pair.get(1) {
                    None | Some(JsonValue::Null) => None,
                    Some(v) => {
                        let Some(sv) = json_scalar_string(v) else {
                            return Err(CanonicalRequestError::protocol(
                                "capability query parameter value must be a scalar",
                            ));
                        };
                        Some(sv)
                    }
                };
                query_pairs.push((key, val));
            }
        }

        let mut header_pairs = Vec::new();
        if let Some(hp_val) = obj.get("header_pairs")
            && !hp_val.is_null()
        {
            let Some(arr) = hp_val.as_array() else {
                return Err(CanonicalRequestError::protocol(
                    "capability request header_pairs must be an array",
                ));
            };
            header_pairs.reserve(arr.len());
            for item in arr {
                let Some(pair) = item.as_array() else {
                    return Err(CanonicalRequestError::protocol(
                        "capability header_pairs entry must be a 2-element array",
                    ));
                };
                let (Some(k_val), Some(v_val)) = (pair.first(), pair.get(1)) else {
                    return Err(CanonicalRequestError::protocol(
                        "capability header_pairs entry must contain key and value",
                    ));
                };
                let (Some(k), Some(v)) = (json_scalar_string(k_val), json_scalar_string(v_val))
                else {
                    return Err(CanonicalRequestError::protocol(
                        "capability header entry must be scalar strings",
                    ));
                };
                header_pairs.push((k, v));
            }
        }

        let has_body = obj
            .get("has_body")
            .and_then(JsonValue::as_bool)
            .unwrap_or(false);

        let mut body_bytes = Vec::new();
        if has_body
            && let Some(bb_val) = obj.get("body_bytes")
            && !bb_val.is_null()
        {
            let Some(arr) = bb_val.as_array() else {
                return Err(CanonicalRequestError::protocol(
                    "capability request body_bytes must be an array",
                ));
            };
            body_bytes.reserve(arr.len());
            for item in arr {
                let Some(b) = item.as_u64().and_then(|n| u8::try_from(n).ok()) else {
                    return Err(CanonicalRequestError::protocol(
                        "capability request body_bytes entries must be bytes 0..=255",
                    ));
                };
                body_bytes.push(b);
            }
        }

        Ok(Self {
            origin_id,
            origin,
            method,
            credentials,
            path_segments,
            query_pairs,
            header_pairs,
            has_body,
            body_bytes,
        })
    }
}

fn method_name_from_code(code: u8) -> Option<&'static str> {
    match code {
        METHOD_GET => Some("GET"),
        METHOD_POST => Some("POST"),
        METHOD_PUT => Some("PUT"),
        METHOD_PATCH => Some("PATCH"),
        METHOD_DELETE => Some("DELETE"),
        _ => None,
    }
}

fn method_code_from_name(method: &str) -> Option<(u8, &'static str)> {
    match method.to_ascii_uppercase().as_str() {
        "GET" => Some((METHOD_GET, "GET")),
        "POST" => Some((METHOD_POST, "POST")),
        "PUT" => Some((METHOD_PUT, "PUT")),
        "PATCH" => Some((METHOD_PATCH, "PATCH")),
        "DELETE" => Some((METHOD_DELETE, "DELETE")),
        _ => None,
    }
}

/// Validates a path segment identically to `dom_shell/caps.rs::isSafeWirePathSegment`.
pub fn is_safe_wire_path_segment(s: &str) -> bool {
    if s.is_empty() || s == "." || s == ".." {
        return false;
    }
    !s.bytes()
        .any(|b| b < 32 || b == 127 || b == b'/' || b == b'\\' || b == b'%')
}

fn push_percent_encoded(out: &mut String, byte: u8) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    out.push('%');
    out.push(HEX[(byte >> 4) as usize] as char);
    out.push(HEX[(byte & 0x0f) as usize] as char);
}

fn encode_uri_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')'
            )
        {
            out.push(b as char);
        } else {
            push_percent_encoded(&mut out, b);
        }
    }
    out
}

fn encode_whatwg_path_segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        if b <= 0x20
            || b >= 0x7f
            || matches!(b, b'"' | b'#' | b'<' | b'>' | b'?' | b'`' | b'{' | b'}')
        {
            push_percent_encoded(&mut out, b);
        } else {
            out.push(b as char);
        }
    }
    out
}

fn encode_form_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        if b == b' ' {
            out.push('+');
        } else if b.is_ascii_alphanumeric() || matches!(b, b'*' | b'-' | b'.' | b'_') {
            out.push(b as char);
        } else {
            push_percent_encoded(&mut out, b);
        }
    }
    out
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn decode_form_component_strict(input: &str) -> Result<String, ()> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
        } else if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err(());
            }
            let Some(hi) = hex_val(bytes[i + 1]) else {
                return Err(());
            };
            let Some(lo) = hex_val(bytes[i + 2]) else {
                return Err(());
            };
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| ())
}

fn append_form_pair(qs: &mut String, k: &str, v: &str) {
    if !qs.is_empty() {
        qs.push('&');
    }
    qs.push_str(&encode_form_component(k));
    qs.push('=');
    qs.push_str(&encode_form_component(v));
}

fn merge_query_headers(
    route: &RouteRule,
    host: Option<&SsrHostContext>,
    route_headers: BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    let mut headers = BTreeMap::new();
    // Forward host headers ONLY on same-origin routes, NEVER to third-party origins,
    // gated by the verified `actor_broker_checked::ssr_mediation::admit_forward_header` kernel.
    let is_same_origin = route.origin.is_none();
    if let Some(ctx) = host {
        for (k, v) in &ctx.forward_headers {
            let name_bytes = k.as_bytes().to_vec();
            if verified_admit_forward_header(is_same_origin, &name_bytes)
                && is_valid_http_header_value(v)
            {
                headers.insert(k.to_ascii_lowercase(), v.clone());
            }
        }
    }
    for (k, v) in route_headers {
        headers.insert(k, v);
    }
    headers
}

/// Builds ONE canonical broker `Request` + [`SsrQueryRequest`] from a
/// `confined_wasm` capability's [`NormalizedCapRequest`] JSON payload.
///
/// Exact parity with `dom_shell/caps.rs::buildCanonicalCapRequest`:
/// - Refuses `route.local_only` with `code = "denied"`.
/// - Derives HTTP method strictly from numeric `method` (`0..=4`).
/// - Enforces [`is_safe_wire_path_segment`] on every path segment.
/// - Binds every query parameter (required or presence-tagged optional) in
///   canonical `route.query_params` order (missing required -> `code = "protocol"`,
///   count/name mismatch -> `code = "denied"`).
/// - Lowercases and validates every header pair on `CHANNEL_HEADER`.
/// - Strictly verifies `origin_id` and optional `origin` against `route.origin`
///   and `origins`.
/// - Forwards `host.forward_headers` ONLY on same-origin routes (`route.origin.is_none()`).
pub fn build_canonical_cap_request(
    effect_id: u32,
    cap_req: &NormalizedCapRequest,
    route: &RouteRule,
    origins: &BTreeMap<String, usize>,
    host: Option<&SsrHostContext>,
) -> Result<CanonicalCapRequest, CanonicalRequestError> {
    if route.local_only {
        return Err(CanonicalRequestError::denied(
            "local-only capability has no transport authority",
        ));
    }

    let Some(method_name) = method_name_from_code(cap_req.method) else {
        return Err(CanonicalRequestError::denied(format!(
            "invalid capability HTTP method code {}",
            cap_req.method
        )));
    };

    let mut fields: Vec<Field> = Vec::new();
    let mut field_idx: usize = 0;

    for seg in &cap_req.path_segments {
        if !is_safe_wire_path_segment(seg) {
            return Err(CanonicalRequestError::denied(
                "unsafe capability path segment",
            ));
        }
        fields.push(Field {
            name: field_idx,
            channel: CHANNEL_PATH,
            value: seg.as_bytes().to_vec(),
        });
        field_idx += 1;
    }

    let mut canonical_query = String::new();
    if !route.query_params.is_empty() {
        if cap_req.query_pairs.len() != route.query_params.len() {
            return Err(CanonicalRequestError::denied(
                "capability query parameter count mismatch",
            ));
        }
        for (q_spec, (qk, qv)) in route.query_params.iter().zip(&cap_req.query_pairs) {
            if qk != &q_spec.name {
                return Err(CanonicalRequestError::denied(format!(
                    "capability query parameter name mismatch: {qk}"
                )));
            }
            if q_spec.required {
                let Some(sv) = qv.as_deref() else {
                    return Err(CanonicalRequestError::protocol(format!(
                        "missing required query parameter {qk}"
                    )));
                };
                push_query_fields(&mut fields, &mut field_idx, qk, sv.as_bytes());
                append_form_pair(&mut canonical_query, qk, sv);
            } else {
                push_optional_query_fields(
                    &mut fields,
                    &mut field_idx,
                    qk,
                    qv.as_deref().map(str::as_bytes),
                );
                if let Some(sv) = qv.as_deref() {
                    append_form_pair(&mut canonical_query, qk, sv);
                }
            }
        }
    } else {
        for (qk, qv) in &cap_req.query_pairs {
            let Some(sv) = qv.as_deref() else {
                return Err(CanonicalRequestError::protocol(format!(
                    "missing required query parameter {qk}"
                )));
            };
            push_query_fields(&mut fields, &mut field_idx, qk, sv.as_bytes());
            append_form_pair(&mut canonical_query, qk, sv);
        }
    }

    let mut header_pairs = Vec::with_capacity(cap_req.header_pairs.len());
    let mut route_headers = BTreeMap::new();
    for (hk, hv) in &cap_req.header_pairs {
        let lk = hk.to_ascii_lowercase();
        if !is_valid_http_header_name(&lk) || !is_valid_http_header_value(hv) {
            return Err(CanonicalRequestError::denied(format!(
                "invalid capability header {hk:?}"
            )));
        }
        push_header_fields(&mut fields, &mut field_idx, &lk, hv.as_bytes());
        header_pairs.push((lk.clone(), hv.clone()));
        route_headers.insert(lk, hv.clone());
    }

    let resolved_origin_id = match route.origin.as_deref() {
        None => {
            if cap_req.origin_id != ORIGIN_SAME {
                return Err(CanonicalRequestError::denied(format!(
                    "unapproved capability origin_id {}",
                    cap_req.origin_id
                )));
            }
            if let Some(cap_orig) = cap_req.origin.as_deref()
                && !cap_orig.is_empty()
            {
                return Err(CanonicalRequestError::denied(format!(
                    "capability origin {cap_orig} does not match same-origin route"
                )));
            }
            ORIGIN_SAME
        }
        Some(approved_origin) => {
            if !is_valid_csp_origin(approved_origin) {
                return Err(CanonicalRequestError::denied(format!(
                    "invalid approved third-party origin {approved_origin:?}"
                )));
            }
            let Some(approved_id) = origins.get(approved_origin).copied().filter(|&id| id >= 2)
            else {
                return Err(CanonicalRequestError::denied(format!(
                    "unapproved third-party origin {approved_origin:?}"
                )));
            };
            let Some((resolved_origin, _)) =
                origins.iter().find(|(_, id)| **id == cap_req.origin_id)
            else {
                return Err(CanonicalRequestError::denied(format!(
                    "unapproved capability origin_id {}",
                    cap_req.origin_id
                )));
            };
            if resolved_origin != approved_origin || cap_req.origin_id != approved_id {
                return Err(CanonicalRequestError::denied(format!(
                    "capability origin_id {} ({resolved_origin}) does not match approved origin {approved_origin}",
                    cap_req.origin_id
                )));
            }
            if let Some(cap_orig) = cap_req.origin.as_deref()
                && !cap_orig.is_empty()
                && cap_orig != approved_origin
            {
                return Err(CanonicalRequestError::denied(format!(
                    "capability origin {cap_orig} does not match approved origin {approved_origin}"
                )));
            }
            approved_id
        }
    };

    let canonical_path = if cap_req.path_segments.is_empty() {
        "/".to_owned()
    } else {
        let encoded: Vec<String> = cap_req
            .path_segments
            .iter()
            .map(|s| encode_uri_component(s))
            .collect();
        format!("/{}", encoded.join("/"))
    };
    let rel_url = if canonical_query.is_empty() {
        canonical_path.clone()
    } else {
        format!("{canonical_path}?{canonical_query}")
    };
    let full_url = match &route.origin {
        Some(orig) => format!("{orig}{rel_url}"),
        None => rel_url,
    };

    let has_body = cap_req.has_body;
    let body_bytes = if has_body {
        cap_req.body_bytes.clone()
    } else {
        Vec::new()
    };

    let wire_req = BrokerRequest {
        origin: resolved_origin_id,
        method: cap_req.method,
        credentials: cap_req.credentials,
        fields,
        has_body,
        body: body_bytes.clone(),
    };

    let headers = merge_query_headers(route, host, route_headers);
    let query_req = SsrQueryRequest {
        effect_id,
        url: full_url,
        path: canonical_path,
        query: canonical_query,
        method: method_name.to_owned(),
        headers,
        body: has_body.then_some(body_bytes),
        route: route.clone(),
        origin: route.origin.clone(),
        deadline_ms: 0,
    };

    Ok(CanonicalCapRequest {
        wire_req,
        query_req,
        header_pairs,
    })
}

/// Parses an optional `http://` or `https://` origin prefix out of `no_frag_query`,
/// returning `Ok(Some((canonical_origin, raw_path)))` for absolute URLs or
/// `Ok(None)` for relative paths. Rejects non-HTTP(S) schemes, userinfo, and
/// malformed authorities.
fn split_absolute_http_origin(
    no_frag_query: &str,
) -> Result<Option<(String, &str)>, CanonicalRequestError> {
    let Some(colon_idx) = no_frag_query.find(':') else {
        return Ok(None);
    };
    if no_frag_query[..colon_idx].contains('/') {
        return Ok(None);
    }
    let raw_scheme = &no_frag_query[..colon_idx];
    let valid_scheme = raw_scheme
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphabetic)
        && raw_scheme
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'));
    if !valid_scheme {
        return Err(CanonicalRequestError::denied("malformed URL"));
    }
    let scheme = raw_scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err(CanonicalRequestError::denied("disallowed URL protocol"));
    }
    let Some(after_scheme) = no_frag_query[colon_idx..].strip_prefix("://") else {
        return Err(CanonicalRequestError::denied("disallowed URL protocol"));
    };
    let (authority_raw, raw_path) = match after_scheme.find('/') {
        Some(idx) => (&after_scheme[..idx], &after_scheme[idx..]),
        None => (after_scheme, "/"),
    };
    if authority_raw.is_empty() || authority_raw.contains('@') {
        return Err(CanonicalRequestError::denied("malformed URL"));
    }
    let authority_lower = authority_raw.to_ascii_lowercase();
    let canonical_authority = if let Some((host, port_str)) = authority_lower.split_once(':') {
        let Ok(port) = port_str.parse::<u16>() else {
            return Err(CanonicalRequestError::denied("malformed URL"));
        };
        if port == 0 || port.to_string() != port_str {
            return Err(CanonicalRequestError::denied("malformed URL"));
        }
        let is_default_port =
            (scheme == "https" && port == 443) || (scheme == "http" && port == 80);
        if is_default_port {
            host.to_owned()
        } else {
            authority_lower
        }
    } else {
        authority_lower
    };

    let origin = format!("{scheme}://{canonical_authority}");
    if !is_valid_csp_origin(&origin) {
        return Err(CanonicalRequestError::denied(format!(
            "invalid URL origin {origin:?}"
        )));
    }
    Ok(Some((origin, raw_path)))
}

/// Builds ONE canonical broker `Request` + [`SsrQueryRequest`] from a raw URL,
/// method, headers, and optional body (used for `trusted_host`
/// [`SsrMediatedFetcher`] and direct non-wire neutral requests).
///
/// Exact parity with `dom_shell/core.rs::buildCanonicalFetchRequest`:
/// - Refuses `route.local_only` with `code = "denied"`.
/// - Rejects empty URLs, ASCII control bytes, backslashes, scheme-relative
///   `//...` URLs, non-HTTP(S) schemes, empty/dot/traversal path segments, and
///   origin mismatches against `route.origin`.
/// - Strictly decodes query parameters into 2-field `CHANNEL_QUERY` pairs and
///   re-encodes `SsrQueryRequest::query` canonically.
/// - Validates and lowercases headers into 2-field `CHANNEL_HEADER` pairs.
/// - Forwards `host.forward_headers` ONLY on same-origin routes and NEVER into
///   `wire_req.fields`.
pub fn build_canonical_fetch_request(
    effect_id: u32,
    req: &SsrMediatedFetchRequest,
    route: &RouteRule,
    origins: &BTreeMap<String, usize>,
    host: Option<&SsrHostContext>,
) -> Result<CanonicalCapRequest, CanonicalRequestError> {
    if route.local_only {
        return Err(CanonicalRequestError::denied(
            "local-only capability has no transport authority",
        ));
    }

    let Some((method_code, method_name)) = method_code_from_name(&req.method) else {
        return Err(CanonicalRequestError::denied(format!(
            "unsupported HTTP method {:?}",
            req.method
        )));
    };

    let raw_input = req.url.as_str();
    if raw_input.is_empty()
        || raw_input
            .bytes()
            .any(|b| b < 0x20 || b == 0x7f || b == b'\\')
    {
        return Err(CanonicalRequestError::denied(
            "invalid control character or backslash in URL",
        ));
    }
    let before_frag = raw_input
        .split_once('#')
        .map_or(raw_input, |(before, _)| before);
    let (no_frag_query, raw_query) = before_frag.split_once('?').unwrap_or((before_frag, ""));
    if no_frag_query.starts_with("//") {
        return Err(CanonicalRequestError::denied(
            "scheme-relative URL rejected",
        ));
    }

    let (parsed_origin, raw_path) = match split_absolute_http_origin(no_frag_query)? {
        Some((orig, path)) => (Some(orig), path),
        None => (None, no_frag_query),
    };

    let origin_id = match route.origin.as_deref() {
        Some(approved_origin) => {
            if !is_valid_csp_origin(approved_origin) {
                return Err(CanonicalRequestError::denied(format!(
                    "invalid approved third-party origin {approved_origin:?}"
                )));
            }
            if let Some(orig) = parsed_origin.as_deref()
                && orig != approved_origin
            {
                return Err(CanonicalRequestError::denied(format!(
                    "origin {orig} does not match approved origin {approved_origin}"
                )));
            }
            match origins.get(approved_origin).copied() {
                Some(id) if id >= 2 => id,
                _ => {
                    return Err(CanonicalRequestError::denied(format!(
                        "unapproved third-party origin {approved_origin:?}"
                    )));
                }
            }
        }
        None => {
            if let Some(orig) = parsed_origin.as_deref() {
                return Err(CanonicalRequestError::denied(format!(
                    "origin {orig} does not match same-origin route"
                )));
            }
            ORIGIN_SAME
        }
    };

    let segs: Vec<&str> = if raw_path.is_empty() || raw_path == "/" {
        Vec::new()
    } else {
        let trimmed = raw_path.strip_prefix('/').unwrap_or(raw_path);
        trimmed.split('/').collect()
    };

    let mut fields: Vec<Field> = Vec::new();
    let mut field_idx: usize = 0;
    for &s in &segs {
        if !is_safe_wire_path_segment(s) {
            return Err(CanonicalRequestError::denied(
                "empty, dot, percent, control, or backslash path segment rejected",
            ));
        }
        fields.push(Field {
            name: field_idx,
            channel: CHANNEL_PATH,
            value: s.as_bytes().to_vec(),
        });
        field_idx += 1;
    }

    let mut canonical_query = String::new();
    if !raw_query.is_empty() {
        for pair in raw_query.split('&').filter(|p| !p.is_empty()) {
            let (raw_k, raw_v) = pair.split_once('=').unwrap_or((pair, ""));
            let Ok(dk) = decode_form_component_strict(raw_k) else {
                return Err(CanonicalRequestError::denied(
                    "invalid percent-encoding in URL query key",
                ));
            };
            let Ok(dv) = decode_form_component_strict(raw_v) else {
                return Err(CanonicalRequestError::denied(
                    "invalid percent-encoding in URL query value",
                ));
            };
            push_query_fields(&mut fields, &mut field_idx, &dk, dv.as_bytes());
            append_form_pair(&mut canonical_query, &dk, &dv);
        }
    }

    let mut header_pairs = Vec::with_capacity(req.headers.len());
    let mut route_headers = BTreeMap::new();
    for (hk, hv) in &req.headers {
        let lk = hk.to_ascii_lowercase();
        if !is_valid_http_header_name(&lk) || !is_valid_http_header_value(hv) {
            return Err(CanonicalRequestError::denied(format!(
                "invalid HTTP header {hk:?}"
            )));
        }
        push_header_fields(&mut fields, &mut field_idx, &lk, hv.as_bytes());
        header_pairs.push((lk.clone(), hv.clone()));
        route_headers.insert(lk, hv.clone());
    }

    let has_body = method_code != METHOD_GET && req.body.is_some();
    let body_bytes = if has_body {
        req.body.clone().unwrap_or_default()
    } else {
        Vec::new()
    };

    let canonical_path = if segs.is_empty() {
        "/".to_owned()
    } else {
        let encoded: Vec<String> = segs.iter().map(|s| encode_whatwg_path_segment(s)).collect();
        format!("/{}", encoded.join("/"))
    };
    let rel_url = if canonical_query.is_empty() {
        canonical_path.clone()
    } else {
        format!("{canonical_path}?{canonical_query}")
    };
    let full_url = match &route.origin {
        Some(orig) => format!("{orig}{rel_url}"),
        None => rel_url,
    };

    let wire_req = BrokerRequest {
        origin: origin_id,
        method: method_code,
        credentials: route.plan.credentials,
        fields,
        has_body,
        body: body_bytes.clone(),
    };

    let headers = merge_query_headers(route, host, route_headers);
    let query_req = SsrQueryRequest {
        effect_id,
        url: full_url,
        path: canonical_path,
        query: canonical_query,
        method: method_name.to_owned(),
        headers,
        body: has_body.then_some(body_bytes),
        route: route.clone(),
        origin: route.origin.clone(),
        deadline_ms: 0,
    };

    Ok(CanonicalCapRequest {
        wire_req,
        query_req,
        header_pairs,
    })
}

// ============================================================================
// Trusted Host SSR Capability Trait & Mediated Fetcher
// ============================================================================

/// Broker-mediated HTTP request issued by a registered [`SsrTrustedCapability`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SsrMediatedFetchRequest {
    /// Relative path (same-origin) or absolute HTTP(S) URL (approved third-party origin).
    pub url: String,
    /// HTTP method (e.g. `"GET"`, `"POST"`).
    pub method: String,
    /// Explicit request headers `(name, value)` mediated by the broker.
    pub headers: Vec<(String, String)>,
    /// Optional raw request body bytes.
    pub body: Option<Vec<u8>>,
}

impl SsrMediatedFetchRequest {
    /// Convenience constructor for a `GET` request with no headers or body.
    pub fn get(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            method: "GET".to_owned(),
            headers: Vec::new(),
            body: None,
        }
    }

    /// Convenience constructor for a `POST` request with `content-type: application/json`.
    pub fn post_json(url: impl Into<String>, body: impl Into<Vec<u8>>) -> Self {
        Self {
            url: url.into(),
            method: "POST".to_owned(),
            headers: vec![("content-type".to_owned(), "application/json".to_owned())],
            body: Some(body.into()),
        }
    }
}

/// Typed error returned by [`SsrMediatedFetcher::fetch`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SsrMediatedFetchError {
    /// Required host credentials were absent or authentication was required.
    AuthRequired(String),
    /// Denied by broker policy, origin/path check, or `local_only` route.
    Denied(String),
    /// Request or response exceeded route header/body/URL budgets.
    Budget(String),
    /// Response failed neutral evaluator matching or protocol validation.
    Protocol(String),
    /// Transport unavailable or neutral evaluator verdict was `"indeterminate"`.
    Unavailable(String),
    /// Effect cancelled or SSR deadline expired.
    Cancelled,
    /// Underlying [`crate::transport::SsrTransport::execute_http`] deferred to hydration.
    Deferred,
}

impl SsrMediatedFetchError {
    /// Returns the Wodget failure code corresponding to this fetch error.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::AuthRequired(_) => "auth_required",
            Self::Denied(_) => "denied",
            Self::Budget(_) => "budget",
            Self::Protocol(_) => "protocol",
            Self::Unavailable(_) => "unavailable",
            Self::Cancelled => "cancelled",
            Self::Deferred => "deferred",
        }
    }
}

impl fmt::Display for SsrMediatedFetchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AuthRequired(msg) => write!(f, "auth_required: {msg}"),
            Self::Denied(msg) => write!(f, "denied: {msg}"),
            Self::Budget(msg) => write!(f, "budget: {msg}"),
            Self::Protocol(msg) => write!(f, "protocol: {msg}"),
            Self::Unavailable(msg) => write!(f, "unavailable: {msg}"),
            Self::Cancelled => write!(f, "cancelled"),
            Self::Deferred => write!(f, "deferred"),
        }
    }
}

impl std::error::Error for SsrMediatedFetchError {}

/// Broker-mediated HTTP fetcher injected into [`SsrTrustedContext`].
///
/// Implementations enforce `route.local_only`, canonical request validation,
/// request byte budgets, Verus-verified `BrokerEngine` single-use `Issue`,
/// `SsrTransport::execute_http`, header/body response budgets, and neutral
/// response evaluation.
pub trait SsrMediatedFetcher {
    /// Executes one broker-mediated HTTP fetch for the active capability call.
    fn fetch(
        &mut self,
        req: SsrMediatedFetchRequest,
    ) -> Result<SsrHttpResponse, SsrMediatedFetchError>;
}

impl<F> SsrMediatedFetcher for F
where
    F: FnMut(SsrMediatedFetchRequest) -> Result<SsrHttpResponse, SsrMediatedFetchError>,
{
    fn fetch(
        &mut self,
        req: SsrMediatedFetchRequest,
    ) -> Result<SsrHttpResponse, SsrMediatedFetchError> {
        (self)(req)
    }
}

/// Execution context passed to [`SsrTrustedCapability::invoke`].
pub struct SsrTrustedContext<'a> {
    /// Wodget operation name being executed.
    pub operation: &'a str,
    /// Approved capability binding name from `manifest.json`.
    pub binding: &'a str,
    /// Approved capability export identifier from `manifest.json`, if declared.
    pub export_id: Option<&'a str>,
    /// Authoritative manifest `source_digest` pin, if declared.
    pub source_digest: Option<&'a str>,
    /// Authoritative manifest `binding_digest` pin, if declared.
    pub binding_digest: Option<&'a str>,
    /// Authoritative manifest transport `plan_digest`, if declared.
    pub plan_digest: Option<&'a str>,
    /// Name of the calling Wodget actor.
    pub actor_name: &'a str,
    /// Deterministic actor VM effect identifier for this invocation.
    pub effect_id: u32,
    /// Raw JSON argument payload emitted by the actor.
    pub arg_json: &'a str,
    /// Approved manifest [`RouteRule`] authorizing this invocation.
    pub route: &'a RouteRule,
    /// Approved neutral response completion rules for this route.
    pub expected_completions: &'a [NeutralResponseRule],
    /// Optional host-supplied per-request SSR context (alias of [`Self::host_context`]).
    pub host: Option<&'a SsrHostContext>,
    /// Optional host-supplied per-request SSR context.
    pub host_context: Option<&'a SsrHostContext>,
    /// Remaining wall-clock SSR deadline budget as a [`Duration`].
    pub remaining_deadline: Duration,
    /// Remaining wall-clock SSR deadline budget in milliseconds.
    pub deadline_ms: u64,
    /// Cancellation flag signaled when the request deadline expires or the host cancels rendering.
    pub cancelled: Arc<AtomicBool>,
    /// Active credential mode kind authorizing this invocation (never exposes
    /// a live credential provider handle).
    pub credential_mode: SsrCredentialModeKind,
    /// Broker-mediated HTTP fetcher bound to the active broker call and transport.
    pub fetcher: &'a mut dyn SsrMediatedFetcher,
}

/// Host-registered trusted SSR capability (`trust == "trusted_host"`).
pub trait SsrTrustedCapability: Send + Sync {
    /// Executes the trusted capability synchronously on a bounded SSR worker thread.
    fn invoke(&self, ctx: &mut SsrTrustedContext<'_>) -> SsrQueryOutcome;
}

type TrustedCapabilityClosure =
    Box<dyn Fn(&mut SsrTrustedContext<'_>) -> SsrQueryOutcome + Send + Sync>;

/// Closure adapter implementing [`SsrTrustedCapability`].
pub struct ClosureTrustedCapability {
    handler: TrustedCapabilityClosure,
}

impl ClosureTrustedCapability {
    /// Wraps a `Send + Sync` closure as an [`SsrTrustedCapability`].
    pub fn new<F>(handler: F) -> Self
    where
        F: Fn(&mut SsrTrustedContext<'_>) -> SsrQueryOutcome + Send + Sync + 'static,
    {
        Self {
            handler: Box::new(handler),
        }
    }
}

impl SsrTrustedCapability for ClosureTrustedCapability {
    fn invoke(&self, ctx: &mut SsrTrustedContext<'_>) -> SsrQueryOutcome {
        (self.handler)(ctx)
    }
}

// ============================================================================
// Confined WASM Capability ABI v1 Trait, Pin Validation, & Gateway Backend
// ============================================================================

/// Byte-oriented WASM Capability State-Machine ABI v1 instance mirroring the
/// `cap_*` exports (`cap_abi_version`, `cap_init_plan`, `cap_start`,
/// `cap_on_response`, `cap_output_ptr`/`cap_output_len`, `cap_dispose`).
///
/// Hosts MUST call [`Self::dispose`] on every exit path (see [`WasmCapGuard`]).
pub trait WasmCapabilityInstance: Send {
    /// Returns the capability ABI version (must equal `1`).
    fn abi_version(&mut self) -> u32;
    /// Initializes the capability with its declarative plan bytes (`0` = OK).
    fn init_plan(&mut self, plan_bytes: &[u8]) -> i32;
    /// Starts an operation (`1` = need transport, `2` = complete ok, `3` = complete err).
    fn start(&mut self, op_id: u32, arg_bytes: &[u8]) -> i32;
    /// Delivers the raw HTTP status and response body bytes (`2` = complete ok, `3` = complete err).
    fn on_response(&mut self, status: u32, body: &[u8]) -> i32;
    /// Delivers raw HTTP status, response headers, and body bytes (defaults to
    /// [`Self::on_response`] for ABI v1 implementations that do not inspect headers).
    fn on_response_with_headers(
        &mut self,
        status: u32,
        _headers: &[(String, String)],
        body: &[u8],
    ) -> i32 {
        self.on_response(status, body)
    }
    /// Returns the output buffer populated by the most recent ABI call.
    fn output(&self) -> &[u8];
    /// Scrubs and disposes all instance state (`0` = OK).
    fn dispose(&mut self) -> i32;
}

/// RAII drop guard ensuring [`WasmCapabilityInstance::dispose`] is called
/// unconditionally on every exit path (normal return, error, timeout, or unwind).
pub struct WasmCapGuard {
    inner: Box<dyn WasmCapabilityInstance>,
    disposed: bool,
}

impl WasmCapGuard {
    /// Wraps a newly instantiated [`WasmCapabilityInstance`].
    pub fn new(inner: Box<dyn WasmCapabilityInstance>) -> Self {
        Self {
            inner,
            disposed: false,
        }
    }

    /// Explicitly disposes the underlying instance once.
    pub fn dispose_now(&mut self) -> i32 {
        if self.disposed {
            return 0;
        }
        self.disposed = true;
        self.inner.dispose()
    }
}

impl Deref for WasmCapGuard {
    type Target = dyn WasmCapabilityInstance;

    fn deref(&self) -> &Self::Target {
        &*self.inner
    }
}

impl DerefMut for WasmCapGuard {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut *self.inner
    }
}

impl Drop for WasmCapGuard {
    fn drop(&mut self) {
        let _ = self.dispose_now();
    }
}

/// Factory producing fresh per-invocation [`WasmCapabilityInstance`]s for a
/// `confined_wasm` binding.
pub trait WasmCapabilityFactory: Send + Sync {
    /// Lowercase hex SHA-256 digest of the capability's pinned WASM artifact,
    /// checked against `manifest.capabilities.approved[i].source_digest`.
    fn source_digest(&self) -> Option<&str>;
    /// Optional explicit import set declared by the factory, checked to be a
    /// subset of `manifest.capabilities.approved[i].allowed_imports`.
    fn allowed_imports(&self) -> Option<&[String]>;
    /// Declarative plan JSON bytes passed to [`WasmCapabilityInstance::init_plan`].
    fn plan_json(&self) -> &[u8];
    /// Resolves a Wodget operation name to its numeric capability `op_id`.
    fn op_id_for(&self, operation: &str) -> Option<u32>;
    /// Instantiates a fresh isolated [`WasmCapabilityInstance`].
    fn instantiate(&self) -> Result<Box<dyn WasmCapabilityInstance>, String>;
}

fn normalize_allowed_import_set(imports: &[String]) -> BTreeSet<String> {
    let mut set = BTreeSet::new();
    for item in imports {
        set.insert(item.clone());
        if item.contains(':') {
            set.insert(item.replacen(':', ".", 1));
        }
        if item.contains('.') {
            set.insert(item.replacen('.', ":", 1));
        }
    }
    set
}

fn is_valid_sha256_hex(s: &str) -> bool {
    is_hex64_lower(&s.as_bytes().to_vec())
}

/// Validates authoritative operator-approved manifest pins (`source_digest` and
/// `allowed_imports`) against a registered [`WasmCapabilityFactory`] before
/// instantiation.
///
/// Exact fail-closed parity with `dom_shell/caps.rs::resolveAuthoritativeWasmSpec`:
/// - Rejects `trust == "confined_adapter"`.
/// - For `trust == "confined_wasm"`, a missing/empty manifest `source_digest`
///   fails closed with `CAP_DIGEST_MISMATCH`.
/// - Whenever `approved.source_digest` is present, both the manifest pin and
///   `factory.source_digest()` MUST be valid 64-character hex SHA-256 digests
///   and match case-insensitively (fails closed on missing, malformed, or
///   mismatched digests).
/// - Whenever `trust == "confined_wasm"` or `approved.allowed_imports` is non-empty,
///   any `factory.allowed_imports()` must be a subset of `approved.allowed_imports`
///   (normalizing `.` and `:` separators); an empty `approved.allowed_imports` on
///   `confined_wasm` permits ZERO imports (not default WASI).
pub fn validate_wasm_cap_pins(
    approved: &CapabilityBindingEntry,
    factory: &dyn WasmCapabilityFactory,
) -> Result<(), String> {
    if approved.trust == "confined_adapter" {
        return Err(
            "CAP_UNSUPPORTED_TRUST: confined_adapter is not supported on WASM/SSR".to_owned(),
        );
    }

    let manifest_digest = approved
        .source_digest
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if approved.trust == "confined_wasm" && manifest_digest.is_none() {
        return Err(
            "CAP_DIGEST_MISMATCH: missing required manifest source_digest pin for confined_wasm"
                .to_owned(),
        );
    }

    if let Some(pinned) = manifest_digest {
        let pinned_lower = pinned.to_ascii_lowercase();
        if !is_valid_sha256_hex(&pinned_lower) {
            return Err(format!(
                "CAP_DIGEST_MISMATCH: invalid manifest source_digest pin ({pinned_lower})"
            ));
        }
        let Some(actual) = factory
            .source_digest()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return Err(format!(
                "CAP_DIGEST_MISMATCH: missing factory source_digest for manifest pin ({pinned_lower})"
            ));
        };
        let actual_lower = actual.to_ascii_lowercase();
        if !is_valid_sha256_hex(&actual_lower) {
            return Err(format!(
                "CAP_DIGEST_MISMATCH: invalid factory source_digest ({actual_lower})"
            ));
        }
        if actual_lower != pinned_lower {
            return Err(format!(
                "CAP_DIGEST_MISMATCH: factory source_digest ({actual_lower}) conflicts with manifest pin ({pinned_lower})"
            ));
        }
    }

    let has_manifest_import_pin =
        approved.trust == "confined_wasm" || !approved.allowed_imports.is_empty();
    if has_manifest_import_pin {
        let manifest_allowed = normalize_allowed_import_set(&approved.allowed_imports);
        if let Some(factory_imports) = factory.allowed_imports() {
            for imp in factory_imports {
                let dot = imp.replacen(':', ".", 1);
                let colon = imp.replacen('.', ":", 1);
                if !manifest_allowed.contains(imp)
                    && !manifest_allowed.contains(&dot)
                    && !manifest_allowed.contains(&colon)
                {
                    return Err(format!(
                        "CAP_FORBIDDEN_IMPORT: factory allowed_imports widens manifest pin ({imp})"
                    ));
                }
            }
        }
    }

    if approved.trust == "confined_wasm" {
        let pinned_bytes = manifest_digest
            .map(|s| s.to_ascii_lowercase().into_bytes())
            .unwrap_or_default();
        let actual_bytes = factory
            .source_digest()
            .map(|s| s.trim().to_ascii_lowercase().into_bytes())
            .unwrap_or_default();
        let allowed_vec: Vec<Vec<u8>> = normalize_allowed_import_set(&approved.allowed_imports)
            .into_iter()
            .map(String::into_bytes)
            .collect();
        let imports_vec: Vec<Vec<u8>> = factory
            .allowed_imports()
            .unwrap_or(&[])
            .iter()
            .map(|imp| imp.as_bytes().to_vec())
            .collect();
        if !verified_admit_capability_pin(
            &pinned_bytes,
            &actual_bytes,
            true,
            &imports_vec,
            &allowed_vec,
        ) {
            return Err(
                "CAP_DIGEST_MISMATCH: confined_wasm capability pin rejected by verified kernel"
                    .to_owned(),
            );
        }
    }

    Ok(())
}

struct InProcessGatewayInstance {
    engine: GatewayEngine,
}

impl InProcessGatewayInstance {
    const fn new() -> Self {
        Self {
            engine: GatewayEngine::new(),
        }
    }
}

impl WasmCapabilityInstance for InProcessGatewayInstance {
    fn abi_version(&mut self) -> u32 {
        CAP_ABI_VERSION
    }

    fn init_plan(&mut self, plan_bytes: &[u8]) -> i32 {
        match self.engine.set_input_bytes(plan_bytes) {
            Ok(len) => self.engine.init_plan_from_input(len),
            Err(code) => code,
        }
    }

    fn start(&mut self, op_id: u32, arg_bytes: &[u8]) -> i32 {
        match self.engine.set_input_bytes(arg_bytes) {
            Ok(len) => self.engine.start_from_input(op_id, len),
            Err(code) => code,
        }
    }

    fn on_response(&mut self, status: u32, body: &[u8]) -> i32 {
        match self.engine.set_input_bytes(body) {
            Ok(len) => self.engine.on_response_from_input(status, len),
            Err(code) => code,
        }
    }

    fn on_response_with_headers(
        &mut self,
        status: u32,
        headers: &[(String, String)],
        body: &[u8],
    ) -> i32 {
        let filtered: Vec<(String, String)> = headers
            .iter()
            .filter(|(k, _)| !k.eq_ignore_ascii_case("set-cookie"))
            .cloned()
            .collect();
        match self.engine.set_input_bytes(body) {
            Ok(len) => self
                .engine
                .on_response_with_headers_from_input(status, &filtered, len),
            Err(code) => code,
        }
    }

    fn output(&self) -> &[u8] {
        self.engine.output()
    }

    fn dispose(&mut self) -> i32 {
        self.engine.dispose()
    }
}

/// Built-in [`WasmCapabilityFactory`] backed by the `#[forbid(unsafe_code)]`
/// in-process `gateway_capability_wasm::engine::GatewayEngine`.
///
/// Validates the declarative `GatewayPlan` JSON at construction time, derives
/// operation-name-to-`op_id` mappings automatically from optional `"operation"`
/// or `"name"` annotations (plus single-op default fallback), and allows
/// pinning `source_digest` and `allowed_imports` for [`validate_wasm_cap_pins`].
#[derive(Clone, Debug)]
pub struct InProcessGatewayCapability {
    plan_json: Vec<u8>,
    op_ids: BTreeMap<String, u32>,
    default_op_id: Option<u32>,
    source_digest: Option<String>,
    allowed_imports: Option<Vec<String>>,
}

impl InProcessGatewayCapability {
    /// Constructs a validated in-process gateway capability factory from
    /// declarative `GatewayPlan` JSON bytes or string.
    pub fn from_plan_json(plan_json: impl Into<Vec<u8>>) -> Result<Self, String> {
        let plan_json = plan_json.into();
        let parsed = GatewayPlan::parse_json_bytes(&plan_json)
            .map_err(|err| format!("invalid GatewayPlan JSON: {err:?}"))?;

        let mut op_ids = BTreeMap::new();
        if let Ok(root) = serde_json::from_slice::<JsonValue>(&plan_json)
            && let Some(ops_arr) = root.get("ops").and_then(JsonValue::as_array)
        {
            for (idx, item) in ops_arr.iter().enumerate() {
                if let Some(op_plan) = parsed.ops.get(idx)
                    && let Some(op_name) = item
                        .get("operation")
                        .or_else(|| item.get("name"))
                        .and_then(JsonValue::as_str)
                        .filter(|s| !s.is_empty())
                    && op_ids.insert(op_name.to_owned(), op_plan.op_id).is_some()
                {
                    return Err(format!(
                        "duplicate operation name {op_name:?} in GatewayPlan"
                    ));
                }
            }
        }

        let default_op_id =
            (parsed.ops.len() == 1 && op_ids.is_empty()).then(|| parsed.ops[0].op_id);

        Ok(Self {
            plan_json,
            op_ids,
            default_op_id,
            source_digest: None,
            allowed_imports: None,
        })
    }

    /// Sets the pinned lowercase hex SHA-256 `source_digest` checked against
    /// `manifest.capabilities.approved`.
    pub fn with_source_digest(mut self, digest: impl Into<String>) -> Self {
        self.source_digest = Some(digest.into().to_ascii_lowercase());
        self
    }

    /// Computes and pins `source_digest` directly from the corresponding `.wasm`
    /// artifact bytes via SHA-256.
    pub fn with_wasm_bytes_digest(self, wasm_bytes: &[u8]) -> Self {
        self.with_source_digest(sha256_hex(wasm_bytes))
    }

    /// Sets explicit `allowed_imports` checked against
    /// `manifest.capabilities.approved`.
    pub fn with_allowed_imports<I, S>(mut self, imports: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.allowed_imports = Some(imports.into_iter().map(Into::into).collect());
        self
    }

    /// Maps a Wodget operation name to a specific numeric `op_id` in the plan.
    pub fn with_op_id(mut self, operation: impl Into<String>, op_id: u32) -> Self {
        self.op_ids.insert(operation.into(), op_id);
        self
    }

    /// Maps multiple Wodget operation names to numeric `op_id`s.
    pub fn with_op_ids<I, S>(mut self, mappings: I) -> Self
    where
        I: IntoIterator<Item = (S, u32)>,
        S: Into<String>,
    {
        for (op, id) in mappings {
            self.op_ids.insert(op.into(), id);
        }
        self
    }

    /// Sets a fallback `op_id` used when an operation name is not present in
    /// the explicit map.
    pub fn with_default_op_id(mut self, op_id: u32) -> Self {
        self.default_op_id = Some(op_id);
        self
    }
}

impl WasmCapabilityFactory for InProcessGatewayCapability {
    fn source_digest(&self) -> Option<&str> {
        self.source_digest.as_deref()
    }

    fn allowed_imports(&self) -> Option<&[String]> {
        self.allowed_imports.as_deref()
    }

    fn plan_json(&self) -> &[u8] {
        &self.plan_json
    }

    fn op_id_for(&self, operation: &str) -> Option<u32> {
        self.op_ids.get(operation).copied().or(self.default_op_id)
    }

    fn instantiate(&self) -> Result<Box<dyn WasmCapabilityInstance>, String> {
        Ok(Box::new(InProcessGatewayInstance::new()))
    }
}

// ============================================================================
// Extensible Sandboxed WASM Capability Backend & Module Cache (Sec. 17)
// ============================================================================

/// Cache key for immutable compiled WASM capability modules.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WasmCapabilityModuleKey {
    /// Verified lowercase hex SHA-256 digest of the WASM artifact bytes.
    pub artifact_digest: String,
    /// Capability ABI version (must equal `1`).
    pub abi_version: u32,
}

/// Immutable compiled WASM capability module shared across concurrent requests.
///
/// Implementations MUST instantiate a fresh isolated per-invocation
/// [`WasmCapabilityInstance`] from [`Self::instantiate`] and never share
/// mutable guest memory or state across invocations.
pub trait CompiledWasmCapabilityModule: Send + Sync {
    /// Verified lowercase hex SHA-256 digest of the compiled WASM artifact.
    fn artifact_digest(&self) -> &str;
    /// Capability ABI version supported by this compiled module (must equal `1`).
    fn abi_version(&self) -> u32 {
        1
    }
    /// Exact import descriptors required by the compiled module (e.g.,
    /// `"wasi_snapshot_preview1.fd_write"`), checked against manifest pins.
    fn required_imports(&self) -> &[String];
    /// Instantiates a fresh isolated per-invocation [`WasmCapabilityInstance`].
    fn instantiate(&self) -> Result<Box<dyn WasmCapabilityInstance>, String>;
}

/// Pluggable sandboxed WASM capability runtime backend (e.g., Wasmtime, Wasmi,
/// or host-embedded runtime) compiling verified bytes into reusable
/// [`CompiledWasmCapabilityModule`]s.
pub trait WasmCapabilityBackend: Send + Sync {
    /// Compiles verified WASM artifact bytes into an immutable reusable module.
    fn compile_module(
        &self,
        wasm_bytes: &[u8],
        artifact_digest: &str,
    ) -> Result<Arc<dyn CompiledWasmCapabilityModule>, String>;
}

/// Thread-safe cache of immutable [`CompiledWasmCapabilityModule`]s keyed by
/// `(artifact_digest, abi_version)`.
pub struct WasmCapabilityModuleCache {
    backend: Arc<dyn WasmCapabilityBackend>,
    modules: RwLock<BTreeMap<WasmCapabilityModuleKey, Arc<dyn CompiledWasmCapabilityModule>>>,
    hits: AtomicUsize,
    misses: AtomicUsize,
}

impl fmt::Debug for WasmCapabilityModuleCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = self.modules.read().map(|g| g.len()).unwrap_or(0);
        f.debug_struct("WasmCapabilityModuleCache")
            .field("cached_modules", &count)
            .field("hits", &self.hits.load(Ordering::Relaxed))
            .field("misses", &self.misses.load(Ordering::Relaxed))
            .finish()
    }
}

impl WasmCapabilityModuleCache {
    /// Creates a new module cache backed by `backend`.
    pub fn new(backend: Arc<dyn WasmCapabilityBackend>) -> Self {
        Self {
            backend,
            modules: RwLock::new(BTreeMap::new()),
            hits: AtomicUsize::new(0),
            misses: AtomicUsize::new(0),
        }
    }

    /// Verifies `wasm_bytes` against `expected_digest` (when provided), looks up
    /// the compiled module by `(artifact_digest, abi_version)`, or compiles and
    /// caches it once via the underlying [`WasmCapabilityBackend`].
    pub fn get_or_compile(
        &self,
        wasm_bytes: &[u8],
        expected_digest: Option<&str>,
        abi_version: u32,
    ) -> Result<Arc<dyn CompiledWasmCapabilityModule>, String> {
        if abi_version != 1 {
            return Err(format!(
                "CAP_ABI_MISMATCH: unsupported capability ABI version {abi_version}"
            ));
        }
        let actual_digest = sha256_hex(wasm_bytes);
        if let Some(expected) = expected_digest.map(str::trim).filter(|s| !s.is_empty()) {
            let expected_lower = expected.to_ascii_lowercase();
            if !is_valid_sha256_hex(&expected_lower) || actual_digest != expected_lower {
                return Err(format!(
                    "CAP_DIGEST_MISMATCH: artifact digest ({actual_digest}) conflicts with expected pin ({expected_lower})"
                ));
            }
        }

        let key = WasmCapabilityModuleKey {
            artifact_digest: actual_digest.clone(),
            abi_version,
        };
        if let Ok(guard) = self.modules.read()
            && let Some(cached) = guard.get(&key)
        {
            self.hits.fetch_add(1, Ordering::Relaxed);
            return Ok(Arc::clone(cached));
        }

        let compiled = self.backend.compile_module(wasm_bytes, &actual_digest)?;
        if compiled.abi_version() != abi_version {
            return Err(format!(
                "CAP_ABI_MISMATCH: compiled module reported ABI version {} (expected {abi_version})",
                compiled.abi_version()
            ));
        }
        if !compiled
            .artifact_digest()
            .eq_ignore_ascii_case(&actual_digest)
        {
            return Err(format!(
                "CAP_DIGEST_MISMATCH: compiled module digest ({}) differs from verified bytes ({actual_digest})",
                compiled.artifact_digest()
            ));
        }

        let mut guard = self
            .modules
            .write()
            .map_err(|_| "module cache lock poisoned".to_owned())?;
        if let Some(existing) = guard.get(&key) {
            self.hits.fetch_add(1, Ordering::Relaxed);
            return Ok(Arc::clone(existing));
        }
        guard.insert(key, Arc::clone(&compiled));
        self.misses.fetch_add(1, Ordering::Relaxed);
        Ok(compiled)
    }

    /// Returns total cache hits recorded across requests.
    pub fn cache_hits(&self) -> usize {
        self.hits.load(Ordering::Relaxed)
    }

    /// Returns total cache misses (backend compilations) recorded.
    pub fn cache_misses(&self) -> usize {
        self.misses.load(Ordering::Relaxed)
    }

    /// Returns the number of distinct compiled modules currently cached.
    pub fn cached_count(&self) -> usize {
        self.modules.read().map(|g| g.len()).unwrap_or(0)
    }
}

/// [`WasmCapabilityFactory`] backed by a cached immutable
/// [`CompiledWasmCapabilityModule`].
#[derive(Clone)]
pub struct CachedWasmCapabilityFactory {
    module: Arc<dyn CompiledWasmCapabilityModule>,
    plan_json: Vec<u8>,
    op_ids: BTreeMap<String, u32>,
    default_op_id: Option<u32>,
}

impl fmt::Debug for CachedWasmCapabilityFactory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CachedWasmCapabilityFactory")
            .field("artifact_digest", &self.module.artifact_digest())
            .field("abi_version", &self.module.abi_version())
            .field("op_ids", &self.op_ids)
            .field("default_op_id", &self.default_op_id)
            .finish()
    }
}

impl CachedWasmCapabilityFactory {
    /// Wraps a cached compiled module with its declarative plan bytes.
    pub fn new(
        module: Arc<dyn CompiledWasmCapabilityModule>,
        plan_json: impl Into<Vec<u8>>,
    ) -> Self {
        Self {
            module,
            plan_json: plan_json.into(),
            op_ids: BTreeMap::new(),
            default_op_id: None,
        }
    }

    /// Maps an operation name to its numeric capability `op_id`.
    pub fn with_op_id(mut self, operation: impl Into<String>, op_id: u32) -> Self {
        self.op_ids.insert(operation.into(), op_id);
        self
    }

    /// Sets a fallback `op_id` when an operation name is not explicitly mapped.
    pub fn with_default_op_id(mut self, op_id: u32) -> Self {
        self.default_op_id = Some(op_id);
        self
    }
}

impl WasmCapabilityFactory for CachedWasmCapabilityFactory {
    fn source_digest(&self) -> Option<&str> {
        Some(self.module.artifact_digest())
    }

    fn allowed_imports(&self) -> Option<&[String]> {
        Some(self.module.required_imports())
    }

    fn plan_json(&self) -> &[u8] {
        &self.plan_json
    }

    fn op_id_for(&self, operation: &str) -> Option<u32> {
        self.op_ids.get(operation).copied().or(self.default_op_id)
    }

    fn instantiate(&self) -> Result<Box<dyn WasmCapabilityInstance>, String> {
        self.module.instantiate()
    }
}

// ============================================================================
// SSR Capability Registry
// ============================================================================

/// Authoritative contract-correspondence key for registering a `trusted_host`
/// capability against an exact admitted `(binding, export_id, binding_digest)`
/// tuple (and optional `plan_digest`).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TrustedContractKey {
    /// Approved capability binding name from `manifest.json`.
    pub binding: String,
    /// Approved export identifier from `manifest.json`.
    pub export_id: String,
    /// Authoritative `binding_digest` pin from `manifest.capabilities.approved`.
    pub binding_digest: String,
    /// Optional authoritative `plan_digest` pin from `manifest.routes`.
    pub plan_digest: Option<String>,
}

impl TrustedContractKey {
    /// Creates a contract key matching `(binding, export_id, binding_digest)` for
    /// any approved plan digest.
    pub fn new(
        binding: impl Into<String>,
        export_id: impl Into<String>,
        binding_digest: impl Into<String>,
    ) -> Self {
        Self {
            binding: binding.into(),
            export_id: export_id.into(),
            binding_digest: binding_digest.into().to_ascii_lowercase(),
            plan_digest: None,
        }
    }

    /// Tightens this contract key to require an exact `plan_digest` match.
    pub fn with_plan_digest(mut self, plan_digest: impl Into<String>) -> Self {
        self.plan_digest = Some(plan_digest.into().to_ascii_lowercase());
        self
    }
}

/// `Clone`/`Arc`-friendly registry of host-supplied `trusted_host` and
/// `confined_wasm` SSR capabilities, supporting explicit contract-correspondence
/// keys (`(binding, export_id, binding_digest, optional plan_digest)`) as well
/// as legacy `binding` / `operation` lookup.
#[derive(Clone, Default)]
pub struct SsrCapabilityRegistry {
    trusted_contracts: BTreeMap<TrustedContractKey, Arc<dyn SsrTrustedCapability>>,
    trusted: BTreeMap<String, Arc<dyn SsrTrustedCapability>>,
    wasm: BTreeMap<String, Arc<dyn WasmCapabilityFactory>>,
}

impl fmt::Debug for SsrCapabilityRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SsrCapabilityRegistry")
            .field(
                "trusted_contract_keys",
                &self.trusted_contracts.keys().collect::<Vec<_>>(),
            )
            .field("trusted_keys", &self.trusted.keys().collect::<Vec<_>>())
            .field("wasm_keys", &self.wasm.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl SsrCapabilityRegistry {
    /// Creates an empty capability registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns `true` when no trusted or WASM capabilities are registered.
    pub fn is_empty(&self) -> bool {
        self.trusted_contracts.is_empty() && self.trusted.is_empty() && self.wasm.is_empty()
    }

    /// Registers a `trusted_host` capability bound to an exact admitted
    /// `(binding, export_id, binding_digest)` tuple so arbitrary operations with
    /// a colliding name cannot hijack this registration.
    pub fn register_trusted_contract(
        mut self,
        binding: impl Into<String>,
        export_id: impl Into<String>,
        binding_digest: impl Into<String>,
        cap: Arc<dyn SsrTrustedCapability>,
    ) -> Self {
        let key = TrustedContractKey::new(binding, export_id, binding_digest);
        self.trusted_contracts.insert(key, cap);
        self
    }

    /// Registers a `trusted_host` capability under a full [`TrustedContractKey`]
    /// (including optional `plan_digest` pinning).
    pub fn register_trusted_contract_key(
        mut self,
        mut key: TrustedContractKey,
        cap: Arc<dyn SsrTrustedCapability>,
    ) -> Self {
        key.binding_digest = key.binding_digest.to_ascii_lowercase();
        key.plan_digest = key.plan_digest.map(|d| d.to_ascii_lowercase());
        self.trusted_contracts.insert(key, cap);
        self
    }

    /// Convenience builder registering a closure under an exact admitted
    /// `(binding, export_id, binding_digest)` tuple.
    pub fn register_trusted_contract_fn<F>(
        self,
        binding: impl Into<String>,
        export_id: impl Into<String>,
        binding_digest: impl Into<String>,
        handler: F,
    ) -> Self
    where
        F: Fn(&mut SsrTrustedContext<'_>) -> SsrQueryOutcome + Send + Sync + 'static,
    {
        self.register_trusted_contract(
            binding,
            export_id,
            binding_digest,
            Arc::new(ClosureTrustedCapability::new(handler)),
        )
    }

    /// Registers a `trusted_host` capability under `binding_or_op`.
    pub fn register_trusted<C>(mut self, binding_or_op: impl Into<String>, cap: C) -> Self
    where
        C: SsrTrustedCapability + 'static,
    {
        self.trusted.insert(binding_or_op.into(), Arc::new(cap));
        self
    }

    /// Registers an already-`Arc`-wrapped `trusted_host` capability under `binding_or_op`.
    pub fn register_trusted_arc(
        mut self,
        binding_or_op: impl Into<String>,
        cap: Arc<dyn SsrTrustedCapability>,
    ) -> Self {
        self.trusted.insert(binding_or_op.into(), cap);
        self
    }

    /// Convenience builder registering a closure as a `trusted_host` capability.
    pub fn register_trusted_fn<F>(self, binding_or_op: impl Into<String>, handler: F) -> Self
    where
        F: Fn(&mut SsrTrustedContext<'_>) -> SsrQueryOutcome + Send + Sync + 'static,
    {
        self.register_trusted(binding_or_op, ClosureTrustedCapability::new(handler))
    }

    /// Registers a `confined_wasm` capability factory under `binding_or_op`.
    pub fn register_wasm<F>(mut self, binding_or_op: impl Into<String>, factory: F) -> Self
    where
        F: WasmCapabilityFactory + 'static,
    {
        self.wasm.insert(binding_or_op.into(), Arc::new(factory));
        self
    }

    /// Registers an already-`Arc`-wrapped `confined_wasm` factory under `binding_or_op`.
    pub fn register_wasm_arc(
        mut self,
        binding_or_op: impl Into<String>,
        factory: Arc<dyn WasmCapabilityFactory>,
    ) -> Self {
        self.wasm.insert(binding_or_op.into(), factory);
        self
    }

    /// Looks up a registered `trusted_host` capability checking exact
    /// contract-correspondence `(binding, export_id, binding_digest, plan_digest)`
    /// FIRST, then `(binding, export_id, binding_digest)`, and finally falling
    /// back to legacy `binding` / `operation` registration.
    pub fn lookup_trusted_for_contract(
        &self,
        approved: Option<&CapabilityBindingEntry>,
        route: &RouteRule,
        operation: &str,
    ) -> Option<Arc<dyn SsrTrustedCapability>> {
        if let Some(cap_entry) = approved
            && let Some(export_id) = route.export.as_deref().filter(|s| !s.is_empty())
            && let Some(binding_digest) = cap_entry
                .binding_digest
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            let norm_digest = binding_digest.to_ascii_lowercase();
            if let Some(plan_digest) = route
                .plan_digest
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let exact_plan_key = TrustedContractKey {
                    binding: cap_entry.binding.clone(),
                    export_id: export_id.to_owned(),
                    binding_digest: norm_digest.clone(),
                    plan_digest: Some(plan_digest.to_ascii_lowercase()),
                };
                if let Some(cap) = self.trusted_contracts.get(&exact_plan_key) {
                    return Some(Arc::clone(cap));
                }
            }
            let contract_key = TrustedContractKey {
                binding: cap_entry.binding.clone(),
                export_id: export_id.to_owned(),
                binding_digest: norm_digest,
                plan_digest: None,
            };
            if let Some(cap) = self.trusted_contracts.get(&contract_key) {
                return Some(Arc::clone(cap));
            }
        }

        let binding = approved
            .map(|c| c.binding.as_str())
            .filter(|s| !s.is_empty())
            .or_else(|| (!route.binding.is_empty()).then_some(route.binding.as_str()));
        self.lookup_trusted(binding, operation)
    }

    /// Looks up a registered `trusted_host` capability by `binding` first,
    /// falling back to `operation`.
    pub fn lookup_trusted(
        &self,
        binding: Option<&str>,
        operation: &str,
    ) -> Option<Arc<dyn SsrTrustedCapability>> {
        if let Some(b) = binding.filter(|s| !s.is_empty())
            && let Some(cap) = self.trusted.get(b)
        {
            return Some(Arc::clone(cap));
        }
        self.trusted.get(operation).map(Arc::clone)
    }

    /// Looks up a registered `confined_wasm` factory by `binding` first,
    /// falling back to `operation`.
    pub fn lookup_wasm(
        &self,
        binding: Option<&str>,
        operation: &str,
    ) -> Option<Arc<dyn WasmCapabilityFactory>> {
        if let Some(b) = binding.filter(|s| !s.is_empty())
            && let Some(factory) = self.wasm.get(b)
        {
            return Some(Arc::clone(factory));
        }
        self.wasm.get(operation).map(Arc::clone)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fetch_broker_wasm::wire::{CHANNEL_HEADER, CHANNEL_QUERY};
    use gateway_capability_wasm::engine::{
        STATUS_COMPLETE_ERR, STATUS_COMPLETE_OK, STATUS_NEED_TRANSPORT, STATUS_OK,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};
    use wodget::wasm::{NeutralResponseCompletion, QueryParamSpec, WireGrant, WirePlan};

    fn sample_neutral_route() -> RouteRule {
        RouteRule {
            slot: 0,
            binding: "items_cap".to_owned(),
            export: Some("list_items".to_owned()),
            transport: Some("neutral".to_owned()),
            destination: Some("https://api.example.test".to_owned()),
            origin: Some("https://api.example.test".to_owned()),
            local_only: false,
            plan_digest: Some("abc".to_owned()),
            path: "/v1/items/{id}".to_owned(),
            method: "GET".to_owned(),
            method_code: METHOD_GET,
            kind: "query".to_owned(),
            ndjson: false,
            operations: vec!["load_item".to_owned()],
            request_bytes: 1024,
            response_bytes: 4096,
            max_response_headers: Some(32),
            query_params: vec![
                QueryParamSpec {
                    name: "q".to_owned(),
                    required: true,
                    max_bytes: 64,
                },
                QueryParamSpec {
                    name: "cursor".to_owned(),
                    required: false,
                    max_bytes: 64,
                },
            ],
            deadline_ms: Some(500),
            stream_limits: None,
            neutral_responses: vec![
                NeutralResponseRule {
                    status: 200,
                    body_sha256: None,
                    headers: BTreeMap::from([(
                        "content-type".to_owned(),
                        "application/json".to_owned(),
                    )]),
                    verdict: "applied".to_owned(),
                    completion: NeutralResponseCompletion {
                        tag: "ok".to_owned(),
                        variant: Some("Found".to_owned()),
                        code: None,
                    },
                },
                NeutralResponseRule {
                    status: 404,
                    body_sha256: None,
                    headers: BTreeMap::new(),
                    verdict: "not_applied".to_owned(),
                    completion: NeutralResponseCompletion {
                        tag: "failed".to_owned(),
                        variant: None,
                        code: Some("not_found".to_owned()),
                    },
                },
                NeutralResponseRule {
                    status: 503,
                    body_sha256: None,
                    headers: BTreeMap::new(),
                    verdict: "indeterminate".to_owned(),
                    completion: NeutralResponseCompletion {
                        tag: "failed".to_owned(),
                        variant: None,
                        code: Some("unavailable".to_owned()),
                    },
                },
            ],
            credential_headers: BTreeMap::new(),
            grant: WireGrant {
                actor: 1,
                capability: 0,
                binding: 0,
                export: 0,
                plan: 0,
                kind: 0,
            },
            plan: WirePlan {
                origin: 2,
                method: METHOD_GET,
                credentials: 0,
                request_bytes: 1024,
                fields: Vec::new(),
            },
            wire_plan: None,
        }
    }

    #[test]
    fn measure_response_headers_skips_set_cookie_and_enforces_limits() {
        let mut route = sample_neutral_route();
        route.max_response_headers = Some(2);
        let headers = vec![
            (
                "Set-Cookie".to_owned(),
                "sid=super-long-ignored-cookie".to_owned(),
            ),
            ("Content-Type".to_owned(), "application/json".to_owned()),
            ("X-Req-Id".to_owned(), "42".to_owned()),
        ];
        // "content-type"(12) + "application/json"(16) + "x-req-id"(8) + "42"(2) = 38 bytes
        let rem = measure_response_headers(&headers, &route, Some(100)).expect("within budget");
        assert_eq!(rem, Some(62));

        // Exceeds header byte limit
        let err = measure_response_headers(&headers, &route, Some(30)).unwrap_err();
        assert!(err.contains("RESPONSE_BUDGET_EXCEEDED"));

        // Exceeds header count limit (3 non-set-cookie headers > 2)
        let mut too_many = headers.clone();
        too_many.push(("X-Extra".to_owned(), "1".to_owned()));
        let err = measure_response_headers(&too_many, &route, Some(1000)).unwrap_err();
        assert!(err.contains("header count"));

        // Wire routes bypass header accounting completely
        let mut wire_route = sample_neutral_route();
        wire_route.transport = Some("wire".to_owned());
        wire_route.max_response_headers = Some(0);
        assert_eq!(
            measure_response_headers(&too_many, &wire_route, Some(512)).expect("wire bypass"),
            Some(512)
        );
    }

    #[test]
    fn neutral_headers_match_joins_duplicates_and_requires_exact_equality() {
        let resp_headers = vec![
            ("X-Tag".to_owned(), " alpha ".to_owned()),
            ("x-tag".to_owned(), "\tbeta".to_owned()),
            ("Content-Type".to_owned(), "application/json".to_owned()),
        ];
        let rule_ok = BTreeMap::from([
            ("x-tag".to_owned(), "alpha, beta".to_owned()),
            ("CONTENT-TYPE".to_owned(), "application/json".to_owned()),
        ]);
        assert!(neutral_headers_match(&rule_ok, &resp_headers));

        let rule_prefix = BTreeMap::from([("content-type".to_owned(), "application".to_owned())]);
        assert!(!neutral_headers_match(&rule_prefix, &resp_headers));
    }

    #[test]
    fn evaluate_neutral_response_enforces_status_hash_headers_verdict_and_completion() {
        let mut route = sample_neutral_route();
        let body = br#"{"tag":"Found","value":1}"#.to_vec();
        let resp = SsrHttpResponse {
            status: 200,
            headers: vec![("Content-Type".to_owned(), "application/json".to_owned())],
            body: body.clone(),
        };

        // Matching ok + variant
        let ok_res = evaluate_neutral_response(
            &route,
            &resp,
            Some("ok"),
            Some(r#"{"tag":"Found","value":1}"#),
        );
        assert!(matches!(ok_res, NeutralEvalResult::Matched(r) if r.status == 200));

        // Wrong variant -> protocol error
        let bad_var = evaluate_neutral_response(
            &route,
            &resp,
            Some("ok"),
            Some(r#"{"tag":"Other","value":1}"#),
        );
        assert!(matches!(
            bad_var,
            NeutralEvalResult::ProtocolError {
                matched_count: 1,
                ..
            }
        ));

        // 404 failed exact code match
        let resp_404 = SsrHttpResponse {
            status: 404,
            headers: Vec::new(),
            body: Vec::new(),
        };
        assert!(matches!(
            evaluate_neutral_response(&route, &resp_404, Some("failed"), Some("not_found")),
            NeutralEvalResult::Matched(r) if r.verdict == "not_applied"
        ));
        assert!(matches!(
            evaluate_neutral_response(&route, &resp_404, Some("failed"), Some("forbidden")),
            NeutralEvalResult::ProtocolError { .. }
        ));

        // 503 indeterminate -> Indeterminate
        let resp_503 = SsrHttpResponse {
            status: 503,
            headers: Vec::new(),
            body: Vec::new(),
        };
        assert!(matches!(
            evaluate_neutral_response(&route, &resp_503, None, None),
            NeutralEvalResult::Indeterminate { .. }
        ));

        // 0 matches -> ProtocolError
        let resp_500 = SsrHttpResponse {
            status: 500,
            headers: Vec::new(),
            body: Vec::new(),
        };
        assert!(matches!(
            evaluate_neutral_response(&route, &resp_500, None, None),
            NeutralEvalResult::ProtocolError {
                matched_count: 0,
                ..
            }
        ));

        // body_sha256 verification
        let expected_hash = sha256_hex(&body);
        route.neutral_responses[0].body_sha256 = Some(expected_hash.to_ascii_uppercase());
        assert!(matches!(
            evaluate_neutral_response(&route, &resp, Some("ok"), Some(r#"{"tag":"Found"}"#)),
            NeutralEvalResult::Matched(_)
        ));
        let tampered = SsrHttpResponse {
            body: b"{}".to_vec(),
            ..resp.clone()
        };
        assert!(matches!(
            evaluate_neutral_response(&route, &tampered, None, None),
            NeutralEvalResult::ProtocolError {
                matched_count: 0,
                ..
            }
        ));

        // Ambiguous (>1) matches -> ProtocolError
        route.neutral_responses[0].body_sha256 = None;
        let dup = route.neutral_responses[0].clone();
        route.neutral_responses.push(dup);
        assert!(matches!(
            evaluate_neutral_response(&route, &resp, None, None),
            NeutralEvalResult::ProtocolError {
                matched_count: 2,
                ..
            }
        ));
    }

    #[test]
    fn check_request_byte_budget_enforces_wire_neutral_and_complete_profile() {
        let mut route = sample_neutral_route();
        route.request_bytes = 64;
        assert!(
            check_request_byte_budget("https://api.example.test/a", &[], b"1234", &route).is_ok()
        );
        assert!(
            check_request_byte_budget(
                "https://api.example.test/a",
                &[("x-pad".to_owned(), "x".repeat(40))],
                b"1234",
                &route,
            )
            .is_err()
        );

        // Complete-profile neutral (request_bytes == 0): body/headers unbounded, URL still capped at 65536
        route.request_bytes = 0;
        let big_body = vec![b'a'; 100_000];
        assert!(
            check_request_byte_budget("https://api.example.test/a", &[], &big_body, &route).is_ok()
        );
        let huge_url = format!(
            "https://api.example.test/{}",
            "a".repeat(NEUTRAL_MAX_TRANSPORT_URL_BYTES)
        );
        assert!(check_request_byte_budget(&huge_url, &[], &[], &route).is_err());

        // Wire route caps relative URL at 8192
        let mut wire = sample_neutral_route();
        wire.transport = Some("wire".to_owned());
        wire.request_bytes = 20_000;
        let long_wire_url = format!(
            "https://api.example.test/{}",
            "a".repeat(WIRE_MAX_ROUTE_URL_BYTES)
        );
        assert!(check_request_byte_budget(&long_wire_url, &[], &[], &wire).is_err());
    }

    #[test]
    fn decode_strict_cap_failure_rejects_malformed_and_parses_valid() {
        assert!(decode_strict_cap_failure(b"").is_err());
        assert!(decode_strict_cap_failure(b"not-json").is_err());
        assert!(decode_strict_cap_failure(b"[]").is_err());
        assert!(decode_strict_cap_failure(b"{\"code\":\"\"}").is_err());
        assert!(decode_strict_cap_failure(b"{\"code\":42}").is_err());

        assert_eq!(
            decode_strict_cap_failure(br#"{"code":"not_found","message":"missing"}"#).unwrap(),
            ("not_found".to_owned(), "missing".to_owned())
        );
        assert_eq!(
            decode_strict_cap_failure(br#"{"code":"denied"}"#).unwrap(),
            ("denied".to_owned(), String::new())
        );
    }

    #[test]
    fn build_canonical_cap_request_binds_fields_and_validates_origin_and_local_only() {
        let route = sample_neutral_route();
        let origins = BTreeMap::from([("https://api.example.test".to_owned(), 2usize)]);
        let cap_req = NormalizedCapRequest {
            origin_id: 2,
            origin: Some("https://api.example.test".to_owned()),
            method: METHOD_GET,
            credentials: 0,
            path_segments: vec!["v1".to_owned(), "items".to_owned(), "42".to_owned()],
            query_pairs: vec![
                ("q".to_owned(), Some("hello world".to_owned())),
                ("cursor".to_owned(), None),
            ],
            header_pairs: vec![("Accept".to_owned(), "application/json".to_owned())],
            has_body: false,
            body_bytes: Vec::new(),
        };
        let host = SsrHostContext::new().with_forward_header("authorization", "Bearer secret");

        let built = build_canonical_cap_request(7, &cap_req, &route, &origins, Some(&host))
            .expect("valid canonical cap request");
        assert_eq!(built.wire_req.origin, 2);
        assert_eq!(
            built.query_req.url,
            "https://api.example.test/v1/items/42?q=hello+world"
        );
        // Third-party origin MUST NOT receive host forward_headers!
        assert!(!built.query_req.headers.contains_key("authorization"));
        assert_eq!(
            built.query_req.headers.get("accept").map(String::as_str),
            Some("application/json")
        );
        // Check 3 path + 4 query (2 pairs) + 2 header = 9 broker fields
        assert_eq!(built.wire_req.fields.len(), 9);
        assert_eq!(built.wire_req.fields[3].channel, CHANNEL_QUERY);
        assert_eq!(built.wire_req.fields[6].value, b"-");
        assert_eq!(built.wire_req.fields[7].channel, CHANNEL_HEADER);
        assert_eq!(built.wire_req.fields[7].value, b"accept");

        // Missing required query param -> protocol error
        let mut missing_req = cap_req.clone();
        missing_req.query_pairs[0].1 = None;
        let err = build_canonical_cap_request(7, &missing_req, &route, &origins, None).unwrap_err();
        assert_eq!(err.code, "protocol");

        // Path traversal -> denied
        let mut bad_path = cap_req.clone();
        bad_path.path_segments[2] = "..".to_owned();
        let err = build_canonical_cap_request(7, &bad_path, &route, &origins, None).unwrap_err();
        assert_eq!(err.code, "denied");

        // local_only -> denied
        let mut local_route = route.clone();
        local_route.local_only = true;
        let err =
            build_canonical_cap_request(7, &cap_req, &local_route, &origins, None).unwrap_err();
        assert_eq!(err.code, "denied");
    }

    #[test]
    fn build_canonical_fetch_request_validates_urls_and_forwards_same_origin_headers() {
        let mut same_origin_route = sample_neutral_route();
        same_origin_route.origin = None;
        same_origin_route.destination = None;
        let origins = BTreeMap::new();
        let host = SsrHostContext::new().with_forward_header("cookie", "sid=123");

        let req = SsrMediatedFetchRequest::get("/v1/items/7?q=ok");
        let built =
            build_canonical_fetch_request(1, &req, &same_origin_route, &origins, Some(&host))
                .expect("valid same-origin fetch");
        assert_eq!(built.wire_req.origin, ORIGIN_SAME);
        assert_eq!(built.query_req.url, "/v1/items/7?q=ok");
        assert_eq!(
            built.query_req.headers.get("cookie").map(String::as_str),
            Some("sid=123")
        );
        // Host forward_headers must NOT pollute broker wire_req.fields
        assert!(
            !built
                .wire_req
                .fields
                .iter()
                .any(|f| f.channel == CHANNEL_HEADER)
        );

        // Cross-origin absolute URL rejected on same-origin route
        let evil = SsrMediatedFetchRequest::get("https://evil.example/v1/items/7");
        assert!(
            build_canonical_fetch_request(1, &evil, &same_origin_route, &origins, None).is_err()
        );

        // Traversal, scheme-relative, and non-http protocols rejected
        for bad_url in [
            "//evil.example/a",
            "javascript:alert(1)",
            "/v1/../secret",
            "/v1/%2e%2e/secret",
            "/v1/bad\\path",
            "",
        ] {
            let bad = SsrMediatedFetchRequest::get(bad_url);
            assert!(
                build_canonical_fetch_request(1, &bad, &same_origin_route, &origins, None).is_err(),
                "expected rejection for {bad_url:?}"
            );
        }
    }

    #[test]
    fn validate_wasm_cap_pins_fails_closed_on_missing_or_widened_pins() {
        let plan_json = r#"{"version":1,"ops":[{"op_id":0,"kind":"local","local_mode":"echo"}]}"#;
        let digest = sha256_hex(b"mock-wasm-bytes");
        let approved = CapabilityBindingEntry {
            binding: "gw".to_owned(),
            operations: vec!["echo".to_owned()],
            actors: vec!["Main".to_owned()],
            trust: "confined_wasm".to_owned(),
            transport: "neutral".to_owned(),
            source_digest: Some(digest.clone()),
            binding_digest: None,
            allowed_imports: vec!["wasi_snapshot_preview1.fd_write".to_owned()],
        };

        // Missing factory digest fails closed
        let fac_no_digest = InProcessGatewayCapability::from_plan_json(plan_json).unwrap();
        assert!(validate_wasm_cap_pins(&approved, &fac_no_digest).is_err());

        // Matching digest + subset import (using ':' separator) passes
        let fac_ok = InProcessGatewayCapability::from_plan_json(plan_json)
            .unwrap()
            .with_source_digest(digest.to_ascii_uppercase())
            .with_allowed_imports(["wasi_snapshot_preview1:fd_write"]);
        assert!(validate_wasm_cap_pins(&approved, &fac_ok).is_ok());

        // Widening imports fails closed
        let fac_wide = InProcessGatewayCapability::from_plan_json(plan_json)
            .unwrap()
            .with_source_digest(digest.clone())
            .with_allowed_imports(["wasi_snapshot_preview1.fd_write", "env.fetch"]);
        let err = validate_wasm_cap_pins(&approved, &fac_wide).unwrap_err();
        assert!(err.contains("CAP_FORBIDDEN_IMPORT"));

        // Missing manifest digest on confined_wasm fails closed
        let mut missing_manifest_digest = approved.clone();
        missing_manifest_digest.source_digest = None;
        let err = validate_wasm_cap_pins(&missing_manifest_digest, &fac_ok).unwrap_err();
        assert!(err.contains("CAP_DIGEST_MISMATCH"));

        // Empty manifest allowed_imports means ZERO allowed imports (not default WASI)
        let mut zero_imports_approved = approved.clone();
        zero_imports_approved.allowed_imports.clear();
        assert!(validate_wasm_cap_pins(&zero_imports_approved, &fac_ok).is_err());
        let fac_zero = InProcessGatewayCapability::from_plan_json(plan_json)
            .unwrap()
            .with_source_digest(digest);
        assert!(validate_wasm_cap_pins(&zero_imports_approved, &fac_zero).is_ok());
    }

    #[test]
    fn in_process_gateway_capability_runs_http_and_local_ops_and_guard_disposes() {
        let plan_json = r#"{
            "version": 1,
            "ops": [
                {
                    "op_id": 10,
                    "operation": "load_item",
                    "kind": "http",
                    "origin_id": 1,
                    "method": "GET",
                    "path_template": "/api/items/:id",
                    "response_unwrap": "data"
                },
                {
                    "op_id": 11,
                    "operation": "local_echo",
                    "kind": "local",
                    "local_mode": "echo"
                }
            ]
        }"#;
        let factory = InProcessGatewayCapability::from_plan_json(plan_json).unwrap();
        assert_eq!(factory.op_id_for("load_item"), Some(10));
        assert_eq!(factory.op_id_for("local_echo"), Some(11));
        assert_eq!(factory.op_id_for("unknown"), None);

        let mut inst = WasmCapGuard::new(factory.instantiate().unwrap());
        assert_eq!(inst.abi_version(), 1);
        assert_eq!(inst.init_plan(factory.plan_json()), STATUS_OK);

        // Local op completes synchronously
        assert_eq!(inst.start(11, br#"{"x":1}"#), STATUS_COMPLETE_OK);
        assert_eq!(inst.output(), br#"{"x":1}"#);

        // HTTP op requests transport then projects response
        assert_eq!(inst.start(10, br#"{"id":"42"}"#), STATUS_NEED_TRANSPORT);
        let norm = NormalizedCapRequest::from_json_bytes(inst.output()).unwrap();
        assert_eq!(norm.path_segments, vec!["api", "items", "42"]);
        assert_eq!(
            inst.on_response(200, br#"{"data":{"name":"widget"}}"#),
            STATUS_COMPLETE_OK
        );
        assert_eq!(inst.output(), br#"{"name":"widget"}"#);

        // HTTP 404 yields strict failure payload
        assert_eq!(inst.start(10, br#"{"id":"99"}"#), STATUS_NEED_TRANSPORT);
        assert_eq!(inst.on_response(404, b""), STATUS_COMPLETE_ERR);
        let (code, _) = decode_strict_cap_failure(inst.output()).unwrap();
        assert_eq!(code, "not_found");

        // Verify WasmCapGuard invokes dispose() on Drop
        struct CountingCap {
            disposed: Arc<AtomicUsize>,
        }
        impl WasmCapabilityInstance for CountingCap {
            fn abi_version(&mut self) -> u32 {
                1
            }
            fn init_plan(&mut self, _: &[u8]) -> i32 {
                0
            }
            fn start(&mut self, _: u32, _: &[u8]) -> i32 {
                2
            }
            fn on_response(&mut self, _: u32, _: &[u8]) -> i32 {
                2
            }
            fn output(&self) -> &[u8] {
                b"{}"
            }
            fn dispose(&mut self) -> i32 {
                self.disposed.fetch_add(1, Ordering::SeqCst);
                0
            }
        }
        let disposed = Arc::new(AtomicUsize::new(0));
        {
            let _guard = WasmCapGuard::new(Box::new(CountingCap {
                disposed: Arc::clone(&disposed),
            }));
        }
        assert_eq!(disposed.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn registry_looks_up_by_binding_then_operation() {
        let plan_json = r#"{"version":1,"ops":[{"op_id":0,"kind":"local","local_mode":"echo"}]}"#;
        let reg = SsrCapabilityRegistry::new()
            .register_trusted_fn("trusted_bind", |ctx| {
                SsrQueryOutcome::OkJson(format!("{{\"op\":\"{}\"}}", ctx.operation))
            })
            .register_wasm(
                "wasm_op",
                InProcessGatewayCapability::from_plan_json(plan_json).unwrap(),
            );

        assert!(
            reg.lookup_trusted(Some("trusted_bind"), "other_op")
                .is_some()
        );
        assert!(reg.lookup_trusted(None, "trusted_bind").is_some());
        assert!(reg.lookup_trusted(Some("missing"), "missing").is_none());
        assert!(reg.lookup_wasm(Some("other_bind"), "wasm_op").is_some());
        assert!(reg.lookup_wasm(Some("missing"), "missing").is_none());
    }

    #[test]
    fn validate_wasm_cap_pins_requires_strict_64_hex_sha256() {
        let plan_json = r#"{"version":1,"ops":[{"op_id":0,"kind":"local","local_mode":"echo"}]}"#;
        let bad_short = "not-a-sha256";
        let bad_non_hex = "z".repeat(64);
        for bad in [bad_short, bad_non_hex.as_str()] {
            let approved = CapabilityBindingEntry {
                binding: "gw".to_owned(),
                operations: vec!["echo".to_owned()],
                actors: vec!["Main".to_owned()],
                trust: "confined_wasm".to_owned(),
                transport: "neutral".to_owned(),
                source_digest: Some(bad.to_owned()),
                binding_digest: None,
                allowed_imports: Vec::new(),
            };
            let factory = InProcessGatewayCapability::from_plan_json(plan_json)
                .unwrap()
                .with_source_digest(bad);
            let err = validate_wasm_cap_pins(&approved, &factory).unwrap_err();
            assert!(
                err.contains("CAP_DIGEST_MISMATCH"),
                "expected CAP_DIGEST_MISMATCH for {bad:?}, got {err}"
            );
        }
    }

    #[test]
    fn build_canonical_fetch_request_percent_encodes_spaces_and_unsafe_path_chars() {
        let mut same_origin_route = sample_neutral_route();
        same_origin_route.origin = None;
        same_origin_route.destination = None;
        let origins = BTreeMap::new();

        // WHATWG URL path percent-encode set: spaces and `{`/`}` encoded
        let req = SsrMediatedFetchRequest::get("/v1/items/1 HTTP 1.1/{x}?q=ok");
        let built = build_canonical_fetch_request(1, &req, &same_origin_route, &origins, None)
            .expect("valid fetch request");
        assert_eq!(built.query_req.path, "/v1/items/1%20HTTP%201.1/%7Bx%7D");
        assert_eq!(built.query_req.url, "/v1/items/1%20HTTP%201.1/%7Bx%7D?q=ok");

        // RFC 3986 path characters (`:`, `@`, `+`, `,`, `;`, `=`, `&`, `$`) preserved verbatim
        let colon_req = SsrMediatedFetchRequest::get("/v1/items/42:archive");
        let colon_built =
            build_canonical_fetch_request(2, &colon_req, &same_origin_route, &origins, None)
                .expect("colon path segment allowed");
        assert_eq!(colon_built.query_req.path, "/v1/items/42:archive");
        assert_eq!(colon_built.query_req.url, "/v1/items/42:archive");
        assert_eq!(colon_built.wire_req.fields[2].value, b"42:archive");

        let email_req = SsrMediatedFetchRequest::get("/v1/users/alice@example.test/a+b,c;d=e&f$g");
        let email_built =
            build_canonical_fetch_request(3, &email_req, &same_origin_route, &origins, None)
                .expect("RFC 3986 path chars allowed");
        assert_eq!(
            email_built.query_req.path,
            "/v1/users/alice@example.test/a+b,c;d=e&f$g"
        );
        assert_eq!(email_built.wire_req.fields[2].value, b"alice@example.test");

        // Literal `%` in path segments is rejected directly (matches broker CHANNEL_PATH)
        for pct_url in ["/v1/items/hello%20world", "/v1/items/100%"] {
            let pct_req = SsrMediatedFetchRequest::get(pct_url);
            let err =
                build_canonical_fetch_request(4, &pct_req, &same_origin_route, &origins, None)
                    .unwrap_err();
            assert_eq!(err.code, "denied", "expected denied for {pct_url:?}");
        }
    }

    #[test]
    fn gateway_plan_single_named_op_has_no_fallback_and_rejects_duplicate_names() {
        let named_single =
            r#"{"version":1,"ops":[{"op_id":7,"operation":"list_notes","kind":"local"}]}"#;
        let fac = InProcessGatewayCapability::from_plan_json(named_single).unwrap();
        assert_eq!(fac.op_id_for("list_notes"), Some(7));
        assert_eq!(fac.op_id_for("other_op"), None);

        let unnamed_single = r#"{"version":1,"ops":[{"op_id":3,"kind":"local"}]}"#;
        let fac_unnamed = InProcessGatewayCapability::from_plan_json(unnamed_single).unwrap();
        assert_eq!(fac_unnamed.op_id_for("any_op"), Some(3));

        let dup_names = r#"{"version":1,"ops":[
            {"op_id":0,"operation":"dup_op","kind":"local"},
            {"op_id":1,"name":"dup_op","kind":"local"}
        ]}"#;
        let err = InProcessGatewayCapability::from_plan_json(dup_names).unwrap_err();
        assert!(err.contains("duplicate operation name"));
    }

    #[test]
    fn normalized_cap_request_does_not_wrap_credentials_overflow() {
        let raw = br#"{"origin_id":1,"method":0,"credentials":256,"path_segments":["a"]}"#;
        let parsed = NormalizedCapRequest::from_json_bytes(raw).unwrap();
        assert_eq!(parsed.credentials, 255);
    }

    #[test]
    fn measure_response_headers_coalesces_duplicate_headers_like_fetch() {
        let mut route = sample_neutral_route();
        route.max_response_headers = Some(1);
        // Two raw duplicate `X-Tag` headers coalesce to 1 Fetch header:
        // `"x-tag"` (5 B) + `"a, b"` (4 B) = 9 B total (ignoring `Set-Cookie`).
        let headers = vec![
            ("X-Tag".to_owned(), " a ".to_owned()),
            ("Set-Cookie".to_owned(), "sid=secret".to_owned()),
            ("x-tag".to_owned(), "\tb\t".to_owned()),
        ];
        let rem = measure_response_headers(&headers, &route, Some(15)).expect("coalesced fits");
        assert_eq!(rem, Some(6));

        // Exact boundary: 9 bytes succeeds with 0 remaining body bytes; 8 bytes fails.
        assert_eq!(
            measure_response_headers(&headers, &route, Some(9)).expect("exact 9 B fits"),
            Some(0)
        );
        let err = measure_response_headers(&headers, &route, Some(8)).unwrap_err();
        assert!(err.contains("RESPONSE_BUDGET_EXCEEDED"), "{err}");

        // A second distinct normalized header exceeds `max_response_headers = 1`.
        let two_distinct = vec![
            ("X-Tag".to_owned(), "a".to_owned()),
            ("X-Other".to_owned(), "b".to_owned()),
        ];
        let count_err = measure_response_headers(&two_distinct, &route, Some(100)).unwrap_err();
        assert!(
            count_err.contains("response header count 2 exceeded 1"),
            "{count_err}"
        );
    }

    #[test]
    fn get_response_header_excludes_set_cookie() {
        let headers = vec![
            ("Set-Cookie".to_owned(), "sid=secret".to_owned()),
            ("set-cookie".to_owned(), "other=1".to_owned()),
            ("X-Custom".to_owned(), " ok ".to_owned()),
        ];
        assert_eq!(get_response_header(&headers, "set-cookie"), None);
        assert_eq!(get_response_header(&headers, "Set-Cookie"), None);
        assert_eq!(
            get_response_header(&headers, "x-custom"),
            Some("ok".to_owned())
        );
    }
}
