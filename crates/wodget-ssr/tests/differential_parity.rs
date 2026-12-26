//! Differential parity integration suite (Sec. 6 & Sec. 17).
//!
//! Verifies identical semantic outcomes across:
//! - Core Web neutral evaluator (`wodget::providers::neutral::plans::evaluate`)
//! - SSR neutral evaluator (`wodget_ssr::evaluate_neutral_response` &
//!   `wodget_ssr::resolve_neutral_query_response`)
//! - Native Rust `SsrTrustedCapability` / `AsyncSsrTrustedCapability` executing
//!   through `stream_page` and `stream_page_async`
//! - Confined WASM declarative v2 provider (`DeclarativeHttpCapability` /
//!   `GatewayEngine` v2 with `request_envelope`, `response_envelope`,
//!   `status_variants`, and `default_variant`) both directly and via
//!   `stream_page` / `stream_page_async`
//! - Emitted browser `dom-shell.mjs` runtime parity guards
//!
//! Covers explicit status variants (`Status200`, `Status400`, `Status404`,
//! `Status409`, `Status422`), `DefaultResponse` fallback, typed error responses,
//! capacity refusal receipts (`verdict: "not_applied"` + `failed("budget"|"conflict")`),
//! `verdict: "indeterminate"` typed query completions vs mutation uncertainty,
//! malformed JSON/UTF-8/envelope responses, ambiguous/unmatched evaluator rules,
//! unsupported statuses, and exact 64-bit integer & decimal JSON lexemes.

#![forbid(unsafe_code)]

use gateway_capability_wasm::engine::{
    STATUS_COMPLETE_ERR, STATUS_COMPLETE_OK, STATUS_NEED_TRANSPORT, STATUS_OK,
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    future::Future,
    pin::Pin,
    sync::{Arc, Condvar, Mutex},
    task::{Context, Poll, Wake, Waker},
};
use wodget::{
    ast::Value as AstValue,
    boundary::{admission as boundary, model::FailureCode},
    check::Policy as WodgetPolicy,
    providers::neutral::{
        abi::{Completion, Delivery, TransportOffer, Trust},
        admission::{Inputs as NeutralInputs, Package as NeutralPackage},
        binding as neutral_binding,
        binding::Manifest as NeutralManifest,
        contract as neutral_contract,
        contract::{Contract as NeutralContract, Limits as NeutralLimits},
        plans as neutral_plans,
        plans::Verdict,
    },
    wasm::{
        NeutralResponseCompletion, NeutralResponseRule, RouteRule, ValueProfile, WasmEmitOptions,
        compile_wasm_neutral,
    },
    web::profile::Profile,
};
use wodget_ssr::{
    AsyncSsrCapabilityRegistry, AsyncSsrRequest, AsyncSsrTrustedCapability, AsyncSsrTrustedContext,
    ClosureHttpSsrTransport, DeclarativeHttpCapability, HttpCapabilityPlan, InProcessActorEngine,
    InProcessBrokerEngine, NeutralEvalResult, SsrBundle, SsrCapabilityRegistry, SsrHttpOutcome,
    SsrHttpResponse, SsrMediatedFetchRequest, SsrQueryOutcome, SsrRequest, SsrTransport,
    SyncTransportAdapter, TrustedContractKey, VecAsyncOutput, WasmCapGuard, WasmCapabilityFactory,
    decode_strict_cap_failure, evaluate_neutral_response, resolve_neutral_query_response,
    sha256_hex, stream_page, stream_page_async,
};

const PARITY_ORIGIN: &str = "https://orders-parity.example.test";

/// Minimal zero-dependency `#![forbid(unsafe_code)]` single-thread async executor.
fn block_on_std<F: Future>(fut: F) -> F::Output {
    struct CondWaker {
        ready: Mutex<bool>,
        cv: Condvar,
    }
    impl Wake for CondWaker {
        fn wake(self: Arc<Self>) {
            *self.ready.lock().unwrap() = true;
            self.cv.notify_one();
        }
        fn wake_by_ref(self: &Arc<Self>) {
            *self.ready.lock().unwrap() = true;
            self.cv.notify_one();
        }
    }

    let state = Arc::new(CondWaker {
        ready: Mutex::new(true),
        cv: Condvar::new(),
    });
    let waker = Waker::from(Arc::clone(&state));
    let mut cx = Context::from_waker(&waker);
    let mut fut = std::pin::pin!(fut);

    loop {
        *state.ready.lock().unwrap() = false;
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(out) => return out,
            Poll::Pending => {
                let mut ready = state.ready.lock().unwrap();
                while !*ready {
                    ready = state.cv.wait(ready).unwrap();
                }
            }
        }
    }
}

fn make_stub_runtime_dir(tag: &str) -> std::path::PathBuf {
    static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "wodget-ssr-diff-parity-rt-{tag}-{}-{n}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir stub runtime dir");
    let stub = b"\0asm\x01\0\0\0";
    std::fs::write(dir.join("actor_wasm_runtime.wasm"), stub).expect("write actor_wasm");
    std::fs::write(dir.join("actor_wasm_runtime_core.wasm"), stub).expect("write actor_core");
    std::fs::write(dir.join("fetch_broker_wasm.wasm"), stub).expect("write broker_wasm");
    dir
}

fn extract_replay_entries(html: &str) -> Vec<Value> {
    let mut entries = Vec::new();
    let needle = "data-wodget-replay=";
    let mut rest = html;
    while let Some(pos) = rest.find(needle) {
        let after = &rest[pos + needle.len()..];
        let Some(gt) = after.find('>') else {
            break;
        };
        let body_start = &after[gt + 1..];
        let Some(end) = body_start.find("</script>") else {
            break;
        };
        let raw = &body_start[..end];
        if let Ok(val) = serde_json::from_str::<Value>(raw) {
            if let Some(arr) = val.as_array() {
                entries.extend(arr.iter().cloned());
            } else if let Some(arr) = val.get("entries").and_then(Value::as_array) {
                entries.extend(arr.iter().cloned());
            } else {
                entries.push(val);
            }
        }
        rest = &body_start[end + "</script>".len()..];
    }
    entries
}

const LOOKUP_APP_SOURCE: &str = r#"
app "Orders Parity Fixture" {
  layout shell;

  record OrderPayload { order_id: text; label: text; }
  record ProblemDetail { code: text; detail: text; }
  union OrderLookupReply {
    Status200(OrderPayload);
    Status400(ProblemDetail);
    Status404(ProblemDetail);
    Status409(ProblemDetail);
    Status422(ProblemDetail);
    DefaultResponse(ProblemDetail);
  }

  capability inspect_order query(text) -> OrderLookupReply;
  capability archive_order mutation(text) -> OrderLookupReply;

  fn render_reply(r: OrderLookupReply) -> text = match (r) {
    Status200(o) => "OK:" + o.order_id + ":" + o.label;
    Status400(p) => "BAD_REQUEST:" + p.code + ":" + p.detail;
    Status404(p) => "NOT_FOUND:" + p.code + ":" + p.detail;
    Status409(p) => "CONFLICT:" + p.code + ":" + p.detail;
    Status422(p) => "UNPROCESSABLE:" + p.code + ":" + p.detail;
    DefaultResponse(p) => "DEFAULT:" + p.code + ":" + p.detail;
  };

  actor orders {
    uses inspect_order, archive_order;
    resource lookup: OrderLookupReply = inspect_order("ord-42");

    action trigger_archive() {
      let _res = await archive_order("ord-42");
    }

    view {
      <section class="parity-view">
        {#if has_value(lookup.error)}
          <p class="lookup-err">ERR</p>
        {:else}
          {#if has_value(lookup.data)}
            <p class="lookup-ok">{render_reply(value_or(lookup.data, OrderLookupReply::DefaultResponse(ProblemDetail { code: "empty", detail: "" })))}</p>
          {:else}
            <p class="lookup-loading">loading</p>
          {/if}
        {/if}
        <button class="archive-btn" on:click={trigger_archive()}>Archive</button>
      </section>
    }
  }
}
"#;

struct CompiledParityApp {
    bundle: SsrBundle,
    checked_plan: neutral_plans::CheckedPlan,
    checked_mut: neutral_plans::CheckedPlan,
    binding_digest: String,
    plan_digest: String,
}

fn compile_lookup_parity_app(
    binding_id: &str,
    trust: Trust,
    source_digest: Option<String>,
    evaluator_rules: Vec<Value>,
    value_profile: ValueProfile,
) -> CompiledParityApp {
    let inv_plan = json!({
        "schema_version": 1,
        "family": "invocation",
        "audience": "current_invocation",
        "destination": "host:invocation"
    });
    let inv_digest = sha256_hex(&serde_json::to_vec(&inv_plan).unwrap());

    let query_plan_json = json!({
        "schema_version": 2,
        "family": "transport",
        "audience": "orders-invoke",
        "destination": PARITY_ORIGIN,
        "transport": {
            "origin": PARITY_ORIGIN,
            "path": [{"kind": "literal", "value": "api"}, {"kind": "literal", "value": "invoke"}],
            "query": {},
            "method": "POST",
            "headers": {
                "content-type": { "kind": "fixed", "value": "application/json" },
                "x-operation": { "kind": "fixed", "value": "inspect_order" }
            },
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 0,
            "response_bytes": 0,
            "deadline_ms": 5000,
            "evaluator": {
                "schema_version": 1,
                "rules": evaluator_rules
            }
        }
    });
    let mut_plan_json = json!({
        "schema_version": 2,
        "family": "transport",
        "audience": "orders-invoke-mut",
        "destination": PARITY_ORIGIN,
        "transport": {
            "origin": PARITY_ORIGIN,
            "path": [{"kind": "literal", "value": "api"}, {"kind": "literal", "value": "invoke"}],
            "query": {},
            "method": "POST",
            "headers": {
                "content-type": { "kind": "fixed", "value": "application/json" },
                "x-operation": { "kind": "fixed", "value": "archive_order" }
            },
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 0,
            "response_bytes": 0,
            "deadline_ms": 5000,
            "evaluator": {
                "schema_version": 1,
                "rules": [
                    {
                        "status": 200,
                        "body_sha256": null,
                        "headers": {},
                        "verdict": "applied",
                        "completion": { "tag": "ok", "variant": "Status200" }
                    },
                    {
                        "status": 409,
                        "body_sha256": null,
                        "headers": {},
                        "verdict": "indeterminate",
                        "completion": { "tag": "ok", "variant": "Status409" }
                    }
                ]
            }
        }
    });

    let checked_query = neutral_plans::parse(&query_plan_json.to_string()).expect("query plan");
    let checked_mut = neutral_plans::parse(&mut_plan_json.to_string()).expect("mut plan");
    let query_digest = checked_query.digest().to_owned();
    let mut_digest = checked_mut.digest().to_owned();
    let checked_plans = BTreeMap::from([
        (query_digest.clone(), checked_query.clone()),
        (mut_digest.clone(), checked_mut.clone()),
    ]);

    let transport_ports = vec![
        json!({"id":"pn.identity","direction":"ingress","family":"identity","schema":{"kind":"text"}}),
        json!({"id":"pn.completion","direction":"ingress","family":"completion","schema":{"kind":"bool"}}),
        json!({"id":"request","direction":"egress","family":"transport","schema":{"kind":"text"}}),
        json!({"id":"response","direction":"ingress","family":"transport","schema":{"kind":"text"}}),
    ];
    let make_grants = |digest: &str, audience: &str| {
        json!({
            "pn.identity": {"direction":"ingress","family":"identity","audience":"current_invocation","destination":"host:invocation","plan_digest":&inv_digest},
            "pn.completion": {"direction":"ingress","family":"completion","audience":"current_invocation","destination":"host:invocation","plan_digest":&inv_digest},
            "request": {"direction":"egress","family":"transport","audience":audience,"destination":PARITY_ORIGIN,"plan_digest":digest},
            "response": {"direction":"ingress","family":"transport","audience":audience,"destination":PARITY_ORIGIN,"plan_digest":digest}
        })
    };

    let raw_contract: NeutralContract = serde_json::from_value(json!({
        "schema_version": 2,
        "abi": "pn2",
        "codec": "pn_value1",
        "schemas": {
            "OrderPayload": {
                "kind": "record",
                "fields": {
                    "order_id": { "kind": "text" },
                    "label": { "kind": "text" }
                }
            },
            "ProblemDetail": {
                "kind": "record",
                "fields": {
                    "code": { "kind": "text" },
                    "detail": { "kind": "text" }
                }
            },
            "OrderLookupReply": {
                "kind": "union",
                "variants": {
                    "Status200": { "kind": "named", "name": "OrderPayload" },
                    "Status400": { "kind": "named", "name": "ProblemDetail" },
                    "Status404": { "kind": "named", "name": "ProblemDetail" },
                    "Status409": { "kind": "named", "name": "ProblemDetail" },
                    "Status422": { "kind": "named", "name": "ProblemDetail" },
                    "DefaultResponse": { "kind": "named", "name": "ProblemDetail" }
                }
            }
        },
        "operations": {
            "inspect_order": {
                "kind": "query",
                "input": { "kind": "text" },
                "output": { "kind": "named", "name": "OrderLookupReply" },
                "ports": &transport_ports,
                "limits": NeutralLimits::default(),
                "errors": "host_failure1",
                "retry": "no_automatic_retry"
            },
            "archive_order": {
                "kind": "mutation",
                "input": { "kind": "text" },
                "output": { "kind": "named", "name": "OrderLookupReply" },
                "ports": &transport_ports,
                "limits": NeutralLimits::default(),
                "errors": "host_failure1",
                "retry": "no_automatic_retry"
            }
        }
    }))
    .unwrap();
    let checked_contract = neutral_contract::validate(raw_contract.clone()).unwrap();
    let contract_digest = checked_contract.digest();
    let contracts_map = BTreeMap::from([(contract_digest.clone(), checked_contract)]);

    let impl_digest = source_digest
        .clone()
        .unwrap_or_else(|| sha256_hex(b"orders-parity-trusted-impl"));
    let manifest: NeutralManifest = serde_json::from_value(json!({
        "schema_version": 1,
        "id": binding_id,
        "abi": "pn2",
        "codec": "pn_value1",
        "delivery": Delivery::Runtime,
        "trust": trust,
        "instance_scope": "invocation",
        "implementation_digest": impl_digest,
        "source_digest": source_digest,
        "allowed_imports": [],
        "configuration": {
            "contract_digest": &contract_digest,
            "schema": { "kind": "bool" },
            "custody": "browser",
            "value": { "tag": "bool", "value": false }
        },
        "exports": {
            "inspect_order": {
                "contract_digest": &contract_digest,
                "operation": "inspect_order",
                "ports": make_grants(&query_digest, "orders-invoke")
            },
            "archive_order": {
                "contract_digest": &contract_digest,
                "operation": "archive_order",
                "ports": make_grants(&mut_digest, "orders-invoke-mut")
            }
        }
    }))
    .unwrap();
    let checked_binding = neutral_binding::validate(manifest.clone(), &contracts_map).unwrap();
    let binding_digest = checked_binding.digest().to_owned();

    let package = NeutralPackage {
        schema_version: 1,
        contracts: BTreeMap::from([(contract_digest.clone(), raw_contract)]),
        bindings: BTreeMap::from([(binding_id.to_owned(), manifest)]),
    };
    let inputs = NeutralInputs::validate(package).unwrap();

    let approval: boundary::Policy = serde_json::from_value(json!({
        "schema_version": 2,
        "bindings": {
            binding_id: {
                "digest": &binding_digest,
                "delivery": Delivery::Runtime,
                "trust": trust,
                "exports": {
                    "inspect_order": {
                        "contract_digest": &contract_digest,
                        "operation": "inspect_order",
                        "kind": "query",
                        "limits": NeutralLimits::default(),
                        "ports": make_grants(&query_digest, "orders-invoke")
                    },
                    "archive_order": {
                        "contract_digest": &contract_digest,
                        "operation": "archive_order",
                        "kind": "mutation",
                        "limits": NeutralLimits::default(),
                        "ports": make_grants(&mut_digest, "orders-invoke-mut")
                    }
                }
            }
        },
        "actors": {
            "orders": {
                "inspect_order": { "binding": binding_id, "export": "inspect_order" },
                "archive_order": { "binding": binding_id, "export": "archive_order" }
            }
        }
    }))
    .unwrap();

    let policy = WodgetPolicy::from_value(json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "records": {
            "OrderPayload": { "order_id": "text", "label": "text" },
            "ProblemDetail": { "code": "text", "detail": "text" }
        },
        "unions": {
            "OrderLookupReply": {
                "Status200": { "record": "OrderPayload" },
                "Status400": { "record": "ProblemDetail" },
                "Status404": { "record": "ProblemDetail" },
                "Status409": { "record": "ProblemDetail" },
                "Status422": { "record": "ProblemDetail" },
                "DefaultResponse": { "record": "ProblemDetail" }
            }
        },
        "actors": {
            "orders": {
                "reads": [],
                "uses": ["inspect_order", "archive_order"]
            }
        },
        "operations": {
            "inspect_order": {
                "kind": "query",
                "input": "text",
                "output": { "record": "OrderLookupReply" },
                "binding": "inspect_order"
            },
            "archive_order": {
                "kind": "mutation",
                "input": "text",
                "output": { "record": "OrderLookupReply" },
                "binding": "archive_order"
            }
        },
        "providers": {
            "inspect_order": {
                "transport": "neutral",
                "configuration": { "binding": binding_id, "export": "inspect_order" }
            },
            "archive_order": {
                "transport": "neutral",
                "configuration": { "binding": binding_id, "export": "archive_order" }
            }
        }
    }))
    .unwrap();

    let rt_dir = make_stub_runtime_dir("lookup");
    let wasm_bundle = compile_wasm_neutral(
        LOOKUP_APP_SOURCE,
        &policy,
        Profile::Uix1,
        &inputs,
        &approval,
        &WasmEmitOptions {
            enable_ssr: true,
            value_profile: Some(value_profile),
            neutral_plans: checked_plans,
            runtime_dir: Some(rt_dir.clone()),
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile lookup parity app");
    let _ = std::fs::remove_dir_all(&rt_dir);
    let bundle = SsrBundle::from_wasm_bundle(&wasm_bundle).expect("SsrBundle");
    CompiledParityApp {
        bundle,
        checked_plan: checked_query,
        checked_mut,
        binding_digest,
        plan_digest: query_digest,
    }
}

fn make_envelope_json(inner_status: u16, inner_body: &str) -> Vec<u8> {
    json!({
        "kind": "response",
        "response": {
            "status": inner_status,
            "headers": [["content-type", "application/json"]],
            "body": inner_body
        }
    })
    .to_string()
    .into_bytes()
}

fn build_v2_declarative_plan(origin_id: usize, use_status_header: bool) -> String {
    let response_envelope = if use_status_header {
        json!({
            "kind_field": ["kind"],
            "expected_kind": "response",
            "payload_path": ["response"],
            "status_header": "x-upstream-status",
            "body_path": ["response", "body"],
            "body_is_json_string": true
        })
    } else {
        json!({
            "kind_field": ["kind"],
            "expected_kind": "response",
            "payload_path": ["response"],
            "status_path": ["response", "status"],
            "body_path": ["response", "body"],
            "body_is_json_string": true
        })
    };
    json!({
        "schema_version": 2,
        "ops": [
            {
                "op_id": 1,
                "operation": "inspect_order",
                "kind": "http",
                "origin_id": origin_id,
                "origin": PARITY_ORIGIN,
                "method": "POST",
                "credentials": 0,
                "path_template": "/api/invoke",
                "fixed_headers": [
                    ["content-type", "application/json"],
                    ["x-operation", "inspect_order"]
                ],
                "request_envelope": {
                    "fields": {
                        "schema_version": { "literal": 1 },
                        "method": { "inner_method": "GET" },
                        "path": { "inner_path": "/orders/ord-42" },
                        "query": { "query_pairs": [] },
                        "headers": { "header_pairs": [["accept", "application/json"]] },
                        "body": { "inner_body": "null" }
                    }
                },
                "response_envelope": response_envelope,
                "status_variants": [
                    { "status": 200, "variant": "Status200" },
                    { "status": 400, "variant": "Status400" },
                    { "status": 404, "variant": "Status404" },
                    { "status": 409, "variant": "Status409" },
                    { "status": 422, "variant": "Status422" }
                ],
                "default_variant": "DefaultResponse",
                "max_body_bytes": 0,
                "max_response_bytes": 0
            }
        ]
    })
    .to_string()
}

fn unwrap_envelope_to_tagged_json(
    resp: &SsrHttpResponse,
) -> Result<String, (&'static str, String)> {
    let header_status = resp
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("x-upstream-status"))
        .and_then(|(_, v)| v.trim().parse::<u16>().ok());
    let env: Value = serde_json::from_slice(&resp.body)
        .map_err(|_| ("protocol", "malformed envelope JSON".to_owned()))?;
    if env.get("kind").and_then(Value::as_str) != Some("response") {
        return Err(("protocol", "envelope kind mismatch".to_owned()));
    }
    let Some(inner) = env.get("response").and_then(Value::as_object) else {
        return Err(("protocol", "missing response object".to_owned()));
    };
    let status = header_status
        .or_else(|| {
            inner
                .get("status")
                .and_then(Value::as_u64)
                .and_then(|n| u16::try_from(n).ok())
        })
        .ok_or(("protocol", "missing logical status".to_owned()))?;
    let body_str = inner
        .get("body")
        .and_then(Value::as_str)
        .ok_or(("protocol", "missing body string".to_owned()))?;
    let inner_val: Value = serde_json::from_str(body_str)
        .map_err(|_| ("protocol", "malformed inner JSON".to_owned()))?;
    let variant = match status {
        200 => "Status200",
        400 => "Status400",
        404 => "Status404",
        409 => "Status409",
        422 => "Status422",
        _ => "DefaultResponse",
    };
    Ok(json!({ "tag": variant, "value": inner_val }).to_string())
}

fn ast_tagged_value(variant: &str) -> AstValue {
    AstValue::Object(BTreeMap::from([(
        "tag".to_owned(),
        AstValue::Text(variant.to_owned()),
    )]))
}

fn status_evaluator_rules() -> Vec<Value> {
    vec![
        json!({
            "status": 200,
            "body_sha256": null,
            "headers": { "x-upstream-status": "200" },
            "verdict": "applied",
            "completion": { "tag": "ok", "variant": "Status200" }
        }),
        json!({
            "status": 200,
            "body_sha256": null,
            "headers": { "x-upstream-status": "400" },
            "verdict": "indeterminate",
            "completion": { "tag": "ok", "variant": "Status400" }
        }),
        json!({
            "status": 200,
            "body_sha256": null,
            "headers": { "x-upstream-status": "404" },
            "verdict": "indeterminate",
            "completion": { "tag": "ok", "variant": "Status404" }
        }),
        json!({
            "status": 200,
            "body_sha256": null,
            "headers": { "x-upstream-status": "409" },
            "verdict": "indeterminate",
            "completion": { "tag": "ok", "variant": "Status409" }
        }),
        json!({
            "status": 200,
            "body_sha256": null,
            "headers": { "x-upstream-status": "422" },
            "verdict": "indeterminate",
            "completion": { "tag": "ok", "variant": "Status422" }
        }),
        json!({
            "status": 200,
            "body_sha256": null,
            "headers": { "x-upstream-status": "418" },
            "verdict": "indeterminate",
            "completion": { "tag": "ok", "variant": "DefaultResponse" }
        }),
    ]
}

#[test]
fn differential_parity_explicit_status_variants_default_and_envelopes() {
    let rules = status_evaluator_rules();
    let trusted_app = compile_lookup_parity_app(
        "orders.trusted",
        Trust::TrustedHost,
        None,
        rules.clone(),
        ValueProfile::Complete,
    );
    let wasm_bytes = b"synthetic-v2-declarative-orders-provider-wasm";
    let wasm_digest = sha256_hex(wasm_bytes);
    let wasm_app = compile_lookup_parity_app(
        "orders.wasm",
        Trust::ConfinedWasm,
        Some(wasm_digest.clone()),
        rules,
        ValueProfile::Complete,
    );

    // Verify emitted browser `dom-shell.mjs` (even when minified) preserves the exact
    // neutral evaluator, completion, and mutation-uncertainty runtime invariants.
    for required_literal in [
        "neutral_responses",
        "unknown_completion",
        "neutral evaluator verdict indeterminate",
        "neutral failed completion cannot carry applied verdict",
        "violates approved neutral evaluator rule",
    ] {
        assert!(
            trusted_app.bundle.dom_shell_mjs.contains(required_literal),
            "dom-shell.mjs missing neutral evaluator invariant literal {required_literal:?}"
        );
    }

    let origin_id = *wasm_app
        .bundle
        .manifest
        .origins
        .get(PARITY_ORIGIN)
        .expect("origin_id");
    let v2_plan_header = build_v2_declarative_plan(origin_id, true);
    let v2_plan_body = build_v2_declarative_plan(origin_id, false);
    assert!(HttpCapabilityPlan::parse_json_bytes(v2_plan_header.as_bytes()).is_ok());
    assert!(HttpCapabilityPlan::parse_json_bytes(v2_plan_body.as_bytes()).is_ok());

    let route = trusted_app
        .bundle
        .manifest
        .routes
        .iter()
        .find(|r| r.export.as_deref() == Some("inspect_order"))
        .expect("inspect_order route")
        .clone();

    struct StatusCase {
        logical_status: u16,
        variant: &'static str,
        expected_verdict: Verdict,
        inner_body: &'static str,
        expected_rendered: &'static str,
    }
    let cases = [
        StatusCase {
            logical_status: 200,
            variant: "Status200",
            expected_verdict: Verdict::Applied,
            inner_body: r#"{"order_id":"ord-42","label":"Priority Shipment"}"#,
            expected_rendered: "OK:ord-42:Priority Shipment",
        },
        StatusCase {
            logical_status: 400,
            variant: "Status400",
            expected_verdict: Verdict::Indeterminate,
            inner_body: r#"{"code":"invalid_id","detail":"malformed order key"}"#,
            expected_rendered: "BAD_REQUEST:invalid_id:malformed order key",
        },
        StatusCase {
            logical_status: 404,
            variant: "Status404",
            expected_verdict: Verdict::Indeterminate,
            inner_body: r#"{"code":"order_missing","detail":"ord-42 absent"}"#,
            expected_rendered: "NOT_FOUND:order_missing:ord-42 absent",
        },
        StatusCase {
            logical_status: 409,
            variant: "Status409",
            expected_verdict: Verdict::Indeterminate,
            inner_body: r#"{"code":"version_conflict","detail":"stale revision"}"#,
            expected_rendered: "CONFLICT:version_conflict:stale revision",
        },
        StatusCase {
            logical_status: 422,
            variant: "Status422",
            expected_verdict: Verdict::Indeterminate,
            inner_body: r#"{"code":"validation_failed","detail":"quantity negative"}"#,
            expected_rendered: "UNPROCESSABLE:validation_failed:quantity negative",
        },
        StatusCase {
            logical_status: 418,
            variant: "DefaultResponse",
            expected_verdict: Verdict::Indeterminate,
            inner_body: r#"{"code":"fallback_code","detail":"unexpected upstream"}"#,
            expected_rendered: "DEFAULT:fallback_code:unexpected upstream",
        },
    ];

    for case in &cases {
        let env_bytes = make_envelope_json(case.logical_status, case.inner_body);
        let status_str = case.logical_status.to_string();
        let headers_vec = vec![
            ("content-type".to_owned(), "application/json".to_owned()),
            ("x-upstream-status".to_owned(), status_str.clone()),
        ];
        let headers_map = BTreeMap::from([
            ("content-type".to_owned(), "application/json".to_owned()),
            ("x-upstream-status".to_owned(), status_str.clone()),
        ]);

        // (A) Core Web evaluator (`wodget::providers::neutral::plans::evaluate`)
        let offer = TransportOffer {
            status: 200,
            headers: headers_map,
            body: env_bytes.clone(),
        };
        let web_verdict = neutral_plans::evaluate(
            &trusted_app.checked_plan,
            &offer,
            &Completion::Ok(ast_tagged_value(case.variant)),
        )
        .expect("core web evaluator must accept declared variant");
        assert_eq!(web_verdict, case.expected_verdict);

        // (B) SSR neutral evaluator (`evaluate_neutral_response` & `resolve_neutral_query_response`)
        let ssr_resp = SsrHttpResponse {
            status: 200,
            headers: headers_vec.clone(),
            body: env_bytes.clone(),
        };
        let expected_tagged_payload = json!({
            "tag": case.variant,
            "value": serde_json::from_str::<Value>(case.inner_body).unwrap()
        })
        .to_string();
        let eval_res = evaluate_neutral_response(
            &route,
            &ssr_resp,
            Some("ok"),
            Some(&expected_tagged_payload),
        );
        match (case.expected_verdict, &eval_res) {
            (Verdict::Applied, NeutralEvalResult::Matched(r)) => {
                assert_eq!(r.completion.variant.as_deref(), Some(case.variant));
            }
            (Verdict::Indeterminate, NeutralEvalResult::Indeterminate { rule, .. }) => {
                assert_eq!(rule.completion.variant.as_deref(), Some(case.variant));
            }
            other => panic!("SSR evaluator mismatch for {}: {other:?}", case.variant),
        }
        // Direct tagged-body parity on `resolve_neutral_query_response`:
        let direct_outcome = resolve_neutral_query_response(
            &route,
            SsrHttpResponse {
                status: 200,
                headers: headers_vec.clone(),
                body: expected_tagged_payload.as_bytes().to_vec(),
            },
        );
        assert_eq!(
            direct_outcome,
            SsrQueryOutcome::OkJson(expected_tagged_payload.clone()),
            "resolve_neutral_query_response must match for {}",
            case.variant
        );

        // (C) Direct confined WASM v2 DeclarativeHttpCapability (both `status_header` AND `status_path`)
        for plan_str in [&v2_plan_header, &v2_plan_body] {
            let cap = DeclarativeHttpCapability::from_plan_json(plan_str.as_bytes())
                .unwrap()
                .with_wasm_bytes_digest(wasm_bytes);
            let mut inst = WasmCapGuard::new(cap.instantiate().unwrap());
            assert_eq!(inst.init_plan(cap.plan_json()), STATUS_OK);
            assert_eq!(inst.start(1, br#""ord-42""#), STATUS_NEED_TRANSPORT);
            let rc = inst.on_response_with_headers(200, &headers_vec, &env_bytes);
            assert_eq!(
                rc,
                STATUS_COMPLETE_OK,
                "v2 declarative provider failed for {}: {}",
                case.variant,
                String::from_utf8_lossy(inst.output())
            );
            let parsed_out: Value = serde_json::from_slice(inst.output()).unwrap();
            assert_eq!(parsed_out["tag"], json!(case.variant));
            assert_eq!(
                parsed_out["value"],
                serde_json::from_str::<Value>(case.inner_body).unwrap()
            );
        }

        // (D) Native Rust `SsrTrustedCapability` (sync `stream_page`) + `AsyncSsrTrustedCapability` (`stream_page_async`)
        let env_for_t = env_bytes.clone();
        let hdrs_for_t = headers_vec.clone();
        let transport: Arc<dyn SsrTransport> = Arc::new(ClosureHttpSsrTransport::new(move |req| {
            assert_eq!(req.method, "POST");
            assert_eq!(req.path, "/api/invoke");
            SsrHttpOutcome::Response(SsrHttpResponse {
                status: 200,
                headers: hdrs_for_t.clone(),
                body: env_for_t.clone(),
            })
        }));

        let contract_key = TrustedContractKey::new(
            "orders.trusted",
            "inspect_order",
            &trusted_app.binding_digest,
        )
        .with_plan_digest(&trusted_app.plan_digest);
        let sync_caps = SsrCapabilityRegistry::new().register_trusted_contract_key(
            contract_key.clone(),
            Arc::new(wodget_ssr::ClosureTrustedCapability::new(|ctx| {
                let mut req = SsrMediatedFetchRequest::post_json(
                    "/api/invoke",
                    json!({ "schema_version": 1, "method": "GET", "path": "/orders/ord-42" })
                        .to_string()
                        .into_bytes(),
                );
                req.headers
                    .push(("x-operation".to_owned(), "inspect_order".to_owned()));
                let resp = match ctx.fetcher.fetch(req) {
                    Ok(r) => r,
                    Err(e) => {
                        return SsrQueryOutcome::Error {
                            code: e.code().to_owned(),
                            message: e.to_string(),
                        };
                    }
                };
                match unwrap_envelope_to_tagged_json(&resp) {
                    Ok(tagged) => SsrQueryOutcome::OkJson(tagged),
                    Err((code, msg)) => SsrQueryOutcome::Error {
                        code: code.to_owned(),
                        message: msg,
                    },
                }
            })),
        );

        let mut actor = InProcessActorEngine::new();
        let mut broker = InProcessBrokerEngine::new();
        let mut sync_html = Vec::new();
        let sync_rep = stream_page(
            &trusted_app.bundle,
            &SsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_capabilities(sync_caps),
            &mut actor,
            &mut broker,
            Arc::clone(&transport),
            &mut sync_html,
        )
        .expect("sync trusted_host stream_page");
        assert_eq!(sync_rep.queries_completed, 1);
        assert_eq!(sync_rep.queries_failed, 0);
        let sync_html_str = String::from_utf8(sync_html).unwrap();
        assert!(
            sync_html_str.contains(case.expected_rendered),
            "sync trusted_host missing {:?} in {sync_html_str}",
            case.expected_rendered
        );

        struct AsyncOrdersTrusted;
        impl AsyncSsrTrustedCapability for AsyncOrdersTrusted {
            fn invoke_async(
                &self,
                ctx: AsyncSsrTrustedContext,
            ) -> Pin<Box<dyn Future<Output = SsrQueryOutcome> + Send>> {
                Box::pin(async move {
                    let mut req = SsrMediatedFetchRequest::post_json(
                        "/api/invoke",
                        json!({ "schema_version": 1, "method": "GET", "path": "/orders/ord-42" })
                            .to_string()
                            .into_bytes(),
                    );
                    req.headers
                        .push(("x-operation".to_owned(), "inspect_order".to_owned()));
                    let resp = match ctx.fetcher.fetch_async(req).await {
                        Ok(r) => r,
                        Err(e) => {
                            return SsrQueryOutcome::Error {
                                code: e.code().to_owned(),
                                message: e.to_string(),
                            };
                        }
                    };
                    match unwrap_envelope_to_tagged_json(&resp) {
                        Ok(tagged) => SsrQueryOutcome::OkJson(tagged),
                        Err((code, msg)) => SsrQueryOutcome::Error {
                            code: code.to_owned(),
                            message: msg,
                        },
                    }
                })
            }
        }
        let async_caps = AsyncSsrCapabilityRegistry::new()
            .register_trusted_contract_key(contract_key, Arc::new(AsyncOrdersTrusted));
        let mut async_out = VecAsyncOutput::new();
        let async_rep = block_on_std(stream_page_async(
            &trusted_app.bundle,
            &AsyncSsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_async_capabilities(async_caps),
            Arc::new(SyncTransportAdapter::new(Arc::clone(&transport))),
            &mut async_out,
        ))
        .expect("async trusted_host stream_page_async");
        assert_eq!(async_rep.queries_completed, 1);
        assert_eq!(async_rep.queries_failed, 0);
        let async_html_str = async_out.into_string().unwrap();
        assert!(
            async_html_str.contains(case.expected_rendered),
            "async trusted_host missing {:?} in {async_html_str}",
            case.expected_rendered
        );

        // (E) Confined WASM declarative v2 executing through sync `stream_page` AND `stream_page_async`
        let wasm_factory = DeclarativeHttpCapability::from_plan_json(v2_plan_header.as_bytes())
            .unwrap()
            .with_wasm_bytes_digest(wasm_bytes)
            .with_allowed_imports(Vec::<String>::new());
        let wasm_caps = SsrCapabilityRegistry::new().register_wasm("orders.wasm", wasm_factory);
        let mut w_actor = InProcessActorEngine::new();
        let mut w_broker = InProcessBrokerEngine::new();
        let mut w_html = Vec::new();
        let w_rep = stream_page(
            &wasm_app.bundle,
            &SsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_capabilities(wasm_caps.clone()),
            &mut w_actor,
            &mut w_broker,
            Arc::clone(&transport),
            &mut w_html,
        )
        .expect("sync confined_wasm stream_page");
        assert_eq!(w_rep.queries_completed, 1);
        assert_eq!(w_rep.queries_failed, 0);
        let w_html_str = String::from_utf8(w_html).unwrap();
        assert!(
            w_html_str.contains(case.expected_rendered),
            "sync confined_wasm missing {:?} in {w_html_str}",
            case.expected_rendered
        );

        let mut wa_out = VecAsyncOutput::new();
        let wa_rep = block_on_std(stream_page_async(
            &wasm_app.bundle,
            &AsyncSsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_capabilities(wasm_caps),
            Arc::new(SyncTransportAdapter::new(Arc::clone(&transport))),
            &mut wa_out,
        ))
        .expect("async confined_wasm stream_page_async");
        assert_eq!(wa_rep.queries_completed, 1);
        assert_eq!(wa_rep.queries_failed, 0);
        let wa_html_str = wa_out.into_string().unwrap();
        assert!(
            wa_html_str.contains(case.expected_rendered),
            "async confined_wasm missing {:?} in {wa_html_str}",
            case.expected_rendered
        );

        // Replay payloads across trusted_host and confined_wasm must parse to identical JSON!
        let sync_replays = extract_replay_entries(&sync_html_str);
        let wasm_replays = extract_replay_entries(&w_html_str);
        assert_eq!(sync_replays.len(), 1);
        assert_eq!(wasm_replays.len(), 1);
        assert_eq!(sync_replays[0]["kind"], json!("ok"));
        assert_eq!(wasm_replays[0]["kind"], json!("ok"));
        let p_trusted: Value =
            serde_json::from_str(sync_replays[0]["payload"].as_str().unwrap()).unwrap();
        let p_wasm: Value =
            serde_json::from_str(wasm_replays[0]["payload"].as_str().unwrap()).unwrap();
        assert_eq!(p_trusted, p_wasm);
    }
}

#[test]
fn differential_parity_capacity_refusals_and_indeterminate_vs_mutation_uncertainty() {
    let rate_limit_body = br#"{"error":"capacity_exceeded"}"#;
    let rate_limit_sha = sha256_hex(rate_limit_body);
    let conflict_body = br#"{"error":"reservation_conflict"}"#;
    let conflict_sha = sha256_hex(conflict_body);

    let rules = vec![
        json!({
            "status": 429,
            "body_sha256": &rate_limit_sha,
            "headers": { "retry-after": "5" },
            "verdict": "not_applied",
            "completion": { "tag": "failed", "code": "budget" }
        }),
        json!({
            "status": 409,
            "body_sha256": &conflict_sha,
            "headers": {},
            "verdict": "not_applied",
            "completion": { "tag": "failed", "code": "conflict" }
        }),
        json!({
            "status": 503,
            "body_sha256": null,
            "headers": {},
            "verdict": "indeterminate",
            "completion": { "tag": "failed", "code": "unavailable" }
        }),
        json!({
            "status": 404,
            "body_sha256": null,
            "headers": {},
            "verdict": "indeterminate",
            "completion": { "tag": "ok", "variant": "Status404" }
        }),
    ];

    let app = compile_lookup_parity_app(
        "orders.refusals",
        Trust::TrustedHost,
        None,
        rules.clone(),
        ValueProfile::Complete,
    );
    let wasm_bytes = b"synthetic-v2-refusals-orders-provider-wasm";
    let wasm_digest = sha256_hex(wasm_bytes);
    let wasm_app = compile_lookup_parity_app(
        "orders.refusals.wasm",
        Trust::ConfinedWasm,
        Some(wasm_digest),
        rules,
        ValueProfile::Complete,
    );
    let route = app
        .bundle
        .manifest
        .routes
        .iter()
        .find(|r| r.export.as_deref() == Some("inspect_order"))
        .unwrap()
        .clone();
    let mut_route = app
        .bundle
        .manifest
        .routes
        .iter()
        .find(|r| r.export.as_deref() == Some("archive_order"))
        .unwrap()
        .clone();
    assert_eq!(
        mut_route.kind, "mutation",
        "archive_order route must be marked as mutation so SSR never executes it"
    );

    // 1. Capacity refusal receipt (HTTP 429 -> verdict: not_applied, failed("budget"))
    let offer_429 = TransportOffer {
        status: 429,
        headers: BTreeMap::from([("retry-after".to_owned(), "5".to_owned())]),
        body: rate_limit_body.to_vec(),
    };
    assert_eq!(
        neutral_plans::evaluate(
            &app.checked_plan,
            &offer_429,
            &Completion::Failed(FailureCode::Budget)
        )
        .unwrap(),
        Verdict::NotApplied
    );
    let ssr_429 = SsrHttpResponse {
        status: 429,
        headers: vec![("retry-after".to_owned(), "5".to_owned())],
        body: rate_limit_body.to_vec(),
    };
    assert!(matches!(
        evaluate_neutral_response(&route, &ssr_429, Some("failed"), Some("budget")),
        NeutralEvalResult::Matched(r) if r.verdict == "not_applied"
    ));
    assert_eq!(
        resolve_neutral_query_response(&route, ssr_429.clone()),
        SsrQueryOutcome::Error {
            code: "budget".to_owned(),
            message: "HTTP 429".to_owned(),
        }
    );

    // 2. Conflict refusal receipt (HTTP 409 -> verdict: not_applied, failed("conflict"))
    let offer_409 = TransportOffer {
        status: 409,
        headers: BTreeMap::new(),
        body: conflict_body.to_vec(),
    };
    assert_eq!(
        neutral_plans::evaluate(
            &app.checked_plan,
            &offer_409,
            &Completion::Failed(FailureCode::Conflict)
        )
        .unwrap(),
        Verdict::NotApplied
    );
    let ssr_409 = SsrHttpResponse {
        status: 409,
        headers: Vec::new(),
        body: conflict_body.to_vec(),
    };
    assert!(matches!(
        evaluate_neutral_response(&route, &ssr_409, Some("failed"), Some("conflict")),
        NeutralEvalResult::Matched(r) if r.verdict == "not_applied"
    ));
    assert_eq!(
        resolve_neutral_query_response(&route, ssr_409.clone()),
        SsrQueryOutcome::Error {
            code: "conflict".to_owned(),
            message: "HTTP 409".to_owned(),
        }
    );

    // 3. Indeterminate failed completion on query (HTTP 503 -> unavailable)
    let offer_503 = TransportOffer {
        status: 503,
        headers: BTreeMap::new(),
        body: b"{}".to_vec(),
    };
    assert_eq!(
        neutral_plans::evaluate(
            &app.checked_plan,
            &offer_503,
            &Completion::Failed(FailureCode::Unavailable)
        )
        .unwrap(),
        Verdict::Indeterminate
    );
    let ssr_503 = SsrHttpResponse {
        status: 503,
        headers: Vec::new(),
        body: b"{}".to_vec(),
    };
    assert_eq!(
        resolve_neutral_query_response(&route, ssr_503),
        SsrQueryOutcome::Error {
            code: "unavailable".to_owned(),
            message: "HTTP 503".to_owned(),
        }
    );

    // 4. Indeterminate typed ok completion on query (HTTP 404 -> Status404)
    let tagged_404 =
        r#"{"tag":"Status404","value":{"code":"order_missing","detail":"ord-42"}}"#.to_owned();
    let offer_404 = TransportOffer {
        status: 404,
        headers: BTreeMap::new(),
        body: tagged_404.as_bytes().to_vec(),
    };
    assert_eq!(
        neutral_plans::evaluate(
            &app.checked_plan,
            &offer_404,
            &Completion::Ok(ast_tagged_value("Status404"))
        )
        .unwrap(),
        Verdict::Indeterminate
    );
    let ssr_404 = SsrHttpResponse {
        status: 404,
        headers: Vec::new(),
        body: tagged_404.as_bytes().to_vec(),
    };
    assert!(matches!(
        evaluate_neutral_response(&route, &ssr_404, Some("ok"), Some(&tagged_404)),
        NeutralEvalResult::Indeterminate { ref rule, .. }
            if rule.completion.variant.as_deref() == Some("Status404")
    ));
    assert_eq!(
        resolve_neutral_query_response(&route, ssr_404.clone()),
        SsrQueryOutcome::OkJson(tagged_404.clone())
    );

    // 5. Mutation uncertainty parity on `archive_order` (`checked_mut`):
    //    - HTTP 200 -> Verdict::Applied
    //    - HTTP 409 -> Verdict::Indeterminate (non-refused mutation uncertainty: browser
    //      `dom-shell.mjs` maps indeterminate/non-refused mutation outcomes to
    //      `unknown_completion` instead of safe refusal, while SSR never executes mutations)
    let mut_offer_200 = TransportOffer {
        status: 200,
        headers: BTreeMap::new(),
        body: br#"{"tag":"Status200","value":{"order_id":"ord-42","label":"archived"}}"#.to_vec(),
    };
    assert_eq!(
        neutral_plans::evaluate(
            &app.checked_mut,
            &mut_offer_200,
            &Completion::Ok(ast_tagged_value("Status200"))
        )
        .unwrap(),
        Verdict::Applied
    );
    let tagged_mut_409 =
        r#"{"tag":"Status409","value":{"code":"lock_race","detail":"uncertain commit"}}"#;
    let mut_offer_409 = TransportOffer {
        status: 409,
        headers: BTreeMap::new(),
        body: tagged_mut_409.as_bytes().to_vec(),
    };
    assert_eq!(
        neutral_plans::evaluate(
            &app.checked_mut,
            &mut_offer_409,
            &Completion::Ok(ast_tagged_value("Status409"))
        )
        .unwrap(),
        Verdict::Indeterminate
    );
    let ssr_mut_409 = SsrHttpResponse {
        status: 409,
        headers: Vec::new(),
        body: tagged_mut_409.as_bytes().to_vec(),
    };
    assert!(matches!(
        evaluate_neutral_response(&mut_route, &ssr_mut_409, Some("ok"), Some(tagged_mut_409)),
        NeutralEvalResult::Indeterminate { ref rule, .. }
            if rule.completion.variant.as_deref() == Some("Status409")
    ));
    for mutation_guard in [
        "unknown_completion",
        "neutral evaluator verdict indeterminate",
        "neutral stream evaluator verdict indeterminate",
    ] {
        assert!(
            app.bundle.dom_shell_mjs.contains(mutation_guard),
            "dom-shell.mjs missing mutation uncertainty guard {mutation_guard:?}"
        );
    }

    // 6. End-to-end sync `stream_page` AND async `stream_page_async` for TrustedHost
    //    on capacity refusal receipts (429 -> "budget", 409 -> "conflict") AND
    //    indeterminate typed query completion (404 -> Status404):
    struct AsyncRefusalTrusted;
    impl AsyncSsrTrustedCapability for AsyncRefusalTrusted {
        fn invoke_async(
            &self,
            ctx: AsyncSsrTrustedContext,
        ) -> Pin<Box<dyn Future<Output = SsrQueryOutcome> + Send>> {
            Box::pin(async move {
                let mut req = SsrMediatedFetchRequest::post_json("/api/invoke", b"{}".to_vec());
                req.headers
                    .push(("x-operation".to_owned(), "inspect_order".to_owned()));
                let resp = ctx.fetcher.fetch_async(req).await.expect("mediated fetch");
                match resp.status {
                    429 => SsrQueryOutcome::Error {
                        code: "budget".to_owned(),
                        message: "capacity refused".to_owned(),
                    },
                    409 => SsrQueryOutcome::Error {
                        code: "conflict".to_owned(),
                        message: "reservation conflict".to_owned(),
                    },
                    404 => SsrQueryOutcome::OkJson(
                        String::from_utf8(resp.body).expect("utf8 404 body"),
                    ),
                    _ => SsrQueryOutcome::Error {
                        code: "protocol".to_owned(),
                        message: "unexpected".to_owned(),
                    },
                }
            })
        }
    }

    let sync_caps = SsrCapabilityRegistry::new().register_trusted_fn("orders.refusals", |ctx| {
        let mut req = SsrMediatedFetchRequest::post_json("/api/invoke", b"{}".to_vec());
        req.headers
            .push(("x-operation".to_owned(), "inspect_order".to_owned()));
        let resp = ctx.fetcher.fetch(req).expect("mediated fetch");
        match resp.status {
            429 => SsrQueryOutcome::Error {
                code: "budget".to_owned(),
                message: "capacity refused".to_owned(),
            },
            409 => SsrQueryOutcome::Error {
                code: "conflict".to_owned(),
                message: "reservation conflict".to_owned(),
            },
            404 => SsrQueryOutcome::OkJson(String::from_utf8(resp.body).expect("utf8 404 body")),
            _ => SsrQueryOutcome::Error {
                code: "protocol".to_owned(),
                message: "unexpected".to_owned(),
            },
        }
    });
    let async_caps =
        AsyncSsrCapabilityRegistry::new().register_trusted("orders.refusals", AsyncRefusalTrusted);

    for (resp, expected_code) in [(&ssr_429, "budget"), (&ssr_409, "conflict")] {
        let resp_sync = resp.clone();
        let transport: Arc<dyn SsrTransport> = Arc::new(ClosureHttpSsrTransport::new(move |req| {
            assert_ne!(
                req.headers.get("x-operation").map(String::as_str),
                Some("archive_order"),
                "SSR must never dispatch mutation archive_order"
            );
            SsrHttpOutcome::Response(resp_sync.clone())
        }));

        let mut actor = InProcessActorEngine::new();
        let mut broker = InProcessBrokerEngine::new();
        let mut html = Vec::new();
        let rep = stream_page(
            &app.bundle,
            &SsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_capabilities(sync_caps.clone()),
            &mut actor,
            &mut broker,
            Arc::clone(&transport),
            &mut html,
        )
        .unwrap();
        assert_eq!(rep.queries_failed, 1);
        assert_eq!(rep.mutations_deferred, 0);
        let html_str = String::from_utf8(html).unwrap();
        assert!(html_str.contains(">ERR<"), "{html_str}");
        let replays = extract_replay_entries(&html_str);
        assert_eq!(replays.len(), 1);
        assert_eq!(replays[0]["kind"], json!("error"));
        assert_eq!(replays[0]["code"], json!(expected_code));

        let mut async_out = VecAsyncOutput::new();
        let async_rep = block_on_std(stream_page_async(
            &app.bundle,
            &AsyncSsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_async_capabilities(async_caps.clone()),
            Arc::new(SyncTransportAdapter::new(transport)),
            &mut async_out,
        ))
        .unwrap();
        assert_eq!(async_rep.queries_failed, 1);
        assert_eq!(async_rep.mutations_deferred, 0);
        let async_html = async_out.into_string().unwrap();
        assert!(async_html.contains(">ERR<"), "{async_html}");
        let async_replays = extract_replay_entries(&async_html);
        assert_eq!(async_replays.len(), 1);
        assert_eq!(async_replays[0]["kind"], json!("error"));
        assert_eq!(async_replays[0]["code"], json!(expected_code));
    }

    // End-to-end sync + async verification of HTTP 404 indeterminate ok Status404 rule:
    {
        let resp_404 = ssr_404.clone();
        let transport_404: Arc<dyn SsrTransport> =
            Arc::new(ClosureHttpSsrTransport::new(move |_| {
                SsrHttpOutcome::Response(resp_404.clone())
            }));
        let mut actor = InProcessActorEngine::new();
        let mut broker = InProcessBrokerEngine::new();
        let mut html = Vec::new();
        let rep = stream_page(
            &app.bundle,
            &SsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_capabilities(sync_caps.clone()),
            &mut actor,
            &mut broker,
            Arc::clone(&transport_404),
            &mut html,
        )
        .unwrap();
        assert_eq!(rep.queries_completed, 1);
        assert_eq!(rep.queries_failed, 0);
        let html_str = String::from_utf8(html).unwrap();
        assert!(
            html_str.contains("NOT_FOUND:order_missing:ord-42"),
            "{html_str}"
        );
        let replays = extract_replay_entries(&html_str);
        assert_eq!(replays.len(), 1);
        assert_eq!(replays[0]["kind"], json!("ok"));

        let mut async_out = VecAsyncOutput::new();
        let async_rep = block_on_std(stream_page_async(
            &app.bundle,
            &AsyncSsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_async_capabilities(async_caps.clone()),
            Arc::new(SyncTransportAdapter::new(transport_404)),
            &mut async_out,
        ))
        .unwrap();
        assert_eq!(async_rep.queries_completed, 1);
        assert_eq!(async_rep.queries_failed, 0);
        let async_html = async_out.into_string().unwrap();
        assert!(
            async_html.contains("NOT_FOUND:order_missing:ord-42"),
            "{async_html}"
        );
    }

    // 7. Confined WASM `DeclarativeHttpCapability` (GatewayEngine v2): verify BOTH direct
    //    refusal mapping (429/409/503) AND end-to-end `stream_page` + `stream_page_async`
    //    capacity refusal receipts (429 -> "budget", 409 -> "conflict")!
    let origin_id = *wasm_app.bundle.manifest.origins.get(PARITY_ORIGIN).unwrap();
    let plain_v2 = json!({
        "schema_version": 2,
        "ops": [{
            "op_id": 1,
            "operation": "inspect_order",
            "kind": "http",
            "origin_id": origin_id,
            "origin": PARITY_ORIGIN,
            "method": "POST",
            "credentials": 0,
            "path_template": "/api/invoke",
            "fixed_headers": [
                ["content-type", "application/json"],
                ["x-operation", "inspect_order"]
            ],
            "max_response_bytes": 0
        }]
    })
    .to_string();
    let cap = DeclarativeHttpCapability::from_plan_json(plain_v2)
        .unwrap()
        .with_wasm_bytes_digest(wasm_bytes)
        .with_allowed_imports(Vec::<String>::new());
    for (status, expected_code) in [
        (429u32, "budget"),
        (409u32, "conflict"),
        (503u32, "unavailable"),
    ] {
        let mut inst = WasmCapGuard::new(cap.instantiate().unwrap());
        assert_eq!(inst.init_plan(cap.plan_json()), STATUS_OK);
        assert_eq!(inst.start(1, br#""ord-42""#), STATUS_NEED_TRANSPORT);
        assert_eq!(inst.on_response(status, b"{}"), STATUS_COMPLETE_ERR);
        let (code, _) = decode_strict_cap_failure(inst.output()).unwrap();
        assert_eq!(code, expected_code);
    }

    let wasm_caps = SsrCapabilityRegistry::new().register_wasm("orders.refusals.wasm", cap);
    for (resp, expected_code) in [(&ssr_429, "budget"), (&ssr_409, "conflict")] {
        let resp_clone = resp.clone();
        let transport: Arc<dyn SsrTransport> = Arc::new(ClosureHttpSsrTransport::new(move |_| {
            SsrHttpOutcome::Response(resp_clone.clone())
        }));

        let mut w_actor = InProcessActorEngine::new();
        let mut w_broker = InProcessBrokerEngine::new();
        let mut w_html = Vec::new();
        let w_rep = stream_page(
            &wasm_app.bundle,
            &SsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_capabilities(wasm_caps.clone()),
            &mut w_actor,
            &mut w_broker,
            Arc::clone(&transport),
            &mut w_html,
        )
        .unwrap();
        assert_eq!(w_rep.queries_failed, 1);
        let w_html_str = String::from_utf8(w_html).unwrap();
        assert!(w_html_str.contains(">ERR<"), "{w_html_str}");
        let w_replays = extract_replay_entries(&w_html_str);
        assert_eq!(w_replays.len(), 1);
        assert_eq!(w_replays[0]["kind"], json!("error"));
        assert_eq!(w_replays[0]["code"], json!(expected_code));

        let mut wa_out = VecAsyncOutput::new();
        let wa_rep = block_on_std(stream_page_async(
            &wasm_app.bundle,
            &AsyncSsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_capabilities(wasm_caps.clone()),
            Arc::new(SyncTransportAdapter::new(transport)),
            &mut wa_out,
        ))
        .unwrap();
        assert_eq!(wa_rep.queries_failed, 1);
        let wa_html = wa_out.into_string().unwrap();
        assert!(wa_html.contains(">ERR<"), "{wa_html}");
        let wa_replays = extract_replay_entries(&wa_html);
        assert_eq!(wa_replays.len(), 1);
        assert_eq!(wa_replays[0]["kind"], json!("error"));
        assert_eq!(wa_replays[0]["code"], json!(expected_code));
    }
}

#[test]
fn differential_parity_malformed_ambiguous_unmatched_and_unsupported_statuses() {
    let rules = vec![
        json!({
            "status": 200,
            "body_sha256": null,
            "headers": { "x-upstream-status": "200" },
            "verdict": "applied",
            "completion": { "tag": "ok", "variant": "Status200" }
        }),
        json!({
            "status": 200,
            "body_sha256": null,
            "headers": { "x-upstream-status": "404" },
            "verdict": "indeterminate",
            "completion": { "tag": "ok", "variant": "Status404" }
        }),
        json!({
            "status": 500,
            "body_sha256": null,
            "headers": {},
            "verdict": "applied",
            "completion": { "tag": "failed", "code": "unavailable" }
        }),
    ];
    let app = compile_lookup_parity_app(
        "orders.errors",
        Trust::TrustedHost,
        None,
        rules.clone(),
        ValueProfile::Complete,
    );
    let wasm_bytes = b"synthetic-v2-errors-orders-provider-wasm";
    let wasm_digest = sha256_hex(wasm_bytes);
    let wasm_app = compile_lookup_parity_app(
        "orders.errors.wasm",
        Trust::ConfinedWasm,
        Some(wasm_digest),
        rules,
        ValueProfile::Complete,
    );
    let ambig_app = compile_lookup_parity_app(
        "orders.ambig",
        Trust::TrustedHost,
        None,
        vec![
            json!({
                "status": 200,
                "body_sha256": null,
                "headers": {},
                "verdict": "applied",
                "completion": { "tag": "ok", "variant": "Status200" }
            }),
            json!({
                "status": 200,
                "body_sha256": null,
                "headers": {},
                "verdict": "applied",
                "completion": { "tag": "ok", "variant": "Status200" }
            }),
        ],
        ValueProfile::Complete,
    );
    let route = app
        .bundle
        .manifest
        .routes
        .iter()
        .find(|r| r.export.as_deref() == Some("inspect_order"))
        .unwrap()
        .clone();

    // 1. Malformed JSON body -> protocol error across SSR evaluator and confined WASM v2
    let bad_json_resp = SsrHttpResponse {
        status: 200,
        headers: vec![("x-upstream-status".to_owned(), "200".to_owned())],
        body: b"{not-valid-json".to_vec(),
    };
    assert!(matches!(
        resolve_neutral_query_response(&route, bad_json_resp.clone()),
        SsrQueryOutcome::Error { ref code, .. } if code == "protocol"
    ));

    // 2. Invalid UTF-8 bytes -> protocol error across SSR evaluator and confined WASM v2
    let bad_utf8_resp = SsrHttpResponse {
        status: 200,
        headers: vec![("x-upstream-status".to_owned(), "200".to_owned())],
        body: vec![0xff, 0xfe, 0x00, 0x80],
    };
    assert!(matches!(
        resolve_neutral_query_response(&route, bad_utf8_resp.clone()),
        SsrQueryOutcome::Error { ref code, .. } if code == "protocol"
    ));

    // 3. Unmatched status (HTTP 502) -> Core Web rejects, SSR evaluator returns ProtocolError (matched_count == 0)
    let offer_502 = TransportOffer {
        status: 502,
        headers: BTreeMap::new(),
        body: b"{}".to_vec(),
    };
    assert!(
        neutral_plans::evaluate(
            &app.checked_plan,
            &offer_502,
            &Completion::Ok(ast_tagged_value("Status200"))
        )
        .is_err()
    );
    let ssr_502 = SsrHttpResponse {
        status: 502,
        headers: Vec::new(),
        body: b"{}".to_vec(),
    };
    assert!(matches!(
        evaluate_neutral_response(&route, &ssr_502, None, None),
        NeutralEvalResult::ProtocolError {
            matched_count: 0,
            ..
        }
    ));
    assert!(matches!(
        resolve_neutral_query_response(&route, ssr_502.clone()),
        SsrQueryOutcome::Error { ref code, .. } if code == "protocol"
    ));

    // 3b. `verdict: "applied"` + `failed("unavailable")` -> rejected as `"protocol"`
    let ssr_500_applied_fail = SsrHttpResponse {
        status: 500,
        headers: Vec::new(),
        body: b"{}".to_vec(),
    };
    assert!(matches!(
        resolve_neutral_query_response(&route, ssr_500_applied_fail.clone()),
        SsrQueryOutcome::Error { ref code, .. } if code == "protocol"
    ));

    // 4. Completion variant mismatch (HTTP header says 200 -> expects Status200, payload says Status404)
    let offer_200 = TransportOffer {
        status: 200,
        headers: BTreeMap::from([("x-upstream-status".to_owned(), "200".to_owned())]),
        body: br#"{"tag":"Status404","value":{"code":"m","detail":"d"}}"#.to_vec(),
    };
    assert!(
        neutral_plans::evaluate(
            &app.checked_plan,
            &offer_200,
            &Completion::Ok(ast_tagged_value("Status404"))
        )
        .is_err()
    );
    let mismatch_resp = SsrHttpResponse {
        status: 200,
        headers: vec![("x-upstream-status".to_owned(), "200".to_owned())],
        body: br#"{"tag":"Status404","value":{"code":"m","detail":"d"}}"#.to_vec(),
    };
    assert!(matches!(
        resolve_neutral_query_response(&route, mismatch_resp),
        SsrQueryOutcome::Error { ref code, .. } if code == "protocol"
    ));

    // 5. Ambiguous evaluator rules (2 rules both match HTTP 200) -> Core Web & SSR reject as protocol error
    let mut ambiguous_route: RouteRule = route.clone();
    ambiguous_route.neutral_responses = vec![
        NeutralResponseRule {
            status: 200,
            body_sha256: None,
            headers: BTreeMap::new(),
            verdict: "applied".to_owned(),
            completion: NeutralResponseCompletion {
                tag: "ok".to_owned(),
                variant: Some("Status200".to_owned()),
                code: None,
            },
        },
        NeutralResponseRule {
            status: 200,
            body_sha256: None,
            headers: BTreeMap::new(),
            verdict: "applied".to_owned(),
            completion: NeutralResponseCompletion {
                tag: "ok".to_owned(),
                variant: Some("Status200".to_owned()),
                code: None,
            },
        },
    ];
    let ambig_plan = neutral_plans::parse(
        &json!({
            "schema_version": 2,
            "family": "transport",
            "audience": "orders-ambig",
            "destination": PARITY_ORIGIN,
            "transport": {
                "origin": PARITY_ORIGIN,
                "path": [{"kind": "literal", "value": "api"}, {"kind": "literal", "value": "invoke"}],
                "query": {},
                "method": "POST",
                "headers": {},
                "credential_headers": {},
                "credentials": "omit",
                "request_bytes": 0,
                "response_bytes": 0,
                "deadline_ms": 5000,
                "evaluator": {
                    "schema_version": 1,
                    "rules": [
                        { "status": 200, "body_sha256": null, "headers": {}, "verdict": "applied", "completion": { "tag": "ok", "variant": "Status200" } },
                        { "status": 200, "body_sha256": null, "headers": {}, "verdict": "applied", "completion": { "tag": "ok", "variant": "Status200" } }
                    ]
                }
            }
        })
        .to_string(),
    )
    .unwrap();
    let ok_200_offer = TransportOffer {
        status: 200,
        headers: BTreeMap::new(),
        body: br#"{"tag":"Status200","value":{"order_id":"1","label":"x"}}"#.to_vec(),
    };
    assert!(
        neutral_plans::evaluate(
            &ambig_plan,
            &ok_200_offer,
            &Completion::Ok(ast_tagged_value("Status200"))
        )
        .is_err()
    );
    let ok_200_ssr = SsrHttpResponse {
        status: 200,
        headers: Vec::new(),
        body: ok_200_offer.body.clone(),
    };
    assert!(matches!(
        evaluate_neutral_response(&ambiguous_route, &ok_200_ssr, None, None),
        NeutralEvalResult::ProtocolError {
            matched_count: 2,
            ..
        }
    ));
    assert!(matches!(
        resolve_neutral_query_response(&ambiguous_route, ok_200_ssr),
        SsrQueryOutcome::Error { ref code, .. } if code == "protocol"
    ));

    // 6. Confined WASM v2 declarative provider: malformed JSON, invalid UTF-8, bad envelope,
    //    missing status_header, and unsupported status without `default_variant`.
    let origin_id = *app.bundle.manifest.origins.get(PARITY_ORIGIN).unwrap();
    let strict_v2_plan = json!({
        "schema_version": 2,
        "ops": [{
            "op_id": 1,
            "operation": "inspect_order",
            "kind": "http",
            "origin_id": origin_id,
            "origin": PARITY_ORIGIN,
            "method": "POST",
            "credentials": 0,
            "path_template": "/api/invoke",
            "fixed_headers": [
                ["content-type", "application/json"],
                ["x-operation", "inspect_order"]
            ],
            "response_envelope": {
                "kind_field": ["kind"],
                "expected_kind": "response",
                "payload_path": ["response"],
                "status_header": "x-upstream-status",
                "body_path": ["response", "body"],
                "body_is_json_string": true
            },
            "status_variants": [
                { "status": 200, "variant": "Status200" }
            ],
            "max_response_bytes": 0
        }]
    })
    .to_string();
    let cap = DeclarativeHttpCapability::from_plan_json(strict_v2_plan)
        .unwrap()
        .with_wasm_bytes_digest(wasm_bytes)
        .with_allowed_imports(Vec::<String>::new());

    struct BadEnvelopeCase {
        label: &'static str,
        outer_status: u32,
        hdrs: Vec<(String, String)>,
        body: Vec<u8>,
        expected_code: &'static str,
    }
    let bad_cases = [
        BadEnvelopeCase {
            label: "malformed outer JSON",
            outer_status: 200,
            hdrs: vec![("x-upstream-status".to_owned(), "200".to_owned())],
            body: b"{broken".to_vec(),
            expected_code: "protocol",
        },
        BadEnvelopeCase {
            label: "invalid UTF-8",
            outer_status: 200,
            hdrs: vec![("x-upstream-status".to_owned(), "200".to_owned())],
            body: vec![0xff, 0xfe, 0x00],
            expected_code: "protocol",
        },
        BadEnvelopeCase {
            label: "wrong envelope kind",
            outer_status: 200,
            hdrs: vec![("x-upstream-status".to_owned(), "200".to_owned())],
            body: json!({ "kind": "error", "response": { "body": "{}" } })
                .to_string()
                .into_bytes(),
            expected_code: "protocol",
        },
        BadEnvelopeCase {
            label: "missing status_header",
            outer_status: 200,
            hdrs: Vec::new(),
            body: json!({ "kind": "response", "response": { "body": "{}" } })
                .to_string()
                .into_bytes(),
            expected_code: "protocol",
        },
        BadEnvelopeCase {
            label: "malformed inner JSON string",
            outer_status: 200,
            hdrs: vec![("x-upstream-status".to_owned(), "200".to_owned())],
            body: json!({ "kind": "response", "response": { "body": "{not-json" } })
                .to_string()
                .into_bytes(),
            expected_code: "protocol",
        },
        BadEnvelopeCase {
            label: "unsupported status 502 without default_variant",
            outer_status: 200,
            hdrs: vec![("x-upstream-status".to_owned(), "502".to_owned())],
            body: json!({ "kind": "response", "response": { "body": "{}" } })
                .to_string()
                .into_bytes(),
            expected_code: "unavailable",
        },
    ];

    for case in bad_cases {
        let mut inst = WasmCapGuard::new(cap.instantiate().unwrap());
        assert_eq!(inst.init_plan(cap.plan_json()), STATUS_OK);
        assert_eq!(inst.start(1, br#""ord-42""#), STATUS_NEED_TRANSPORT);
        let rc = inst.on_response_with_headers(case.outer_status, &case.hdrs, &case.body);
        assert_eq!(
            rc, STATUS_COMPLETE_ERR,
            "case {} must fail closed",
            case.label
        );
        let (code, _) = decode_strict_cap_failure(inst.output()).unwrap();
        assert_eq!(
            code, case.expected_code,
            "case {} code mismatch",
            case.label
        );
    }

    // 7. End-to-end sync `stream_page` & async `stream_page_async` verification for:
    //    (a) malformed JSON, (b) unmatched HTTP 502, (c) ambiguous evaluator rules, and
    //    (d) `verdict: "applied"` + `failed("unavailable")` -> ALL must fail closed as `"protocol"`!
    struct AsyncErrorProbeTrusted;
    impl AsyncSsrTrustedCapability for AsyncErrorProbeTrusted {
        fn invoke_async(
            &self,
            ctx: AsyncSsrTrustedContext,
        ) -> Pin<Box<dyn Future<Output = SsrQueryOutcome> + Send>> {
            Box::pin(async move {
                let mut req = SsrMediatedFetchRequest::post_json("/api/invoke", b"{}".to_vec());
                req.headers
                    .push(("x-operation".to_owned(), "inspect_order".to_owned()));
                let resp = match ctx.fetcher.fetch_async(req).await {
                    Ok(r) => r,
                    Err(e) => {
                        return SsrQueryOutcome::Error {
                            code: e.code().to_owned(),
                            message: e.to_string(),
                        };
                    }
                };
                if resp.status == 500 {
                    return SsrQueryOutcome::Error {
                        code: "unavailable".to_owned(),
                        message: "upstream 500".to_owned(),
                    };
                }
                match String::from_utf8(resp.body) {
                    Ok(body_text) => SsrQueryOutcome::OkJson(body_text),
                    Err(_) => SsrQueryOutcome::Error {
                        code: "protocol".to_owned(),
                        message: "invalid utf-8".to_owned(),
                    },
                }
            })
        }
    }

    let make_sync_probe_caps = |binding: &str| {
        SsrCapabilityRegistry::new().register_trusted_fn(binding, |ctx| {
            let mut req = SsrMediatedFetchRequest::post_json("/api/invoke", b"{}".to_vec());
            req.headers
                .push(("x-operation".to_owned(), "inspect_order".to_owned()));
            let resp = match ctx.fetcher.fetch(req) {
                Ok(r) => r,
                Err(e) => {
                    return SsrQueryOutcome::Error {
                        code: e.code().to_owned(),
                        message: e.to_string(),
                    };
                }
            };
            if resp.status == 500 {
                return SsrQueryOutcome::Error {
                    code: "unavailable".to_owned(),
                    message: "upstream 500".to_owned(),
                };
            }
            match String::from_utf8(resp.body) {
                Ok(body_text) => SsrQueryOutcome::OkJson(body_text),
                Err(_) => SsrQueryOutcome::Error {
                    code: "protocol".to_owned(),
                    message: "invalid utf-8".to_owned(),
                },
            }
        })
    };

    let sync_err_caps = make_sync_probe_caps("orders.errors");
    let async_err_caps =
        AsyncSsrCapabilityRegistry::new().register_trusted("orders.errors", AsyncErrorProbeTrusted);
    let sync_ambig_caps = make_sync_probe_caps("orders.ambig");
    let async_ambig_caps =
        AsyncSsrCapabilityRegistry::new().register_trusted("orders.ambig", AsyncErrorProbeTrusted);

    let e2e_protocol_cases: Vec<(
        &str,
        &SsrBundle,
        SsrCapabilityRegistry,
        AsyncSsrCapabilityRegistry,
        SsrHttpResponse,
    )> = vec![
        (
            "malformed JSON",
            &app.bundle,
            sync_err_caps.clone(),
            async_err_caps.clone(),
            bad_json_resp.clone(),
        ),
        (
            "unmatched HTTP 502",
            &app.bundle,
            sync_err_caps.clone(),
            async_err_caps.clone(),
            ssr_502,
        ),
        (
            "ambiguous evaluator rules",
            &ambig_app.bundle,
            sync_ambig_caps,
            async_ambig_caps,
            SsrHttpResponse {
                status: 200,
                headers: Vec::new(),
                body: ok_200_offer.body.clone(),
            },
        ),
        (
            "verdict applied + failed",
            &app.bundle,
            sync_err_caps,
            async_err_caps,
            ssr_500_applied_fail.clone(),
        ),
    ];

    for (label, bundle, s_caps, a_caps, resp) in e2e_protocol_cases {
        let resp_clone = resp.clone();
        let transport: Arc<dyn SsrTransport> = Arc::new(ClosureHttpSsrTransport::new(move |_| {
            SsrHttpOutcome::Response(resp_clone.clone())
        }));

        let mut actor = InProcessActorEngine::new();
        let mut broker = InProcessBrokerEngine::new();
        let mut html = Vec::new();
        let rep = stream_page(
            bundle,
            &SsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_capabilities(s_caps),
            &mut actor,
            &mut broker,
            Arc::clone(&transport),
            &mut html,
        )
        .unwrap();
        assert_eq!(rep.queries_failed, 1, "sync {label} must fail closed");
        let html_str = String::from_utf8(html).unwrap();
        assert!(html_str.contains(">ERR<"), "sync {label}: {html_str}");
        let replays = extract_replay_entries(&html_str);
        assert_eq!(replays.len(), 1, "sync {label}: {replays:?}");
        assert_eq!(replays[0]["kind"], json!("error"), "sync {label}");
        assert_eq!(replays[0]["code"], json!("protocol"), "sync {label}");

        let mut async_out = VecAsyncOutput::new();
        let async_rep = block_on_std(stream_page_async(
            bundle,
            &AsyncSsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_async_capabilities(a_caps),
            Arc::new(SyncTransportAdapter::new(transport)),
            &mut async_out,
        ))
        .unwrap();
        assert_eq!(
            async_rep.queries_failed, 1,
            "async {label} must fail closed"
        );
        let async_html = async_out.into_string().unwrap();
        assert!(async_html.contains(">ERR<"), "async {label}: {async_html}");
        let async_replays = extract_replay_entries(&async_html);
        assert_eq!(async_replays.len(), 1, "async {label}: {async_replays:?}");
        assert_eq!(async_replays[0]["kind"], json!("error"), "async {label}");
        assert_eq!(async_replays[0]["code"], json!("protocol"), "async {label}");
    }

    // Also verify confined WASM `DeclarativeHttpCapability` through sync `stream_page` &
    // `stream_page_async` on malformed JSON AND `verdict: "applied"` + `failed("unavailable")` -> `"protocol"`!
    // Use a valid v2 envelope with logical status 500 (unmapped in `status_variants`, no `default_variant`)
    // so `GatewayEngine` genuinely emits `FailureCode::Unavailable` (`"unavailable"`) and
    // `evaluate_neutral_response` exercises the `Matched(rule) if rule.verdict == "applied"` rejection branch.
    let ssr_500_applied_fail_envelope = SsrHttpResponse {
        status: 500,
        headers: vec![("x-upstream-status".to_owned(), "500".to_owned())],
        body: json!({ "kind": "response", "response": { "body": "{}" } })
            .to_string()
            .into_bytes(),
    };
    {
        let mut inst = WasmCapGuard::new(cap.instantiate().unwrap());
        assert_eq!(inst.init_plan(cap.plan_json()), STATUS_OK);
        assert_eq!(inst.start(1, br#""ord-42""#), STATUS_NEED_TRANSPORT);
        assert_eq!(
            inst.on_response_with_headers(
                u32::from(ssr_500_applied_fail_envelope.status),
                &ssr_500_applied_fail_envelope.headers,
                &ssr_500_applied_fail_envelope.body,
            ),
            STATUS_COMPLETE_ERR
        );
        let (cap_code, _) = decode_strict_cap_failure(inst.output()).unwrap();
        assert_eq!(
            cap_code, "unavailable",
            "valid envelope with unmapped logical status 500 must emit unavailable from GatewayEngine"
        );
    }
    let wasm_err_caps = SsrCapabilityRegistry::new().register_wasm("orders.errors.wasm", cap);
    for (label, resp, require_applied_verdict_msg) in [
        ("confined_wasm malformed JSON", bad_json_resp, false),
        (
            "confined_wasm verdict applied + failed",
            ssr_500_applied_fail_envelope,
            true,
        ),
    ] {
        let resp_clone = resp.clone();
        let transport: Arc<dyn SsrTransport> = Arc::new(ClosureHttpSsrTransport::new(move |_| {
            SsrHttpOutcome::Response(resp_clone.clone())
        }));

        let mut w_actor = InProcessActorEngine::new();
        let mut w_broker = InProcessBrokerEngine::new();
        let mut w_html = Vec::new();
        let w_rep = stream_page(
            &wasm_app.bundle,
            &SsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_capabilities(wasm_err_caps.clone()),
            &mut w_actor,
            &mut w_broker,
            Arc::clone(&transport),
            &mut w_html,
        )
        .unwrap();
        assert_eq!(w_rep.queries_failed, 1, "sync {label} must fail closed");
        let w_html_str = String::from_utf8(w_html).unwrap();
        assert!(w_html_str.contains(">ERR<"), "sync {label}: {w_html_str}");
        let w_replays = extract_replay_entries(&w_html_str);
        assert_eq!(w_replays.len(), 1, "sync {label}: {w_replays:?}");
        assert_eq!(w_replays[0]["kind"], json!("error"), "sync {label}");
        assert_eq!(w_replays[0]["code"], json!("protocol"), "sync {label}");
        if require_applied_verdict_msg {
            assert!(
                w_replays[0]["message"]
                    .as_str()
                    .unwrap_or("")
                    .contains("applied verdict"),
                "sync {label} must exercise applied-verdict rejection branch: {:?}",
                w_replays[0]
            );
        }

        let mut wa_out = VecAsyncOutput::new();
        let wa_rep = block_on_std(stream_page_async(
            &wasm_app.bundle,
            &AsyncSsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_capabilities(wasm_err_caps.clone()),
            Arc::new(SyncTransportAdapter::new(transport)),
            &mut wa_out,
        ))
        .unwrap();
        assert_eq!(wa_rep.queries_failed, 1, "async {label} must fail closed");
        let wa_html = wa_out.into_string().unwrap();
        assert!(wa_html.contains(">ERR<"), "async {label}: {wa_html}");
        let wa_replays = extract_replay_entries(&wa_html);
        assert_eq!(wa_replays.len(), 1, "async {label}: {wa_replays:?}");
        assert_eq!(wa_replays[0]["kind"], json!("error"), "async {label}");
        assert_eq!(wa_replays[0]["code"], json!("protocol"), "async {label}");
        if require_applied_verdict_msg {
            assert!(
                wa_replays[0]["message"]
                    .as_str()
                    .unwrap_or("")
                    .contains("applied verdict"),
                "async {label} must exercise applied-verdict rejection branch: {:?}",
                wa_replays[0]
            );
        }
    }
}

#[test]
fn differential_parity_exact_64bit_int_and_decimal_numeric_lexemes() {
    let source = r#"
app "Numeric Lexeme Parity" {
  layout shell;

  type SeqInt = integer { bits: 64; signed: true; };
  type ExactRate = decimal { precision: 24; scale: 14; };

  record LedgerRow {
    seq_hi: SeqInt;
    seq_lo: SeqInt;
    exact_rate: ExactRate;
    json_decimal: number;
    label: text;
  }
  union LedgerReply {
    Status200(LedgerRow);
  }

  capability fetch_ledger query(text) -> LedgerReply;

  fn show_row(r: LedgerReply) -> text = match (r) {
    Status200(row) => row.label + "|" + text(row.seq_hi) + "|" + text(row.seq_lo) + "|" + text(row.exact_rate);
  };

  actor ledger {
    uses fetch_ledger;
    state zero_seq: SeqInt = "0";
    state zero_rate: ExactRate = "0.00000000000000";
    resource data: LedgerReply = fetch_ledger("acct-1");
    view {
      <section>
        {#if has_value(data.data)}
          <p class="ledger-ok">{show_row(value_or(data.data, LedgerReply::Status200(LedgerRow { seq_hi: zero_seq, seq_lo: zero_seq, exact_rate: zero_rate, json_decimal: 0, label: "" })))}</p>
        {:else}
          <p class="loading">loading</p>
        {/if}
      </section>
    }
  }
}
"#;

    let inv_plan = json!({
        "schema_version": 1,
        "family": "invocation",
        "audience": "current_invocation",
        "destination": "host:invocation"
    });
    let inv_digest = sha256_hex(&serde_json::to_vec(&inv_plan).unwrap());
    let plan_json = json!({
        "schema_version": 2,
        "family": "transport",
        "audience": "ledger-api",
        "destination": PARITY_ORIGIN,
        "transport": {
            "origin": PARITY_ORIGIN,
            "path": [{"kind": "literal", "value": "api"}, {"kind": "literal", "value": "invoke"}],
            "query": {},
            "method": "POST",
            "headers": { "content-type": { "kind": "fixed", "value": "application/json" } },
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 0,
            "response_bytes": 0,
            "deadline_ms": 5000,
            "evaluator": {
                "schema_version": 1,
                "rules": [{
                    "status": 200,
                    "body_sha256": null,
                    "headers": {},
                    "verdict": "applied",
                    "completion": { "tag": "ok", "variant": "Status200" }
                }]
            }
        }
    });
    let checked_plan = neutral_plans::parse(&plan_json.to_string()).unwrap();
    let plan_digest = checked_plan.digest().to_owned();
    let checked_plans = BTreeMap::from([(plan_digest.clone(), checked_plan)]);

    let wasm_bytes = b"numeric-lexeme-v2-wasm";
    let wasm_digest = sha256_hex(wasm_bytes);
    let ports = vec![
        json!({"id":"pn.identity","direction":"ingress","family":"identity","schema":{"kind":"text"}}),
        json!({"id":"pn.completion","direction":"ingress","family":"completion","schema":{"kind":"bool"}}),
        json!({"id":"request","direction":"egress","family":"transport","schema":{"kind":"text"}}),
        json!({"id":"response","direction":"ingress","family":"transport","schema":{"kind":"text"}}),
    ];
    let grants = json!({
        "pn.identity": {"direction":"ingress","family":"identity","audience":"current_invocation","destination":"host:invocation","plan_digest":&inv_digest},
        "pn.completion": {"direction":"ingress","family":"completion","audience":"current_invocation","destination":"host:invocation","plan_digest":&inv_digest},
        "request": {"direction":"egress","family":"transport","audience":"ledger-api","destination":PARITY_ORIGIN,"plan_digest":&plan_digest},
        "response": {"direction":"ingress","family":"transport","audience":"ledger-api","destination":PARITY_ORIGIN,"plan_digest":&plan_digest}
    });
    let raw_contract: NeutralContract = serde_json::from_value(json!({
        "schema_version": 2,
        "abi": "pn2",
        "codec": "pn_value1",
        "schemas": {
            "SeqInt": { "kind": "scalar", "scalar": { "kind": "integer", "bits": 64, "signed": true } },
            "ExactRate": { "kind": "scalar", "scalar": { "kind": "decimal", "precision": 24, "scale": 14 } },
            "LedgerRow": {
                "kind": "record",
                "fields": {
                    "seq_hi": { "kind": "named", "name": "SeqInt" },
                    "seq_lo": { "kind": "named", "name": "SeqInt" },
                    "exact_rate": { "kind": "named", "name": "ExactRate" },
                    "json_decimal": { "kind": "number" },
                    "label": { "kind": "text" }
                }
            },
            "LedgerReply": {
                "kind": "union",
                "variants": {
                    "Status200": { "kind": "named", "name": "LedgerRow" }
                }
            }
        },
        "operations": {
            "fetch_ledger": {
                "kind": "query",
                "input": { "kind": "text" },
                "output": { "kind": "named", "name": "LedgerReply" },
                "ports": &ports,
                "limits": NeutralLimits::default(),
                "errors": "host_failure1",
                "retry": "no_automatic_retry"
            }
        }
    }))
    .unwrap();
    let checked_contract = neutral_contract::validate(raw_contract.clone()).unwrap();
    let contract_digest = checked_contract.digest();
    let contracts_map = BTreeMap::from([(contract_digest.clone(), checked_contract)]);
    let manifest: NeutralManifest = serde_json::from_value(json!({
        "schema_version": 1,
        "id": "ledger.wasm",
        "abi": "pn2",
        "codec": "pn_value1",
        "delivery": Delivery::Runtime,
        "trust": Trust::ConfinedWasm,
        "instance_scope": "invocation",
        "implementation_digest": &wasm_digest,
        "source_digest": &wasm_digest,
        "allowed_imports": [],
        "configuration": {
            "contract_digest": &contract_digest,
            "schema": { "kind": "bool" },
            "custody": "browser",
            "value": { "tag": "bool", "value": false }
        },
        "exports": {
            "fetch_ledger": {
                "contract_digest": &contract_digest,
                "operation": "fetch_ledger",
                "ports": &grants
            }
        }
    }))
    .unwrap();
    let checked_binding = neutral_binding::validate(manifest.clone(), &contracts_map).unwrap();
    let inputs = NeutralInputs::validate(NeutralPackage {
        schema_version: 1,
        contracts: BTreeMap::from([(contract_digest.clone(), raw_contract)]),
        bindings: BTreeMap::from([("ledger.wasm".into(), manifest)]),
    })
    .unwrap();
    let approval: boundary::Policy = serde_json::from_value(json!({
        "schema_version": 2,
        "bindings": {
            "ledger.wasm": {
                "digest": checked_binding.digest(),
                "delivery": Delivery::Runtime,
                "trust": Trust::ConfinedWasm,
                "exports": {
                    "fetch_ledger": {
                        "contract_digest": &contract_digest,
                        "operation": "fetch_ledger",
                        "kind": "query",
                        "limits": NeutralLimits::default(),
                        "ports": &grants
                    }
                }
            }
        },
        "actors": {
            "ledger": { "fetch_ledger": { "binding": "ledger.wasm", "export": "fetch_ledger" } }
        }
    }))
    .unwrap();
    let policy = WodgetPolicy::from_value(json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "scalars": {
            "SeqInt": { "kind": "integer", "bits": 64, "signed": true },
            "ExactRate": { "kind": "decimal", "precision": 24, "scale": 14 }
        },
        "records": {
            "LedgerRow": {
                "seq_hi": { "record": "SeqInt" },
                "seq_lo": { "record": "SeqInt" },
                "exact_rate": { "record": "ExactRate" },
                "json_decimal": "number",
                "label": "text"
            }
        },
        "unions": {
            "LedgerReply": {
                "Status200": { "record": "LedgerRow" }
            }
        },
        "actors": { "ledger": { "reads": [], "uses": ["fetch_ledger"] } },
        "operations": {
            "fetch_ledger": {
                "kind": "query",
                "input": "text",
                "output": { "record": "LedgerReply" },
                "binding": "fetch_ledger"
            }
        },
        "providers": {
            "fetch_ledger": {
                "transport": "neutral",
                "configuration": { "binding": "ledger.wasm", "export": "fetch_ledger" }
            }
        }
    }))
    .unwrap();

    let rt_dir = make_stub_runtime_dir("lexeme");
    let wasm_bundle = compile_wasm_neutral(
        source,
        &policy,
        Profile::Uix1,
        &inputs,
        &approval,
        &WasmEmitOptions {
            enable_ssr: true,
            value_profile: Some(ValueProfile::Complete),
            neutral_plans: checked_plans,
            runtime_dir: Some(rt_dir.clone()),
            ..WasmEmitOptions::default()
        },
    )
    .unwrap();
    let _ = std::fs::remove_dir_all(&rt_dir);
    let bundle = SsrBundle::from_wasm_bundle(&wasm_bundle).unwrap();
    let origin_id = *bundle.manifest.origins.get(PARITY_ORIGIN).unwrap();
    let route = bundle.manifest.routes[0].clone();

    // Exact 64-bit integers beyond 2^53 (IEEE-754 double would round 9007199254740993 -> 9007199254740992!),
    // exact Decimal scalar, AND high-precision JSON decimal number lexeme!
    let inner_exact = r#"{"seq_hi":9007199254740993,"seq_lo":-9007199254740993,"exact_rate":"123456.78901234567890","json_decimal":123456.78901234567890,"label":"EXACT_LEXEME"}"#;
    let direct_tagged = format!(r#"{{"tag":"Status200","value":{inner_exact}}}"#);

    // 1. SSR neutral evaluator preserves exact raw JSON lexemes byte-for-byte
    let direct_out = resolve_neutral_query_response(
        &route,
        SsrHttpResponse {
            status: 200,
            headers: Vec::new(),
            body: direct_tagged.as_bytes().to_vec(),
        },
    );
    assert_eq!(direct_out, SsrQueryOutcome::OkJson(direct_tagged.clone()));

    // 2. Confined WASM v2 declarative provider preserves exact numeric lexemes through envelope decoding
    let env_body =
        format!(r#"{{"kind":"response","response":{{"status":200,"body":{inner_exact}}}}}"#);
    let v2_plan = json!({
        "schema_version": 2,
        "ops": [{
            "op_id": 1,
            "operation": "fetch_ledger",
            "kind": "http",
            "origin_id": origin_id,
            "origin": PARITY_ORIGIN,
            "method": "POST",
            "credentials": 0,
            "path_template": "/api/invoke",
            "fixed_headers": [["content-type", "application/json"]],
            "response_envelope": {
                "kind_field": ["kind"],
                "expected_kind": "response",
                "status_path": ["response", "status"],
                "body_path": ["response", "body"],
                "body_is_json_string": false
            },
            "status_variants": [{ "status": 200, "variant": "Status200" }],
            "max_response_bytes": 0
        }]
    })
    .to_string();

    let cap = DeclarativeHttpCapability::from_plan_json(v2_plan)
        .unwrap()
        .with_wasm_bytes_digest(wasm_bytes)
        .with_allowed_imports(Vec::<String>::new());
    {
        let mut inst = WasmCapGuard::new(cap.instantiate().unwrap());
        assert_eq!(inst.init_plan(cap.plan_json()), STATUS_OK);
        assert_eq!(inst.start(1, br#""acct-1""#), STATUS_NEED_TRANSPORT);
        assert_eq!(
            inst.on_response(200, env_body.as_bytes()),
            STATUS_COMPLETE_OK
        );
        let out_text = std::str::from_utf8(inst.output()).unwrap();
        assert!(
            out_text.contains("9007199254740993"),
            "positive 64-bit int lexeme lost: {out_text}"
        );
        assert!(
            out_text.contains("-9007199254740993"),
            "negative 64-bit int lexeme lost: {out_text}"
        );
        assert!(
            out_text.contains("123456.78901234567890"),
            "decimal lexeme lost: {out_text}"
        );
    }

    // 3. End-to-end sync `stream_page` & async `stream_page_async` preserve exact lexemes into hydration replay
    let caps = SsrCapabilityRegistry::new().register_wasm("ledger.wasm", cap);
    let env_for_t = env_body.into_bytes();
    let transport: Arc<dyn SsrTransport> = Arc::new(ClosureHttpSsrTransport::new(move |_| {
        SsrHttpOutcome::Response(SsrHttpResponse {
            status: 200,
            headers: Vec::new(),
            body: env_for_t.clone(),
        })
    }));

    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut html = Vec::new();
    let rep = stream_page(
        &bundle,
        &SsrRequest::new("/", "")
            .with_deadline_ms(1_500)
            .with_capabilities(caps.clone()),
        &mut actor,
        &mut broker,
        Arc::clone(&transport),
        &mut html,
    )
    .unwrap();
    assert_eq!(rep.queries_completed, 1);
    let html_str = String::from_utf8(html).unwrap();
    let expected_rendered =
        ">EXACT_LEXEME|9007199254740993|-9007199254740993|123456.78901234567890<";
    assert!(
        html_str.contains(expected_rendered),
        "sync actor-VM did not preserve exact 64-bit int & decimal scalar rendering ({expected_rendered}): {html_str}"
    );
    let replays = extract_replay_entries(&html_str);
    assert_eq!(replays.len(), 1);
    let payload_str = replays[0]["payload"].as_str().unwrap();
    assert!(
        payload_str.contains(r#""seq_hi":9007199254740993"#)
            && payload_str.contains(r#""seq_lo":-9007199254740993"#)
            && payload_str.contains(r#""exact_rate":"123456.78901234567890""#)
            && payload_str.contains(r#""json_decimal":123456.78901234567890"#),
        "sync replay lost exact numeric lexemes: {payload_str}"
    );

    let mut async_out = VecAsyncOutput::new();
    let async_rep = block_on_std(stream_page_async(
        &bundle,
        &AsyncSsrRequest::new("/", "")
            .with_deadline_ms(1_500)
            .with_capabilities(caps),
        Arc::new(SyncTransportAdapter::new(transport)),
        &mut async_out,
    ))
    .unwrap();
    assert_eq!(async_rep.queries_completed, 1);
    let async_html = async_out.into_string().unwrap();
    assert!(
        async_html.contains(expected_rendered),
        "async actor-VM did not preserve exact 64-bit int & decimal scalar rendering ({expected_rendered}): {async_html}"
    );
    let async_replays = extract_replay_entries(&async_html);
    let async_payload = async_replays[0]["payload"].as_str().unwrap();
    assert!(
        async_payload.contains(r#""seq_hi":9007199254740993"#)
            && async_payload.contains(r#""seq_lo":-9007199254740993"#)
            && async_payload.contains(r#""exact_rate":"123456.78901234567890""#)
            && async_payload.contains(r#""json_decimal":123456.78901234567890"#),
        "async replay lost exact numeric lexemes: {async_payload}"
    );
}
