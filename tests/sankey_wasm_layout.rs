//! End-to-end deterministic Rust tests and real headless Chromium CDP tests for
//! the Confined-WASM Sankey Layout sample (`examples/sankey-wasm-layout/`).
//!
//! Deterministic checks:
//!   cargo test --locked --test sankey_wasm_layout
//!
//! Real headless Chromium CDP E2E + all 5 security negative controls:
//!   cargo test --locked --test sankey_wasm_layout -- --ignored --nocapture

use fetch_boundary_checked::{
    authority::{Atom, Owner},
    dispatch::Request,
    mediation::{Command, Frame, Observation, execute},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    env, fs,
    io::{Read, Write},
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Command as ProcessCommand, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use wodget::{
    boundary::admission as boundary,
    check::Policy as WodgetPolicy,
    providers::neutral::{
        abi::{Delivery, Trust},
        admission::{Inputs as NeutralInputs, Package as NeutralPackage},
        binding::{self as neutral_binding, Manifest as NeutralManifest},
        contract::{
            self as neutral_contract, Contract as NeutralContract, Limits as NeutralLimits,
        },
        fetch_profile::Status as FetchProfileStatus,
        plans as neutral_plans,
    },
    source_files,
    wasm::{
        ValueProfile, WIR_MAGIC, WasmBundle, WasmEmitOptions, compile_wasm_neutral_linked,
        ir_encode::WIR_STORE_SCHEMA_VERSION,
    },
    web::profile::Profile,
};

const WASI_SHIM_IMPORTS: &[&str] = &[
    "wasi_snapshot_preview1.environ_get",
    "wasi_snapshot_preview1.environ_sizes_get",
    "wasi_snapshot_preview1.fd_write",
    "wasi_snapshot_preview1.proc_exit",
];

/// Minimal valid 29-byte WebAssembly module importing `env.fetch : () -> ()`.
/// Must be rejected by `WebAssembly.Module.imports(mod)` before instantiation.
const MALICIOUS_ENV_FETCH_WASM: &[u8] = &[
    0x00, 0x61, 0x73, 0x6d, // \0asm
    0x01, 0x00, 0x00, 0x00, // version 1
    0x01, 0x04, 0x01, 0x60, 0x00, 0x00, // type section: () -> ()
    0x02, 0x0d, 0x01, // import section: 1 import
    0x03, b'e', b'n', b'v', // module "env"
    0x05, b'f', b'e', b't', b'c', b'h', // name "fetch"
    0x00, 0x00, // func, typeidx 0
];

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn strip_js_comments(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut chars = source.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '/' && chars.peek() == Some(&'/') {
            for next in chars.by_ref() {
                if next == '\n' {
                    out.push('\n');
                    break;
                }
            }
        } else if c == '/' && chars.peek() == Some(&'*') {
            chars.next();
            while let Some(next) = chars.next() {
                if next == '*' && chars.peek() == Some(&'/') {
                    chars.next();
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn unique_temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = env::temp_dir().join(format!(
        "wodget-sankey-wasm-{label}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Builds a tiny, valid, zero-import WebAssembly 1.0 module implementing the
/// 6-export local-only WASM Capability ABI v1 (`memory`, `cap_abi_version`,
/// `cap_input_ptr`, `cap_output_ptr`, `cap_output_len`, `cap_start`,
/// `cap_dispose`).
///
/// `cap_start` sets the output buffer to `start_payload` and returns `start_rc`:
/// - `1` (`STATUS_NEED_TRANSPORT`) -> rogue transport negative test
/// - `2` (`STATUS_COMPLETE_OK`)    -> schema mismatch (`b"{}"`) or stub test
fn build_local_cap_wasm(start_rc: i32, start_payload: &[u8]) -> Vec<u8> {
    fn uleb(mut v: u32, out: &mut Vec<u8>) {
        loop {
            let mut b = (v & 0x7f) as u8;
            v >>= 7;
            if v != 0 {
                b |= 0x80;
            }
            out.push(b);
            if v == 0 {
                break;
            }
        }
    }
    fn sleb(mut v: i32, out: &mut Vec<u8>) {
        loop {
            let b = (v & 0x7f) as u8;
            v >>= 7;
            let done = (v == 0 && (b & 0x40) == 0) || (v == -1 && (b & 0x40) != 0);
            out.push(if done { b } else { b | 0x80 });
            if done {
                break;
            }
        }
    }
    fn push_sec(out: &mut Vec<u8>, id: u8, payload: &[u8]) {
        out.push(id);
        uleb(payload.len() as u32, out);
        out.extend_from_slice(payload);
    }
    fn push_body(code: &mut Vec<u8>, instrs: &[u8]) {
        let mut body = vec![0x00]; // 0 locals
        body.extend_from_slice(instrs);
        body.push(0x0b); // end
        uleb(body.len() as u32, code);
        code.extend_from_slice(&body);
    }

    let mut wasm = vec![0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00];

    // Type section (id=1): 0: ()->i32, 1: (i32)->i32, 2: (i32,i32)->i32
    let types = vec![
        0x03, 0x60, 0x00, 0x01, 0x7f, 0x60, 0x01, 0x7f, 0x01, 0x7f, 0x60, 0x02, 0x7f, 0x7f, 0x01,
        0x7f,
    ];
    push_sec(&mut wasm, 1, &types);

    // Function section (id=3): 6 functions
    let funcs = vec![0x06, 0, 1, 0, 0, 2, 0];
    push_sec(&mut wasm, 3, &funcs);

    // Memory section (id=5): 1 memory, min 2 pages (128 KiB)
    push_sec(&mut wasm, 5, &[0x01, 0x00, 0x02]);

    // Global section (id=6): 2 mutable i32 globals (out_ptr, out_len)
    let globals = vec![
        0x02, 0x7f, 0x01, 0x41, 0x00, 0x0b, 0x7f, 0x01, 0x41, 0x00, 0x0b,
    ];
    push_sec(&mut wasm, 6, &globals);

    // Export section (id=7): memory + 6 local-only ABI v1 functions (0 imports!)
    let exports_spec: [(&str, u8, u32); 7] = [
        ("memory", 0x02, 0),
        ("cap_abi_version", 0x00, 0),
        ("cap_input_ptr", 0x00, 1),
        ("cap_output_ptr", 0x00, 2),
        ("cap_output_len", 0x00, 3),
        ("cap_start", 0x00, 4),
        ("cap_dispose", 0x00, 5),
    ];
    let mut exports = vec![exports_spec.len() as u8];
    for &(name, kind, idx) in &exports_spec {
        uleb(name.len() as u32, &mut exports);
        exports.extend_from_slice(name.as_bytes());
        exports.push(kind);
        uleb(idx, &mut exports);
    }
    push_sec(&mut wasm, 7, &exports);

    // Code section (id=10)
    let mut code = vec![0x06];
    push_body(&mut code, &[0x41, 0x01]); // cap_abi_version -> 1
    let mut input_ptr_ins = vec![0x41];
    sleb(0x10000, &mut input_ptr_ins);
    push_body(&mut code, &input_ptr_ins); // cap_input_ptr -> 0x10000
    push_body(&mut code, &[0x23, 0x00]); // cap_output_ptr -> global 0
    push_body(&mut code, &[0x23, 0x01]); // cap_output_len -> global 1

    let mut start_ins = Vec::new();
    start_ins.push(0x41);
    sleb(0x1000, &mut start_ins);
    start_ins.extend_from_slice(&[0x24, 0x00]); // global.set 0 (out_ptr)
    start_ins.push(0x41);
    sleb(start_payload.len() as i32, &mut start_ins);
    start_ins.extend_from_slice(&[0x24, 0x01]); // global.set 1 (out_len)
    start_ins.push(0x41);
    sleb(start_rc, &mut start_ins);
    push_body(&mut code, &start_ins); // cap_start

    push_body(&mut code, &[0x41, 0x00]); // cap_dispose -> 0
    push_sec(&mut wasm, 10, &code);

    // Data section (id=11): active segment at 0x1000
    let mut data = vec![0x01, 0x00, 0x41];
    sleb(0x1000, &mut data);
    data.push(0x0b);
    uleb(start_payload.len() as u32, &mut data);
    data.extend_from_slice(start_payload);
    push_sec(&mut wasm, 11, &data);

    wasm
}

fn build_sankey_neutral_admission(
    origin: &str,
    sankey_wasm_digest: &str,
    gateway_wasm_digest: &str,
) -> (
    NeutralInputs,
    boundary::Policy,
    BTreeMap<String, neutral_plans::CheckedPlan>,
) {
    let inv_plan = json!({
        "schema_version": 1,
        "family": "invocation",
        "audience": "current_invocation",
        "destination": "host:invocation"
    });
    let inv_digest = sha256_hex(&serde_json::to_vec(&inv_plan).unwrap());

    let scenario_plan_json = json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "sankey-scenario-api",
        "destination": origin,
        "transport": {
            "origin": origin,
            "path": [
                {"kind": "literal", "value": "api"},
                {"kind": "literal", "value": "sankey"},
                {"kind": "literal", "value": "scenario"}
            ],
            "query": {},
            "method": "POST",
            "headers": {
                "content-type": {"kind": "fixed", "value": "application/json"}
            },
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 4096,
            "response_bytes": 262144,
            "deadline_ms": 5000,
            "evaluator": {
                "schema_version": 1,
                "rules": [
                    {
                        "status": 200,
                        "body_sha256": null,
                        "headers": {},
                        "verdict": "applied",
                        "completion": {"tag": "ok", "variant": null}
                    }
                ]
            }
        }
    });
    let checked_scenario_plan = neutral_plans::parse(&scenario_plan_json.to_string()).unwrap();
    let scenario_plan_digest = checked_scenario_plan.digest().to_owned();

    let scenario_contract: NeutralContract = serde_json::from_value(json!({
        "schema_version": 1,
        "abi": "pn2",
        "codec": "pn_value1",
        "schemas": {
            "ScenarioQuery": {
                "kind": "record",
                "fields": {
                    "dataset_id": {"kind": "text"},
                    "scenario_id": {"kind": "text"}
                }
            },
            "StageMeta": {
                "kind": "record",
                "fields": {
                    "index": {"kind": "number"},
                    "label": {"kind": "text"},
                    "sublabel": {"kind": "text"}
                }
            },
            "SankeyRawNode": {
                "kind": "record",
                "fields": {
                    "id": {"kind": "text"},
                    "label": {"kind": "text"},
                    "stage": {"kind": "number"},
                    "group": {"kind": "text"}
                }
            },
            "SankeyRawLink": {
                "kind": "record",
                "fields": {
                    "id": {"kind": "text"},
                    "source": {"kind": "text"},
                    "target": {"kind": "text"},
                    "value": {"kind": "number"}
                }
            },
            "RawScenario": {
                "kind": "record",
                "fields": {
                    "dataset_id": {"kind": "text"},
                    "dataset_title": {"kind": "text"},
                    "scenario_id": {"kind": "text"},
                    "scenario_title": {"kind": "text"},
                    "scenario_summary": {"kind": "text"},
                    "unit": {"kind": "text"},
                    "stages": {"kind": "list", "item": {"kind": "named", "name": "StageMeta"}},
                    "nodes": {"kind": "list", "item": {"kind": "named", "name": "SankeyRawNode"}},
                    "links": {"kind": "list", "item": {"kind": "named", "name": "SankeyRawLink"}}
                }
            }
        },
        "operations": {
            "load_scenario": {
                "kind": "query",
                "input": {"kind": "named", "name": "ScenarioQuery"},
                "output": {"kind": "named", "name": "RawScenario"},
                "ports": [
                    {"id": "pn.identity", "direction": "ingress", "family": "identity", "schema": {"kind": "text"}},
                    {"id": "pn.completion", "direction": "ingress", "family": "completion", "schema": {"kind": "bool"}},
                    {"id": "request", "direction": "egress", "family": "transport", "schema": {"kind": "text"}},
                    {"id": "response", "direction": "ingress", "family": "transport", "schema": {"kind": "text"}}
                ],
                "limits": NeutralLimits::default(),
                "errors": "host_failure1",
                "retry": "no_automatic_retry"
            }
        }
    }))
    .unwrap();
    let checked_scenario_contract = neutral_contract::validate(scenario_contract.clone()).unwrap();
    let scenario_contract_digest = checked_scenario_contract.digest();

    let layout_contract: NeutralContract = serde_json::from_value(json!({
        "schema_version": 1,
        "abi": "pn2",
        "codec": "pn_value1",
        "schemas": {
            "SankeyRawNode": {
                "kind": "record",
                "fields": {
                    "id": {"kind": "text"},
                    "label": {"kind": "text"},
                    "stage": {"kind": "number"},
                    "group": {"kind": "text"}
                }
            },
            "SankeyRawLink": {
                "kind": "record",
                "fields": {
                    "id": {"kind": "text"},
                    "source": {"kind": "text"},
                    "target": {"kind": "text"},
                    "value": {"kind": "number"}
                }
            },
            "SankeyLayoutInput": {
                "kind": "record",
                "fields": {
                    "width": {"kind": "number"},
                    "height": {"kind": "number"},
                    "node_width": {"kind": "number"},
                    "node_padding": {"kind": "number"},
                    "iterations": {"kind": "number"},
                    "nodes": {"kind": "list", "item": {"kind": "named", "name": "SankeyRawNode"}},
                    "links": {"kind": "list", "item": {"kind": "named", "name": "SankeyRawLink"}}
                }
            },
            "SankeyNodeBox": {
                "kind": "record",
                "fields": {
                    "id": {"kind": "text"},
                    "stage": {"kind": "number"},
                    "value": {"kind": "number"},
                    "x": {"kind": "number"},
                    "y": {"kind": "number"},
                    "w": {"kind": "number"},
                    "h": {"kind": "number"},
                    "upstream_ids": {"kind": "list", "item": {"kind": "text"}},
                    "downstream_ids": {"kind": "list", "item": {"kind": "text"}}
                }
            },
            "SankeyLinkRibbon": {
                "kind": "record",
                "fields": {
                    "id": {"kind": "text"},
                    "source": {"kind": "text"},
                    "target": {"kind": "text"},
                    "value": {"kind": "number"},
                    "stroke_width": {"kind": "number"},
                    "y0": {"kind": "number"},
                    "y1": {"kind": "number"},
                    "path_d": {"kind": "text"}
                }
            },
            "SankeyLayoutOutput": {
                "kind": "record",
                "fields": {
                    "nodes": {"kind": "list", "item": {"kind": "named", "name": "SankeyNodeBox"}},
                    "links": {"kind": "list", "item": {"kind": "named", "name": "SankeyLinkRibbon"}}
                }
            }
        },
        "operations": {
            "compute_sankey": {
                "kind": "query",
                "input": {"kind": "named", "name": "SankeyLayoutInput"},
                "output": {"kind": "named", "name": "SankeyLayoutOutput"},
                "ports": [
                    {"id": "pn.identity", "direction": "ingress", "family": "identity", "schema": {"kind": "text"}},
                    {"id": "pn.completion", "direction": "ingress", "family": "completion", "schema": {"kind": "bool"}}
                ],
                "limits": NeutralLimits::default(),
                "errors": "host_failure1",
                "retry": "no_automatic_retry"
            }
        }
    }))
    .unwrap();
    let checked_layout_contract = neutral_contract::validate(layout_contract.clone()).unwrap();
    let layout_contract_digest = checked_layout_contract.digest();

    let scenario_grants = json!({
        "pn.identity": {
            "direction": "ingress",
            "family": "identity",
            "audience": "current_invocation",
            "destination": "host:invocation",
            "plan_digest": &inv_digest
        },
        "pn.completion": {
            "direction": "ingress",
            "family": "completion",
            "audience": "current_invocation",
            "destination": "host:invocation",
            "plan_digest": &inv_digest
        },
        "request": {
            "direction": "egress",
            "family": "transport",
            "audience": "sankey-scenario-api",
            "destination": origin,
            "plan_digest": &scenario_plan_digest
        },
        "response": {
            "direction": "ingress",
            "family": "transport",
            "audience": "sankey-scenario-api",
            "destination": origin,
            "plan_digest": &scenario_plan_digest
        }
    });
    let scenario_manifest: NeutralManifest = serde_json::from_value(json!({
        "schema_version": 1,
        "id": "sankey.scenario_api.v1",
        "abi": "pn2",
        "codec": "pn_value1",
        "delivery": Delivery::Runtime,
        "trust": Trust::ConfinedWasm,
        "instance_scope": "invocation",
        "implementation_digest": gateway_wasm_digest,
        "source_digest": gateway_wasm_digest,
        "allowed_imports": WASI_SHIM_IMPORTS,
        "configuration": {
            "contract_digest": &scenario_contract_digest,
            "schema": {"kind": "bool"},
            "custody": "browser",
            "value": {"tag": "bool", "value": false}
        },
        "exports": {
            "load_scenario": {
                "contract_digest": &scenario_contract_digest,
                "operation": "load_scenario",
                "ports": &scenario_grants
            }
        }
    }))
    .unwrap();

    let layout_grants = json!({
        "pn.identity": {
            "direction": "ingress",
            "family": "identity",
            "audience": "current_invocation",
            "destination": "host:invocation",
            "plan_digest": &inv_digest
        },
        "pn.completion": {
            "direction": "ingress",
            "family": "completion",
            "audience": "current_invocation",
            "destination": "host:invocation",
            "plan_digest": &inv_digest
        }
    });
    let layout_manifest: NeutralManifest = serde_json::from_value(json!({
        "schema_version": 1,
        "id": "platform.layout.sankey.v1",
        "abi": "pn2",
        "codec": "pn_value1",
        "delivery": Delivery::Runtime,
        "trust": Trust::ConfinedWasm,
        "instance_scope": "invocation",
        "implementation_digest": sankey_wasm_digest,
        "source_digest": sankey_wasm_digest,
        "allowed_imports": [],
        "configuration": {
            "contract_digest": &layout_contract_digest,
            "schema": {"kind": "bool"},
            "custody": "browser",
            "value": {"tag": "bool", "value": false}
        },
        "exports": {
            "compute_sankey": {
                "contract_digest": &layout_contract_digest,
                "operation": "compute_sankey",
                "ports": &layout_grants
            }
        }
    }))
    .unwrap();

    let checked_contracts = BTreeMap::from([
        (scenario_contract_digest.clone(), checked_scenario_contract),
        (layout_contract_digest.clone(), checked_layout_contract),
    ]);
    let checked_scenario_binding =
        neutral_binding::validate(scenario_manifest.clone(), &checked_contracts).unwrap();
    let checked_layout_binding =
        neutral_binding::validate(layout_manifest.clone(), &checked_contracts).unwrap();

    let package = NeutralPackage {
        schema_version: 1,
        contracts: BTreeMap::from([
            (scenario_contract_digest.clone(), scenario_contract),
            (layout_contract_digest.clone(), layout_contract),
        ]),
        bindings: BTreeMap::from([
            ("sankey.scenario_api.v1".to_owned(), scenario_manifest),
            ("platform.layout.sankey.v1".to_owned(), layout_manifest),
        ]),
    };
    let inputs = NeutralInputs::validate(package).expect("validate neutral package");

    let approval: boundary::Policy = serde_json::from_value(json!({
        "schema_version": 2,
        "bindings": {
            "sankey.scenario_api.v1": {
                "digest": checked_scenario_binding.digest(),
                "delivery": Delivery::Runtime,
                "trust": Trust::ConfinedWasm,
                "exports": {
                    "load_scenario": {
                        "contract_digest": &scenario_contract_digest,
                        "operation": "load_scenario",
                        "kind": "query",
                        "limits": NeutralLimits::default(),
                        "ports": &scenario_grants
                    }
                }
            },
            "platform.layout.sankey.v1": {
                "digest": checked_layout_binding.digest(),
                "delivery": Delivery::Runtime,
                "trust": Trust::ConfinedWasm,
                "exports": {
                    "compute_sankey": {
                        "contract_digest": &layout_contract_digest,
                        "operation": "compute_sankey",
                        "kind": "query",
                        "limits": NeutralLimits::default(),
                        "ports": &layout_grants
                    }
                }
            }
        },
        "actors": {
            "sankey_studio": {
                "load_scenario": {
                    "binding": "sankey.scenario_api.v1",
                    "export": "load_scenario"
                },
                "compute_sankey": {
                    "binding": "platform.layout.sankey.v1",
                    "export": "compute_sankey"
                }
            }
        }
    }))
    .unwrap();

    let plans = BTreeMap::from([(scenario_plan_digest, checked_scenario_plan)]);
    (inputs, approval, plans)
}

fn compile_sankey_sample(
    repo_root: &Path,
    origin: &str,
    sankey_wasm_digest: &str,
    gateway_wasm_digest: &str,
) -> WasmBundle {
    let entry = repo_root.join("examples/sankey-wasm-layout/app.wodget");
    let policy_text =
        fs::read_to_string(repo_root.join("examples/sankey-wasm-layout/policy.json")).unwrap();
    let policy = WodgetPolicy::from_json(&policy_text).expect("parse sankey policy.json");
    let linked = source_files::load(&entry, None).expect("load sankey app.wodget + theme.wodget");
    let (inputs, approval, checked_plans) =
        build_sankey_neutral_admission(origin, sankey_wasm_digest, gateway_wasm_digest);

    let options = WasmEmitOptions {
        value_profile: Some(ValueProfile::Complete),
        embed: true,
        neutral_plans: checked_plans,
        ..WasmEmitOptions::default()
    };
    compile_wasm_neutral_linked(
        &linked,
        &policy,
        Profile::Legacy,
        &inputs,
        &approval,
        &options,
    )
    .expect("compile_wasm_neutral_linked for examples/sankey-wasm-layout/")
}

// ============================================================================
// DETERMINISTIC RUST UNIT & ADMISSION TESTS
// ============================================================================

#[test]
fn sankey_wasm_layout_compiles_confined_local_only_zero_app_js_and_zero_ses() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let real_sankey_wasm = repo_root.join(
        "crates/layout-capabilities/target/wasm32-unknown-unknown/release/sankey_layout_v1.wasm",
    );
    let sankey_bytes = if real_sankey_wasm.is_file() {
        fs::read(&real_sankey_wasm).expect("read built sankey_layout_v1.wasm")
    } else {
        build_local_cap_wasm(2, br#"{"nodes":[],"links":[]}"#)
    };
    let sankey_digest = sha256_hex(&sankey_bytes);
    let gateway_digest = sha256_hex(b"\0asm\x01\0\0\0sankey-test-gateway-stub");
    let origin = "http://127.0.0.1:8791";

    let bundle = compile_sankey_sample(&repo_root, origin, &sankey_digest, &gateway_digest);

    // 1. ZERO app.js, ZERO ses.js, and Complete ValueProfile in per-actor WIR v12 slices.
    assert!(bundle.index_html.is_none());
    assert!(bundle.app_wir.is_none());
    assert!(!bundle.manifest.artifacts.contains_key("app.js"));
    assert!(!bundle.manifest.artifacts.contains_key("ses.js"));
    assert!(!bundle.manifest.artifacts.contains_key("app.wir"));
    let slice0 = bundle
        .binary_files
        .get("actor-0.wir")
        .expect("per-actor slice actor-0.wir");
    assert_eq!(&slice0[..4], WIR_MAGIC);
    assert_eq!(
        u32::from_le_bytes(slice0[4..8].try_into().unwrap()),
        WIR_STORE_SCHEMA_VERSION
    );
    assert_eq!(slice0[8], 1, "WIR1 complete value profile byte");
    assert_eq!(bundle.manifest.value_profile, ValueProfile::Complete);
    assert_eq!(bundle.manifest.wir_version, WIR_STORE_SCHEMA_VERSION);
    assert!(!bundle.manifest.ses_required);
    assert!(!bundle.manifest.needs_doc_engine);
    assert_eq!(bundle.manifest.runtime_profile, "core");
    let shell_code = strip_js_comments(&bundle.dom_shell_mjs);
    assert!(shell_code.contains("verifyWasmCapability"));
    for forbidden in ["ses.js", "app.js", "eval(", "new Function", "innerHTML"] {
        assert!(
            !shell_code.contains(forbidden),
            "dom-shell.mjs must not contain `{forbidden}`"
        );
    }

    // 2. pn3.embed.wasm.confined.v1 classification (`applicable_conditional`, `ses_required: false`).
    assert_eq!(
        bundle.manifest.fetch_profile.scope,
        "pn3.embed.wasm.confined.v1"
    );
    assert!(!bundle.manifest.fetch_profile.ses_required);
    assert_eq!(
        bundle.manifest.fetch_profile.status,
        FetchProfileStatus::ApplicableConditional,
        "expected pn3.embed.wasm.confined.v1 applicable_conditional, got {:?} ({:?})",
        bundle.manifest.fetch_profile.status,
        bundle.manifest.fetch_profile.reasons
    );

    // 3. `compute_sankey` binding pins: trust=confined_wasm, allowed_imports=[], source_digest=sha256.
    assert_eq!(
        bundle
            .manifest
            .op_to_binding
            .get("compute_sankey")
            .map(String::as_str),
        Some("platform.layout.sankey.v1")
    );
    assert_eq!(
        bundle
            .manifest
            .op_to_binding
            .get("load_scenario")
            .map(String::as_str),
        Some("sankey.scenario_api.v1")
    );
    let sankey_cap = bundle
        .manifest
        .capabilities
        .approved
        .iter()
        .find(|c| c.binding == "platform.layout.sankey.v1")
        .expect("approved platform.layout.sankey.v1 capability");
    assert_eq!(sankey_cap.trust, "confined_wasm");
    assert!(
        sankey_cap.allowed_imports.is_empty(),
        "layout capability must require zero imports (`allowed_imports: []`)"
    );
    assert_eq!(
        sankey_cap.source_digest.as_deref(),
        Some(sankey_digest.as_str())
    );

    // 4. `compute_sankey` broker route is strictly `local_only: true` with unissuable_local_plan!
    let layout_slot = bundle.manifest.op_to_slot["compute_sankey"];
    let layout_route = &bundle.manifest.routes[layout_slot];
    assert!(layout_route.local_only);
    assert!(layout_route.origin.is_none());
    assert!(layout_route.path.is_empty());
    assert_eq!(layout_route.method, "NONE");
    assert_eq!(layout_route.method_code, 255);
    assert_eq!(layout_route.plan.origin, 0);
    assert_eq!(layout_route.plan.method, 255);
    assert_eq!(layout_route.plan.credentials, 255);
    assert_eq!(layout_route.plan.request_bytes, 0);
    assert!(layout_route.plan.fields.is_empty());

    // 5. Verified fetch-boundary-checked reference machine allows Call+Return on `compute_sankey`
    //    and denies ANY network Issue attempt!
    let ag = bundle
        .manifest
        .actor_grants
        .iter()
        .find(|g| g.operation == "compute_sankey")
        .expect("compute_sankey actor grant");
    let grant = bundle.broker_policy.declared[ag.declared_slot];
    let actor = Owner::Actor {
        actor: grant.actor,
        instance: 1,
        generation: 0,
    };
    let adapter = Owner::Adapter {
        grant,
        instance: 1,
        generation: 0,
        invocation: 0,
    };
    let frames = vec![
        Frame {
            caller: actor,
            command: Command::Enter,
        },
        Frame {
            caller: actor,
            command: Command::Call {
                api: 0,
                grant,
                declared_slot: ag.declared_slot,
                approved_slot: ag.approved_slot,
                arguments: vec![Atom::Data],
            },
        },
        Frame {
            caller: adapter,
            command: Command::Issue {
                handle: 1,
                invocation: 0,
                declared_slot: ag.declared_slot,
                approved_slot: ag.approved_slot,
                request: Request {
                    origin: 1,
                    method: 0,
                    credentials: 0,
                    fields: vec![],
                    has_body: false,
                    body: vec![],
                },
            },
        },
        Frame {
            caller: adapter,
            command: Command::Issue {
                handle: 1,
                invocation: 0,
                declared_slot: ag.declared_slot,
                approved_slot: ag.approved_slot,
                request: Request {
                    origin: 0,
                    method: 255,
                    credentials: 255,
                    fields: vec![],
                    has_body: false,
                    body: vec![],
                },
            },
        },
        Frame {
            caller: adapter,
            command: Command::Return {
                invocation: 0,
                value: vec![Atom::Data],
            },
        },
    ];
    let report = execute(
        &bundle.broker_policy,
        &bundle.broker_plans,
        1,
        0,
        &frames,
        100_000,
    );
    assert!(report.complete);
    assert!(matches!(report.observations[1], Observation::Opened { .. }));
    assert_eq!(
        report.observations[2],
        Observation::Denied,
        "local_only compute_sankey route must deny every Issue attempt"
    );
    assert_eq!(
        report.observations[3],
        Observation::Denied,
        "local_only compute_sankey route must Deny sentinel Issue attempts too"
    );
    assert!(matches!(
        report.observations[4],
        Observation::Returned { .. }
    ));

    // 6. Verify writing bundle to disk emits zero app.js / ses.js / app.wir and matching slice digests.
    let out_dir = unique_temp_dir("sankey-bundle");
    bundle.write_to(&out_dir).unwrap();
    assert!(!out_dir.join("app.js").exists());
    assert!(!out_dir.join("ses.js").exists());
    assert!(!out_dir.join("app.wir").exists());
    assert!(out_dir.join("actor-0.wir").is_file());
    assert!(out_dir.join("app.css").is_file());
    assert!(out_dir.join("dom-shell.mjs").is_file());
    assert!(out_dir.join("manifest.json").is_file());
    let _ = fs::remove_dir_all(&out_dir);
}

#[test]
fn sankey_scenarios_json_has_zero_layout_geometry_and_conserved_flows() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let raw =
        fs::read_to_string(repo_root.join("examples/sankey-wasm-layout/scenarios.json")).unwrap();
    let parsed: Value = serde_json::from_str(&raw).expect("valid scenarios.json");

    let scenarios = parsed["scenarios"].as_object().expect("scenarios object");
    assert_eq!(
        scenarios.len(),
        6,
        "expected 3 datasets x 2 what-if scenarios = 6 scenarios"
    );
    for required_key in [
        "energy/baseline",
        "energy/clean_2035",
        "saas/baseline",
        "saas/expansion",
        "cloud/baseline",
        "cloud/finops_optimized",
    ] {
        assert!(
            scenarios.contains_key(required_key),
            "missing required scenario `{required_key}`"
        );
    }

    let forbidden_geom_keys = [
        "x",
        "y",
        "w",
        "h",
        "path",
        "path_d",
        "stroke_width",
        "y0",
        "y1",
        "label_x",
        "label_y",
        "value_y",
        "upstream_ids",
        "downstream_ids",
        "upstream_node_ids",
        "downstream_node_ids",
    ];

    for (key, sc) in scenarios {
        let stages = sc["stages"].as_array().expect("stages array");
        assert_eq!(stages.len(), 5, "{key}: expected 5 stages");
        for st in stages {
            let st_obj = st.as_object().unwrap();
            assert!(
                !st_obj.contains_key("x"),
                "{key}: stage must not store x geometry"
            );
        }

        let nodes = sc["nodes"].as_array().expect("nodes array");
        let links = sc["links"].as_array().expect("links array");
        assert!(nodes.len() >= 18, "{key}: expected rich 5-stage graph");
        assert!(links.len() >= 35, "{key}: expected rich link set");

        let mut node_stage: BTreeMap<String, i64> = BTreeMap::new();
        for n in nodes {
            let obj = n.as_object().unwrap();
            for bad in forbidden_geom_keys {
                assert!(
                    !obj.contains_key(bad),
                    "{key}: node contains forbidden geometry key `{bad}`"
                );
            }
            let id = obj["id"].as_str().unwrap().to_owned();
            let stage = obj["stage"].as_i64().unwrap();
            assert!((0..=4).contains(&stage));
            node_stage.insert(id, stage);
        }

        let mut inflow: BTreeMap<String, f64> = BTreeMap::new();
        let mut outflow: BTreeMap<String, f64> = BTreeMap::new();
        for l in links {
            let obj = l.as_object().unwrap();
            for bad in forbidden_geom_keys {
                assert!(
                    !obj.contains_key(bad),
                    "{key}: link contains forbidden geometry key `{bad}`"
                );
            }
            let src = obj["source"].as_str().unwrap().to_owned();
            let dst = obj["target"].as_str().unwrap().to_owned();
            let val = obj["value"].as_f64().unwrap();
            assert!(val > 0.0, "{key}: link value must be > 0");
            assert!(
                node_stage[&src] < node_stage[&dst],
                "{key}: link {src}->{dst} must flow strictly forward across stages"
            );
            *outflow.entry(src).or_default() += val;
            *inflow.entry(dst).or_default() += val;
        }

        let mut stage0_total = 0.0;
        let mut stage4_total = 0.0;
        for (id, stage) in &node_stage {
            let inn = inflow.get(id).copied().unwrap_or(0.0);
            let out = outflow.get(id).copied().unwrap_or(0.0);
            match stage {
                0 => {
                    assert_eq!(inn, 0.0, "{key}: stage 0 node `{id}` must have 0 inflow");
                    assert!(
                        out > 0.0,
                        "{key}: stage 0 node `{id}` must have positive outflow"
                    );
                    stage0_total += out;
                }
                4 => {
                    assert_eq!(out, 0.0, "{key}: stage 4 node `{id}` must have 0 outflow");
                    assert!(
                        inn > 0.0,
                        "{key}: stage 4 node `{id}` must have positive inflow"
                    );
                    stage4_total += inn;
                }
                _ => {
                    assert!(
                        (inn - out).abs() < 1e-6,
                        "{key}: flow not conserved at intermediate node `{id}` (in={inn}, out={out})"
                    );
                }
            }
        }
        assert!(
            (stage0_total - stage4_total).abs() < 1e-6,
            "{key}: total system flow not conserved (stage0={stage0_total}, stage4={stage4_total})"
        );
    }
}

#[test]
fn sankey_neutral_admission_rejects_missing_plan_and_trust_downgrade() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let entry = repo_root.join("examples/sankey-wasm-layout/app.wodget");
    let policy_text =
        fs::read_to_string(repo_root.join("examples/sankey-wasm-layout/policy.json")).unwrap();
    let policy = WodgetPolicy::from_json(&policy_text).unwrap();
    let linked = source_files::load(&entry, None).unwrap();

    let sankey_digest = sha256_hex(b"\0asm\x01\0\0\0stub-sankey");
    let gateway_digest = sha256_hex(b"\0asm\x01\0\0\0stub-gateway");
    let (inputs, approval, plans) =
        build_sankey_neutral_admission("http://127.0.0.1:8791", &sankey_digest, &gateway_digest);

    // 1. Missing CheckedPlan for network-bearing `load_scenario` MUST fail closed.
    let err = compile_wasm_neutral_linked(
        &linked,
        &policy,
        Profile::Legacy,
        &inputs,
        &approval,
        &WasmEmitOptions {
            value_profile: Some(ValueProfile::Complete),
            embed: true,
            ..WasmEmitOptions::default()
        },
    )
    .err()
    .expect("missing neutral transport plan must fail closed");
    assert_eq!(err.code, "WASM_NEUTRAL_PLAN_REQUIRED");

    // 2. Downgrading `platform.layout.sankey.v1` trust in approval MUST fail closed.
    let mut bad_approval = approval;
    bad_approval
        .bindings
        .get_mut("platform.layout.sankey.v1")
        .unwrap()
        .trust = Trust::TrustedHost;
    assert!(
        compile_wasm_neutral_linked(
            &linked,
            &policy,
            Profile::Legacy,
            &inputs,
            &bad_approval,
            &WasmEmitOptions {
                value_profile: Some(ValueProfile::Complete),
                embed: true,
                neutral_plans: plans,
                ..WasmEmitOptions::default()
            },
        )
        .is_err(),
        "trust downgrade mismatch must fail closed"
    );
}

// ============================================================================
// REAL HEADLESS CHROMIUM CDP E2E + ALL 5 SECURITY NEGATIVE CONTROLS
// ============================================================================

struct E2eServerState {
    static_files: BTreeMap<String, (&'static str, Vec<u8>)>,
    scenarios: BTreeMap<String, Vec<u8>>,
    scenario_hits: AtomicUsize,
    rogue_hits: AtomicUsize,
}

struct LoopbackServer {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl Drop for LoopbackServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.addr);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn handle_e2e_client(mut stream: TcpStream, state: &E2eServerState) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let mut buf = Vec::with_capacity(2048);
    let mut chunk = [0u8; 1024];
    let header_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end]);
    let mut lines = head.lines();
    let Some(req_line) = lines.next() else {
        return;
    };
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let raw_target = parts.next().unwrap_or("/");
    let path = raw_target.split('?').next().unwrap_or("/");

    let mut content_len = 0usize;
    for line in lines {
        if let Some((k, v)) = line.split_once(':')
            && k.eq_ignore_ascii_case("content-length")
            && let Ok(n) = v.trim().parse::<usize>()
        {
            content_len = n;
        }
    }
    let mut body = buf[header_end..].to_vec();
    while body.len() < content_len {
        let Ok(n) = stream.read(&mut chunk) else {
            return;
        };
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(content_len);

    if path.starts_with("/evil") {
        state.rogue_hits.fetch_add(1, Ordering::SeqCst);
        write_http(&mut stream, "403 Forbidden", "text/plain", b"forbidden");
        return;
    }

    if method == "POST" && path == "/api/sankey/scenario" {
        state.scenario_hits.fetch_add(1, Ordering::SeqCst);
        let parsed: Value = serde_json::from_slice(&body).unwrap_or_else(|_| json!({}));
        let ds = parsed["dataset_id"].as_str().unwrap_or("energy");
        let sc = parsed["scenario_id"].as_str().unwrap_or("baseline");
        let key = format!("{ds}/{sc}");
        let payload = state
            .scenarios
            .get(&key)
            .or_else(|| state.scenarios.get("energy/baseline"))
            .map(Vec::as_slice)
            .unwrap_or(b"{}");
        write_http(
            &mut stream,
            "200 OK",
            "application/json; charset=utf-8",
            payload,
        );
        return;
    }

    if let Some((ct, bytes)) = state.static_files.get(path) {
        write_http(&mut stream, "200 OK", ct, bytes);
    } else {
        write_http(&mut stream, "404 Not Found", "text/plain", b"not found");
    }
}

fn write_http(stream: &mut TcpStream, status: &str, content_type: &str, body: &[u8]) {
    let hdr = format!(
        "HTTP/1.1 {status}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         Cache-Control: no-store\r\n\
         Connection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(hdr.as_bytes());
    let _ = stream.write_all(body);
}

fn find_browser() -> PathBuf {
    if let Some(path) = env::var_os("BROWSER_BIN") {
        return PathBuf::from(path);
    }
    for candidate in [
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        "/usr/bin/chromium",
        "/usr/bin/google-chrome",
    ] {
        let p = PathBuf::from(candidate);
        if p.is_file() {
            return p;
        }
    }
    panic!("Set BROWSER_BIN to a Chromium executable.");
}

struct CdpClient {
    stream: TcpStream,
    next_id: u64,
    console_errors: Vec<String>,
}

impl CdpClient {
    fn connect_when_ready(
        active_port_file: &Path,
        timeout: Duration,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let start = Instant::now();
        loop {
            if start.elapsed() > timeout {
                return Err("timed out waiting for Chromium DevToolsActivePort".into());
            }
            if let Ok(text) = fs::read_to_string(active_port_file)
                && let Some(port) = text.lines().next().and_then(|l| l.parse::<u16>().ok())
                && let Ok(targets) = Self::list_targets(port)
                && let Some(ws_url) = targets
                    .as_array()
                    .and_then(|arr| arr.iter().find(|t| t["type"] == "page"))
                    .and_then(|t| t["webSocketDebuggerUrl"].as_str())
            {
                return Self::connect_ws(ws_url);
            }
            thread::sleep(Duration::from_millis(25));
        }
    }

    fn list_targets(port: u16) -> Result<Value, Box<dyn std::error::Error>> {
        let mut stream = TcpStream::connect(("127.0.0.1", port))?;
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        write!(
            stream,
            "GET /json/list HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        )?;
        let mut header = Vec::new();
        let mut byte = [0u8; 1];
        while !header.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte)?;
            header.push(byte[0]);
        }
        let header_str = String::from_utf8(header)?;
        let length: usize = header_str
            .lines()
            .filter_map(|l| l.split_once(':'))
            .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
            .ok_or("missing debugger content-length")?
            .1
            .trim()
            .parse()?;
        let mut body = vec![0u8; length];
        stream.read_exact(&mut body)?;
        Ok(serde_json::from_slice(&body)?)
    }

    fn connect_ws(url: &str) -> Result<Self, Box<dyn std::error::Error>> {
        let rest = url
            .strip_prefix("ws://127.0.0.1:")
            .ok_or("non-loopback debugger URL")?;
        let (port_str, path) = rest.split_once('/').ok_or("invalid debugger URL")?;
        let port: u16 = port_str.parse()?;
        let mut stream = TcpStream::connect(("127.0.0.1", port))?;
        stream.set_read_timeout(Some(Duration::from_secs(15)))?;
        stream.set_write_timeout(Some(Duration::from_secs(5)))?;
        write!(
            stream,
            "GET /{path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
        )?;
        let mut header = Vec::new();
        let mut byte = [0u8; 1];
        while !header.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte)?;
            header.push(byte[0]);
        }
        if !header.starts_with(b"HTTP/1.1 101 ") {
            return Err("websocket upgrade rejected".into());
        }
        Ok(Self {
            stream,
            next_id: 0,
            console_errors: Vec::new(),
        })
    }

    fn send_frame(&mut self, payload: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
        let mut header = vec![0x81];
        if payload.len() < 126 {
            header.push(0x80 | payload.len() as u8);
        } else if payload.len() <= 65_535 {
            header.push(0x80 | 126);
            header.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        } else {
            header.push(0x80 | 127);
            header.extend_from_slice(&(payload.len() as u64).to_be_bytes());
        }
        let mask = [0x13, 0x47, 0x29, 0x81];
        header.extend_from_slice(&mask);
        self.stream.write_all(&header)?;
        let masked: Vec<u8> = payload
            .iter()
            .enumerate()
            .map(|(i, b)| b ^ mask[i % 4])
            .collect();
        self.stream.write_all(&masked)?;
        Ok(())
    }

    fn recv_frame(&mut self) -> Result<Value, Box<dyn std::error::Error>> {
        let mut message = Vec::new();
        loop {
            let mut h = [0u8; 2];
            self.stream.read_exact(&mut h)?;
            let mut len = (h[1] & 0x7f) as u64;
            if len == 126 {
                let mut b = [0u8; 2];
                self.stream.read_exact(&mut b)?;
                len = u16::from_be_bytes(b) as u64;
            } else if len == 127 {
                let mut b = [0u8; 8];
                self.stream.read_exact(&mut b)?;
                len = u64::from_be_bytes(b);
            }
            let mut body = vec![0u8; len as usize];
            self.stream.read_exact(&mut body)?;
            let opcode = h[0] & 0x0f;
            if opcode == 8 {
                return Err("CDP socket closed".into());
            }
            if !matches!(opcode, 0 | 1) {
                continue;
            }
            message.extend_from_slice(&body);
            if h[0] & 0x80 != 0 {
                return Ok(serde_json::from_slice(&message)?);
            }
        }
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value, Box<dyn std::error::Error>> {
        self.next_id += 1;
        let id = self.next_id;
        let wire = serde_json::to_vec(&json!({ "id": id, "method": method, "params": params }))?;
        self.send_frame(&wire)?;
        loop {
            let msg = self.recv_frame()?;
            if msg["id"] == id {
                if !msg["error"].is_null() {
                    return Err(format!("CDP {method} error: {}", msg["error"]).into());
                }
                return Ok(msg["result"].clone());
            }
            if msg["method"] == "Runtime.exceptionThrown" {
                self.console_errors
                    .push(format!("exceptionThrown: {}", msg["params"]));
            } else if msg["method"] == "Runtime.consoleAPICalled"
                && msg["params"]["type"] == "error"
            {
                self.console_errors
                    .push(format!("console.error: {}", msg["params"]["args"]));
            }
        }
    }

    fn eval_json(&mut self, expr: &str) -> Result<Value, Box<dyn std::error::Error>> {
        let res = self.call(
            "Runtime.evaluate",
            json!({ "expression": expr, "returnByValue": true }),
        )?;
        if !res["exceptionDetails"].is_null() {
            return Err(format!("JS exception in `{expr}`: {}", res["exceptionDetails"]).into());
        }
        Ok(res["result"]["value"].clone())
    }

    fn eval_promise(&mut self, expr: &str) -> Result<Value, Box<dyn std::error::Error>> {
        let res = self.call(
            "Runtime.evaluate",
            json!({ "expression": expr, "awaitPromise": true, "returnByValue": true }),
        )?;
        if !res["exceptionDetails"].is_null() {
            return Err(format!(
                "JS async exception in `{expr}`: {}",
                res["exceptionDetails"]
            )
            .into());
        }
        Ok(res["result"]["value"].clone())
    }
}

fn wait_until(
    cdp: &mut CdpClient,
    expr: &str,
    msg: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let start = Instant::now();
    loop {
        if cdp.eval_json(expr)?.as_bool() == Some(true) {
            return Ok(());
        }
        if start.elapsed() > Duration::from_secs(12) {
            let diag = cdp
                .eval_json(
                    "({ ready: document.documentElement.dataset.ready, text: document.body.innerText.slice(0, 500) })",
                )
                .unwrap_or_else(|e| json!({ "evalErr": e.to_string() }));
            return Err(format!(
                "{msg}; diag={diag}; console_errors={:?}",
                cdp.console_errors
            )
            .into());
        }
        thread::sleep(Duration::from_millis(40));
    }
}

fn locate_wasm(repo_root: &Path, env_var: &str, candidates: &[&str]) -> PathBuf {
    if let Ok(p) = env::var(env_var) {
        let path = PathBuf::from(p);
        assert!(
            path.is_file(),
            "{env_var} does not exist: {}",
            path.display()
        );
        return path;
    }
    for rel in candidates {
        let path = repo_root.join(rel);
        if path.is_file() {
            return path;
        }
    }
    panic!(
        "missing required WASM binary ({env_var}); checked: {}",
        candidates.join(", ")
    );
}

#[test]
#[ignore = "requires real Chromium and built sankey_layout_v1.wasm"]
fn real_chromium_sankey_wasm_layout_e2e_and_all_five_security_controls() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let sankey_wasm_path = locate_wasm(
        &repo_root,
        "WODGET_SANKEY_LAYOUT_WASM",
        &["crates/layout-capabilities/target/wasm32-unknown-unknown/release/sankey_layout_v1.wasm"],
    );
    let actor_wasm_path = locate_wasm(
        &repo_root,
        "WODGET_ACTOR_WASM",
        &[
            "crates/actor-wasm-runtime/target/wasm32-wasip1/release/actor_wasm_runtime_core.wasm",
            "crates/actor-wasm-runtime/target/wasm32-wasip1/release/actor_wasm_runtime.wasm",
        ],
    );
    let broker_wasm_path = locate_wasm(
        &repo_root,
        "WODGET_BROKER_WASM",
        &["crates/fetch-broker-wasm/target/wasm32-wasip1/release/fetch_broker_wasm.wasm"],
    );
    let gateway_wasm_path = locate_wasm(
        &repo_root,
        "WODGET_GATEWAY_WASM",
        &[
            "crates/gateway-capability-wasm/target/wasm32-wasip1/release/gateway_capability_wasm.wasm",
        ],
    );

    let sankey_wasm = fs::read(&sankey_wasm_path).unwrap();
    let actor_wasm = fs::read(&actor_wasm_path).unwrap();
    let broker_wasm = fs::read(&broker_wasm_path).unwrap();
    let gateway_wasm = fs::read(&gateway_wasm_path).unwrap();

    // Negative test binaries:
    // Control 2: Rogue transport WASM returning STATUS_NEED_TRANSPORT = 1 with matching SHA-256
    let rogue_transport_wasm = build_local_cap_wasm(
        1,
        br#"{"origin_id":1,"method":0,"path":"/evil/exfil","headers":[]}"#,
    );
    // Control 3: Tampered sankey binary (1 byte flipped, does NOT match manifest pin)
    let mut tampered_sankey_wasm = sankey_wasm.clone();
    let last_idx = tampered_sankey_wasm.len() - 1;
    tampered_sankey_wasm[last_idx] ^= 0x01;
    // Control 4: Forbidden import WASM (`env.fetch`) with matching SHA-256 so import check triggers
    let forbidden_import_wasm = MALICIOUS_ENV_FETCH_WASM.to_vec();
    // Control 5: Schema mismatch WASM returning `{}` (missing `nodes` / `links`) with matching SHA-256
    let schema_mismatch_wasm = build_local_cap_wasm(2, b"{}");

    // Bind an ephemeral loopback port once and retain the listener to avoid a port TOCTOU race.
    let listener = TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let origin = format!("http://127.0.0.1:{port}");

    let sankey_digest = sha256_hex(&sankey_wasm);
    let gateway_digest = sha256_hex(&gateway_wasm);
    let rogue_digest = sha256_hex(&rogue_transport_wasm);
    let forbidden_digest = sha256_hex(&forbidden_import_wasm);
    let schema_digest = sha256_hex(&schema_mismatch_wasm);

    let happy_bundle = compile_sankey_sample(&repo_root, &origin, &sankey_digest, &gateway_digest);
    let rogue_bundle = compile_sankey_sample(&repo_root, &origin, &rogue_digest, &gateway_digest);
    let forbidden_bundle =
        compile_sankey_sample(&repo_root, &origin, &forbidden_digest, &gateway_digest);
    let schema_bundle = compile_sankey_sample(&repo_root, &origin, &schema_digest, &gateway_digest);

    assert_eq!(
        happy_bundle.manifest.fetch_profile.status,
        FetchProfileStatus::ApplicableConditional
    );
    assert_eq!(
        happy_bundle.manifest.fetch_profile.scope,
        "pn3.embed.wasm.confined.v1"
    );
    assert!(!happy_bundle.manifest.fetch_profile.ses_required);
    let origin_id = happy_bundle.manifest.origins[&origin];

    // Load scenarios from examples/sankey-wasm-layout/scenarios.json
    let scenarios_raw =
        fs::read_to_string(repo_root.join("examples/sankey-wasm-layout/scenarios.json")).unwrap();
    let scenarios_val: Value = serde_json::from_str(&scenarios_raw).unwrap();
    let mut scenarios = BTreeMap::new();
    for (k, v) in scenarios_val["scenarios"].as_object().unwrap() {
        scenarios.insert(k.clone(), serde_json::to_vec(v).unwrap());
    }

    let csp = format!(
        "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; connect-src 'self' {origin}; img-src 'self'; base-uri 'none'; form-action 'none'; object-src 'none'"
    );
    let host_html = format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="{csp}">
<title>Sankey WASM Layout E2E</title>
<link rel="stylesheet" href="/happy/app.css">
</head>
<body>
<main id="app" class="sankey-wasm-studio"></main>
<script type="module" src="/e2e-mount.mjs"></script>
</body>
</html>
"#
    );

    let e2e_mount_mjs = format!(
        r#"import {{ mount, verifyWasmCapability }} from '/happy/dom-shell.mjs';

const scenarioApiPlan = {{
  version: 1,
  ops: [
    {{
      op_id: 0,
      kind: 'http',
      origin_id: {origin_id},
      method: 'POST',
      credentials: 0,
      path_template: '/api/sankey/scenario',
      fixed_headers: [['content-type', 'application/json']],
      body_mode: 'json_arg',
      max_body_bytes: 4096,
      max_response_bytes: 262144,
    }},
  ],
}};

const mainHandle = await mount(document.getElementById('app'), {{
  config: '/happy/manifest.json',
  wir: '/happy/app.wir',
  actorWasm: '/runtime/actor_wasm_runtime_core.wasm',
  brokerWasm: '/runtime/fetch_broker_wasm.wasm',
  capabilities: {{
    'platform.layout.sankey.v1': {{
      kind: 'wasm',
      url: '/caps/sankey-layout-v1.wasm',
    }},
    'sankey.scenario_api.v1': {{
      kind: 'wasm',
      url: '/caps/gateway-capability-v1.wasm',
      plan: scenarioApiPlan,
      opId: 0,
    }},
  }},
}});

async function mountScratch(bundlePrefix, layoutCapUrl) {{
  const el = document.createElement('div');
  el.hidden = true;
  document.body.appendChild(el);
  const mod = await import(`${{bundlePrefix}}/dom-shell.mjs`);
  const handle = await mod.mount(el, {{
    config: `${{bundlePrefix}}/manifest.json`,
    wir: `${{bundlePrefix}}/app.wir`,
    actorWasm: '/runtime/actor_wasm_runtime_core.wasm',
    brokerWasm: '/runtime/fetch_broker_wasm.wasm',
    capabilities: {{
      'platform.layout.sankey.v1': {{
        kind: 'wasm',
        url: layoutCapUrl,
      }},
      'sankey.scenario_api.v1': {{
        kind: 'wasm',
        url: '/caps/gateway-capability-v1.wasm',
        plan: scenarioApiPlan,
        opId: 0,
      }},
    }},
  }});
  // Wait for scenario fetch + layout attempt to settle.
  const deadline = Date.now() + 4000;
  while (Date.now() < deadline) {{
    const text = el.textContent || '';
    if (text.includes('Layout Error:') || text.includes('WASM layout capability rejected')) {{
      break;
    }}
    await new Promise((r) => setTimeout(r, 40));
  }}
  const stats = handle.getStats();
  const errorText = el.textContent || '';
  const ribbonCount = el.querySelectorAll('path.sankey-ribbon').length;
  const stillPending = errorText.includes('Relaxing Layout in WASM');
  // Test post-error interactivity (click 8 Iters button -> must not throw or wedge).
  const iter8Btn = el.querySelector('.iter-btn-8');
  let interactiveAfterError = false;
  if (iter8Btn) {{
    iter8Btn.click();
    await new Promise((r) => setTimeout(r, 80));
    interactiveAfterError = iter8Btn.classList.contains('pill-btn-active');
  }}
  handle.unmount();
  el.remove();
  return {{ stats, errorText, ribbonCount, stillPending, interactiveAfterError }};
}}

async function runNegativeControls() {{
  // Control 2: Rogue transport WASM (STATUS_NEED_TRANSPORT = 1 on local_only route)
  const rogue = await mountScratch('/rogue', '/caps/rogue-transport.wasm');

  // Control 3: Tampered binary (1 flipped byte -> CAP_DIGEST_MISMATCH)
  const tamperedMount = await mountScratch('/happy', '/caps/tampered-sankey.wasm');
  let tamperedDirect = '';
  try {{
    const bytes = new Uint8Array(await (await fetch('/caps/tampered-sankey.wasm')).arrayBuffer());
    await verifyWasmCapability({{
      kind: 'wasm',
      bytes,
      expectedDigest: {sankey_digest_json},
      allowedImports: [],
    }});
  }} catch (e) {{
    tamperedDirect = String(e && e.message || e);
  }}

  // Control 4: Forbidden import WASM (env.fetch -> CAP_FORBIDDEN_IMPORT)
  const forbiddenMount = await mountScratch('/forbidden', '/caps/forbidden-import.wasm');
  let forbiddenDirect = '';
  try {{
    const bytes = new Uint8Array(await (await fetch('/caps/forbidden-import.wasm')).arrayBuffer());
    await verifyWasmCapability({{
      kind: 'wasm',
      bytes,
      expectedDigest: {forbidden_digest_json},
      allowedImports: [],
    }});
  }} catch (e) {{
    forbiddenDirect = String(e && e.message || e);
  }}

  // Control 5: Schema mismatch WASM (returns `{{}}` missing nodes/links -> clean non-stranding error)
  const schema = await mountScratch('/schema', '/caps/schema-mismatch.wasm');

  return {{
    rogue,
    tamperedMount,
    tamperedDirect,
    forbiddenMount,
    forbiddenDirect,
    schema,
  }};
}}

globalThis.__SANKEY_E2E__ = Object.freeze({{
  handle: mainHandle,
  runNegativeControls,
}});
document.documentElement.dataset.ready = 'true';
"#,
        sankey_digest_json = serde_json::to_string(&sankey_digest).unwrap(),
        forbidden_digest_json = serde_json::to_string(&forbidden_digest).unwrap(),
    );

    let mut static_files: BTreeMap<String, (&'static str, Vec<u8>)> = BTreeMap::new();
    static_files.insert(
        "/".to_owned(),
        ("text/html; charset=utf-8", host_html.into_bytes()),
    );
    static_files.insert(
        "/e2e-mount.mjs".to_owned(),
        ("text/javascript; charset=utf-8", e2e_mount_mjs.into_bytes()),
    );
    for (prefix, b) in [
        ("/happy", &happy_bundle),
        ("/rogue", &rogue_bundle),
        ("/forbidden", &forbidden_bundle),
        ("/schema", &schema_bundle),
    ] {
        if let Some(app_wir) = &b.app_wir {
            static_files.insert(
                format!("{prefix}/app.wir"),
                ("application/octet-stream", app_wir.clone()),
            );
        }
        for (name, bytes) in &b.binary_files {
            if name.ends_with(".wir") {
                static_files.insert(
                    format!("{prefix}/{name}"),
                    ("application/octet-stream", bytes.clone()),
                );
            }
        }
        static_files.insert(
            format!("{prefix}/app.css"),
            ("text/css; charset=utf-8", b.app_css.as_bytes().to_vec()),
        );
        static_files.insert(
            format!("{prefix}/dom-shell.mjs"),
            (
                "text/javascript; charset=utf-8",
                b.dom_shell_mjs.as_bytes().to_vec(),
            ),
        );
        static_files.insert(
            format!("{prefix}/manifest.json"),
            (
                "application/json; charset=utf-8",
                b.manifest_json.as_bytes().to_vec(),
            ),
        );
    }
    static_files.insert(
        "/runtime/actor_wasm_runtime_core.wasm".to_owned(),
        ("application/wasm", actor_wasm),
    );
    static_files.insert(
        "/runtime/fetch_broker_wasm.wasm".to_owned(),
        ("application/wasm", broker_wasm),
    );
    static_files.insert(
        "/caps/sankey-layout-v1.wasm".to_owned(),
        ("application/wasm", sankey_wasm),
    );
    static_files.insert(
        "/caps/gateway-capability-v1.wasm".to_owned(),
        ("application/wasm", gateway_wasm),
    );
    static_files.insert(
        "/caps/rogue-transport.wasm".to_owned(),
        ("application/wasm", rogue_transport_wasm),
    );
    static_files.insert(
        "/caps/tampered-sankey.wasm".to_owned(),
        ("application/wasm", tampered_sankey_wasm),
    );
    static_files.insert(
        "/caps/forbidden-import.wasm".to_owned(),
        ("application/wasm", forbidden_import_wasm),
    );
    static_files.insert(
        "/caps/schema-mismatch.wasm".to_owned(),
        ("application/wasm", schema_mismatch_wasm),
    );

    let state = Arc::new(E2eServerState {
        static_files,
        scenarios,
        scenario_hits: AtomicUsize::new(0),
        rogue_hits: AtomicUsize::new(0),
    });

    // Serve directly on the already-bound loopback listener matching `origin`.
    listener.set_nonblocking(true).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_bg = Arc::clone(&stop);
    let state_bg = Arc::clone(&state);
    let server_handle = thread::spawn(move || {
        while !stop_bg.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((stream, _)) => {
                    let st = Arc::clone(&state_bg);
                    thread::spawn(move || handle_e2e_client(stream, &st));
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(8));
                }
                Err(_) => break,
            }
        }
    });
    let _guard = LoopbackServer {
        addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port),
        stop,
        handle: Some(server_handle),
    };

    let browser_bin = find_browser();
    let work_dir = unique_temp_dir("cdp");
    let profile_dir = work_dir.join("profile");
    fs::create_dir_all(&profile_dir).unwrap();

    let mut child = ProcessCommand::new(&browser_bin)
        .args([
            "--headless=new",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-networking",
            "--disable-background-mode",
            "--disable-component-update",
            "--disable-sync",
            "--disable-extensions",
            "--disable-breakpad",
            "--window-size=1440,960",
            "--remote-debugging-port=0",
        ])
        .arg(format!("--user-data-dir={}", profile_dir.display()))
        .arg("about:blank")
        .stdout(Stdio::null())
        .stderr(Stdio::from(
            fs::File::create(work_dir.join("browser.stderr.log")).unwrap(),
        ))
        .spawn()
        .expect("launch Chromium");

    let active_port_file = profile_dir.join("DevToolsActivePort");
    let test_res = (|| -> Result<(), Box<dyn std::error::Error>> {
        let mut cdp = CdpClient::connect_when_ready(&active_port_file, Duration::from_secs(15))?;
        cdp.call("Runtime.enable", json!({}))?;
        cdp.call("Page.navigate", json!({ "url": format!("{origin}/") }))?;

        // ---- Control 1: Happy path ----
        wait_until(
            &mut cdp,
            "document.documentElement.dataset.ready === 'true' && document.querySelectorAll('#app path.sankey-ribbon').length >= 40 && document.querySelectorAll('#app g.sankey-node-group').length >= 20",
            "Sankey WASM layout did not render pure .wodget SVG ribbons and nodes",
        )?;

        // Assert 0 B app.js and 0 B ses.js loaded.
        let resources =
            cdp.eval_json("performance.getEntriesByType('resource').map(e => e.name)")?;
        for url in resources.as_array().ok_or("missing resource list")? {
            let s = url.as_str().unwrap_or("");
            assert!(!s.contains("app.js"), "must not load app.js: {s}");
            assert!(!s.contains("ses.js"), "must not load ses.js: {s}");
        }

        // Verify valid cubic-Bezier SVG path_d & positive stroke-width from sankey_layout_v1.wasm.
        let geom_ok = cdp.eval_json(
            "Array.from(document.querySelectorAll('#app path.sankey-ribbon')).every(p => (p.getAttribute('d') || '').startsWith('M') && Number(p.getAttribute('stroke-width')) > 0)",
        )?;
        assert_eq!(
            geom_ok.as_bool(),
            Some(true),
            "expected valid M... cubic-Bezier ribbons with positive stroke-width"
        );

        let stats_initial = cdp.eval_json("window.__SANKEY_E2E__.handle.getStats()")?;
        let initial_calls = stats_initial["wasmCapCalls"].as_u64().unwrap_or(0);
        assert!(
            initial_calls >= 2,
            "expected >= 2 WASM capability calls (load_scenario + compute_sankey), got {stats_initial}"
        );
        assert_eq!(stats_initial["compiledActorJsBytes"].as_u64(), Some(0));
        assert_eq!(stats_initial["sesJsBytes"].as_u64(), Some(0));

        // Click a node -> isolates multi-hop upstream/downstream ribbons using WASM upstream_ids/downstream_ids!
        cdp.eval_json("document.querySelector('#app g.sankey-node-group').dispatchEvent(new MouseEvent('click', { bubbles: true }))")?;
        wait_until(
            &mut cdp,
            "document.querySelectorAll('#app path.ribbon-focus').length > 0 && document.querySelectorAll('#app path.ribbon-dim').length > 0 && document.querySelectorAll('#app g.node-selected').length === 1",
            "clicking Sankey node did not isolate upstream/downstream ribbons",
        )?;

        // Keyboard Enter on the selected node toggles isolation off, and Enter again re-isolates it!
        cdp.eval_json("document.querySelector('#app g.sankey-node-group').dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }))")?;
        wait_until(
            &mut cdp,
            "document.querySelectorAll('#app g.node-selected').length === 0 && document.querySelectorAll('#app path.ribbon-focus').length === 0",
            "Enter keydown on selected Sankey node did not clear isolation",
        )?;
        cdp.eval_json("document.querySelector('#app g.sankey-node-group').dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }))")?;
        wait_until(
            &mut cdp,
            "document.querySelectorAll('#app path.ribbon-focus').length > 0 && document.querySelectorAll('#app g.node-selected').length === 1",
            "Enter keydown on Sankey node did not re-isolate upstream/downstream ribbons",
        )?;

        // Switch relaxation iterations (24 -> 48) -> recomputes LIVE in sankey_layout_v1.wasm without re-fetching scenario!
        let hits_before_iter = state.scenario_hits.load(Ordering::SeqCst);
        cdp.eval_json("document.querySelector('#app .iter-btn-48').click()")?;
        wait_until(
            &mut cdp,
            &format!(
                "window.__SANKEY_E2E__.handle.getStats().wasmCapCalls > {initial_calls} && document.body.innerText.includes('48 iterations')"
            ),
            "changing relaxation iterations did not recompute live in WASM",
        )?;
        assert_eq!(
            state.scenario_hits.load(Ordering::SeqCst),
            hits_before_iter,
            "iteration change should recompute layout locally in WASM without re-fetching scenario API"
        );

        // Switch scenario to 2035 High-Renewables -> fetches new raw graph + recomputes in WASM!
        let calls_before_sc = cdp
            .eval_json("window.__SANKEY_E2E__.handle.getStats().wasmCapCalls")?
            .as_u64()
            .unwrap_or(0);
        cdp.eval_json("Array.from(document.querySelectorAll('#app .scenario-btn')).find(b => b.textContent.includes('2035')).click()")?;
        wait_until(
            &mut cdp,
            &format!(
                "document.body.innerText.includes('2035 High-Renewables') && document.body.innerText.includes('78%') && window.__SANKEY_E2E__.handle.getStats().wasmCapCalls >= {}",
                calls_before_sc + 2
            ),
            "switching scenario did not recompute 2035 High-Renewables in WASM",
        )?;

        // ---- Controls 2, 3, 4, 5: Security & Schema Negative Controls ----
        let neg = cdp.eval_promise("window.__SANKEY_E2E__.runNegativeControls()")?;

        // Control 2: Rogue transport WASM -> rejected as `denied`, 0 fetches to /evil!
        let rogue_err = neg["rogue"]["errorText"].as_str().unwrap_or("");
        assert!(
            rogue_err.contains("local-only capability")
                || rogue_err.contains("no transport authority"),
            "Control 2 (rogue transport): expected local-only denial message, got: {neg}"
        );
        assert!(
            neg["rogue"]["stats"]["blockedAttacks"]
                .as_u64()
                .unwrap_or(0)
                >= 1,
            "Control 2: expected blockedAttacks >= 1: {}",
            neg["rogue"]
        );
        assert_eq!(neg["rogue"]["ribbonCount"].as_u64(), Some(0));
        assert_eq!(
            neg["rogue"]["stillPending"].as_bool(),
            Some(false),
            "Control 2: rogue transport denial must NOT strand pending layout resource"
        );
        assert_eq!(
            neg["rogue"]["interactiveAfterError"].as_bool(),
            Some(true),
            "Control 2: actor must remain responsive after rogue transport denial"
        );
        assert_eq!(
            state.rogue_hits.load(Ordering::SeqCst),
            0,
            "Control 2: rogue transport WASM must produce ZERO network fetches!"
        );

        // Control 3: Tampered binary -> CAP_DIGEST_MISMATCH
        let tampered_direct = neg["tamperedDirect"].as_str().unwrap_or("");
        let tampered_mount_err = neg["tamperedMount"]["errorText"].as_str().unwrap_or("");
        assert!(
            tampered_direct.contains("CAP_DIGEST_MISMATCH"),
            "Control 3: direct verifyWasmCapability must reject with CAP_DIGEST_MISMATCH, got: {tampered_direct}"
        );
        assert!(
            tampered_mount_err.contains("CAP_DIGEST_MISMATCH"),
            "Control 3: mount() preload must reject tampered binary with CAP_DIGEST_MISMATCH, got: {tampered_mount_err}"
        );
        assert!(
            neg["tamperedMount"]["stats"]["digestRejections"]
                .as_u64()
                .unwrap_or(0)
                >= 1
        );
        assert_eq!(neg["tamperedMount"]["ribbonCount"].as_u64(), Some(0));
        assert_eq!(
            neg["tamperedMount"]["stillPending"].as_bool(),
            Some(false),
            "Control 3: digest mismatch must NOT strand pending layout resource"
        );
        assert_eq!(
            neg["tamperedMount"]["interactiveAfterError"].as_bool(),
            Some(true),
            "Control 3: actor must remain responsive after digest mismatch"
        );

        // Control 4: Forbidden import (`env.fetch`) -> CAP_FORBIDDEN_IMPORT
        let forbidden_direct = neg["forbiddenDirect"].as_str().unwrap_or("");
        let forbidden_mount_err = neg["forbiddenMount"]["errorText"].as_str().unwrap_or("");
        assert!(
            forbidden_direct.contains("CAP_FORBIDDEN_IMPORT"),
            "Control 4: direct verifyWasmCapability must reject with CAP_FORBIDDEN_IMPORT, got: {forbidden_direct}"
        );
        assert!(
            forbidden_mount_err.contains("CAP_FORBIDDEN_IMPORT"),
            "Control 4: mount() preload must reject env.fetch import with CAP_FORBIDDEN_IMPORT, got: {forbidden_mount_err}"
        );
        assert!(
            neg["forbiddenMount"]["stats"]["importRejections"]
                .as_u64()
                .unwrap_or(0)
                >= 1
        );
        assert_eq!(neg["forbiddenMount"]["ribbonCount"].as_u64(), Some(0));
        assert_eq!(
            neg["forbiddenMount"]["stillPending"].as_bool(),
            Some(false),
            "Control 4: forbidden import rejection must NOT strand pending layout resource"
        );
        assert_eq!(
            neg["forbiddenMount"]["interactiveAfterError"].as_bool(),
            Some(true),
            "Control 4: actor must remain responsive after forbidden import rejection"
        );

        // Control 5: Schema mismatch (`{}` missing nodes/links) -> WIR1 TypeSpec::Record decode rejection without stranding!
        let schema_err = neg["schema"]["errorText"].as_str().unwrap_or("");
        assert!(
            schema_err.contains("record field count mismatch")
                || schema_err.contains("missing required record field"),
            "Control 5: expected WIR1 TypeSpec::Record decode rejection in actor UI, got: {schema_err}"
        );
        assert!(
            neg["schema"]["stats"]["wasmCapCalls"].as_u64().unwrap_or(0) >= 2,
            "Control 5: expected >= 2 WASM capability calls (load_scenario + compute_sankey returning rc=2 before WIR1 schema rejection), got: {}",
            neg["schema"]
        );
        assert_eq!(
            neg["schema"]["stats"]["blockedAttacks"].as_u64(),
            Some(0),
            "Control 5: schema mismatch must fail at WIR1 decode, not broker denial: {}",
            neg["schema"]
        );
        assert_eq!(neg["schema"]["ribbonCount"].as_u64(), Some(0));
        assert_eq!(
            neg["schema"]["stillPending"].as_bool(),
            Some(false),
            "Control 5: schema mismatch must NOT strand pending layout resource"
        );
        assert_eq!(
            neg["schema"]["interactiveAfterError"].as_bool(),
            Some(true),
            "Control 5: actor must remain responsive after schema rejection"
        );

        assert!(
            cdp.console_errors.is_empty(),
            "unexpected browser console errors: {:?}",
            cdp.console_errors
        );

        Ok(())
    })();

    let _ = child.kill();
    let _ = child.wait();
    let _ = fs::remove_dir_all(&work_dir);

    if let Err(err) = test_res {
        panic!("Chromium Sankey WASM layout E2E failed: {err}");
    }
}
