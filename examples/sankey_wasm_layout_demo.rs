//! Pure-Rust local demo server for the Confined-WASM Sankey Layout sample app
//! (`examples/sankey-wasm-layout/`).
//!
//! Compiles `examples/sankey-wasm-layout/` via `compile_wasm_neutral_linked`
//! (`value_profile: ValueProfile::Complete`, `0 B app.js`, `0 B ses.js`) with:
//! - `platform.layout.sankey.v1` (`compute_sankey`): `Trust::ConfinedWasm`,
//!   `allowed_imports: []`, zero transport ports (`local_only: true`), pinned to
//!   the live SHA-256 digest of `sankey_layout_v1.wasm`.
//! - `sankey.scenario_api.v1` (`load_scenario`): `Trust::ConfinedWasm` neutral
//!   loopback API binding backed by `gateway_capability_wasm.wasm` with a
//!   verified `CheckedPlan` for `POST http://127.0.0.1:<port>/api/sankey/scenario`.
//!
//! Usage:
//!   cargo run --locked --example sankey_wasm_layout_demo -- [PORT]
//!
//! Default port is `8791`. All datasets in `scenarios.json` are synthetic,
//! local-only, and contain ZERO layout geometry.

use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    env, fs,
    io::{self, Read, Write},
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
use wodget::{
    boundary::admission as boundary,
    check::Policy,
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
    wasm::{ValueProfile, WasmBundle, WasmEmitOptions, compile_wasm_neutral_linked},
    web::profile::Profile,
};

const DEFAULT_PORT: u16 = 8791;
const MAX_HTTP_HEADER_BYTES: usize = 16_384;
const MAX_HTTP_BODY_BYTES: usize = 65_536;

const WASI_SHIM_IMPORTS: &[&str] = &[
    "wasi_snapshot_preview1.environ_get",
    "wasi_snapshot_preview1.environ_sizes_get",
    "wasi_snapshot_preview1.fd_write",
    "wasi_snapshot_preview1.proc_exit",
];

#[derive(Deserialize)]
struct ScenarioRequest {
    #[serde(default)]
    dataset_id: String,
    #[serde(default)]
    scenario_id: String,
}

struct ServerState {
    csp: String,
    index_html: Vec<u8>,
    host_mount_mjs: Vec<u8>,
    bundle: WasmBundle,
    actor_wasm: Vec<u8>,
    broker_wasm: Vec<u8>,
    sankey_layout_wasm: Vec<u8>,
    gateway_wasm: Vec<u8>,
    scenarios: BTreeMap<String, Vec<u8>>,
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

struct LoadedWasm {
    bytes: Vec<u8>,
    path: PathBuf,
}

struct WasmArtifacts {
    sankey_layout: LoadedWasm,
    actor: LoadedWasm,
    broker: LoadedWasm,
    gateway: LoadedWasm,
}

fn find_first_existing(label: &str, candidates: &[PathBuf]) -> io::Result<LoadedWasm> {
    for path in candidates {
        if path.is_file() {
            return Ok(LoadedWasm {
                bytes: fs::read(path)?,
                path: path.clone(),
            });
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        format!(
            "missing prebuilt {label}; checked:\n  {}",
            candidates
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join("\n  ")
        ),
    ))
}

fn load_wasm_artifacts(repo_root: &Path) -> io::Result<WasmArtifacts> {
    let mut sankey_candidates = Vec::new();
    if let Ok(p) = env::var("WODGET_SANKEY_LAYOUT_WASM") {
        sankey_candidates.push(PathBuf::from(p));
    }
    sankey_candidates.push(repo_root.join(
        "crates/layout-capabilities/target/wasm32-unknown-unknown/release/sankey_layout_v1.wasm",
    ));

    let mut actor_candidates = Vec::new();
    if let Ok(p) = env::var("WODGET_ACTOR_WASM") {
        actor_candidates.push(PathBuf::from(p));
    }
    actor_candidates.push(repo_root.join(
        "crates/actor-wasm-runtime/target/wasm32-wasip1/release/actor_wasm_runtime_core.wasm",
    ));
    actor_candidates
        .push(repo_root.join(
            "crates/actor-wasm-runtime/target/wasm32-wasip1/release/actor_wasm_runtime.wasm",
        ));

    let mut broker_candidates = Vec::new();
    if let Ok(p) = env::var("WODGET_BROKER_WASM") {
        broker_candidates.push(PathBuf::from(p));
    }
    broker_candidates.push(
        repo_root
            .join("crates/fetch-broker-wasm/target/wasm32-wasip1/release/fetch_broker_wasm.wasm"),
    );

    let mut gateway_candidates = Vec::new();
    if let Ok(p) = env::var("WODGET_GATEWAY_WASM") {
        gateway_candidates.push(PathBuf::from(p));
    }
    gateway_candidates.push(repo_root.join(
        "crates/gateway-capability-wasm/target/wasm32-wasip1/release/gateway_capability_wasm.wasm",
    ));

    Ok(WasmArtifacts {
        sankey_layout: find_first_existing("sankey_layout_v1.wasm", &sankey_candidates)?,
        actor: find_first_existing("actor_wasm_runtime*.wasm", &actor_candidates)?,
        broker: find_first_existing("fetch_broker_wasm.wasm", &broker_candidates)?,
        gateway: find_first_existing("gateway_capability_wasm.wasm", &gateway_candidates)?,
    })
}

fn load_scenarios(repo_root: &Path) -> io::Result<BTreeMap<String, Vec<u8>>> {
    let path = repo_root.join("examples/sankey-wasm-layout/scenarios.json");
    let raw = fs::read_to_string(&path)?;
    let parsed: Value = serde_json::from_str(&raw)
        .map_err(|err| io::Error::other(format!("scenarios.json parse error: {err}")))?;
    let obj = parsed
        .get("scenarios")
        .and_then(Value::as_object)
        .ok_or_else(|| io::Error::other("scenarios.json missing `scenarios` object"))?;
    let mut map = BTreeMap::new();
    for (key, value) in obj {
        let bytes = serde_json::to_vec(value)
            .map_err(|err| io::Error::other(format!("serialize scenario `{key}`: {err}")))?;
        map.insert(key.clone(), bytes);
    }
    if !map.contains_key("energy/baseline") {
        return Err(io::Error::other(
            "scenarios.json missing default `energy/baseline` entry",
        ));
    }
    Ok(map)
}

fn build_neutral_admission(
    origin: &str,
    sankey_wasm_digest: &str,
    gateway_wasm_digest: &str,
) -> io::Result<(
    NeutralInputs,
    boundary::Policy,
    BTreeMap<String, neutral_plans::CheckedPlan>,
)> {
    let inv_plan = json!({
        "schema_version": 1,
        "family": "invocation",
        "audience": "current_invocation",
        "destination": "host:invocation"
    });
    let inv_digest = sha256_hex(
        &serde_json::to_vec(&inv_plan)
            .map_err(|e| io::Error::other(format!("serialize invocation plan: {e}")))?,
    );

    // 1. Verified transport plan for `load_scenario` -> POST http://127.0.0.1:<port>/api/sankey/scenario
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
    let checked_scenario_plan = neutral_plans::parse(&scenario_plan_json.to_string())
        .map_err(|e| io::Error::other(format!("parse scenario transport plan: {e:?}")))?;
    let scenario_plan_digest = checked_scenario_plan.digest().to_owned();

    // 2. Contract for `sankey.scenario_api.v1` (`load_scenario`)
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
    .map_err(|e| io::Error::other(format!("build scenario contract: {e}")))?;
    let checked_scenario_contract = neutral_contract::validate(scenario_contract.clone())
        .map_err(|e| io::Error::other(format!("validate scenario contract: {e:?}")))?;
    let scenario_contract_digest = checked_scenario_contract.digest();

    // 3. Contract for `platform.layout.sankey.v1` (`compute_sankey`, ZERO transport ports -> local_only: true!)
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
    .map_err(|e| io::Error::other(format!("build layout contract: {e}")))?;
    let checked_layout_contract = neutral_contract::validate(layout_contract.clone())
        .map_err(|e| io::Error::other(format!("validate layout contract: {e:?}")))?;
    let layout_contract_digest = checked_layout_contract.digest();

    // 4. Bindings (`Trust::ConfinedWasm`)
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
    .map_err(|e| io::Error::other(format!("build scenario manifest: {e}")))?;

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
    .map_err(|e| io::Error::other(format!("build layout manifest: {e}")))?;

    let checked_contracts = BTreeMap::from([
        (scenario_contract_digest.clone(), checked_scenario_contract),
        (layout_contract_digest.clone(), checked_layout_contract),
    ]);
    let checked_scenario_binding =
        neutral_binding::validate(scenario_manifest.clone(), &checked_contracts)
            .map_err(|e| io::Error::other(format!("validate scenario binding: {e:?}")))?;
    let checked_layout_binding =
        neutral_binding::validate(layout_manifest.clone(), &checked_contracts)
            .map_err(|e| io::Error::other(format!("validate layout binding: {e:?}")))?;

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
    let inputs = NeutralInputs::validate(package)
        .map_err(|e| io::Error::other(format!("validate neutral package: {e:?}")))?;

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
    .map_err(|e| io::Error::other(format!("build operator approval: {e}")))?;

    let checked_plans = BTreeMap::from([(scenario_plan_digest, checked_scenario_plan)]);
    Ok((inputs, approval, checked_plans))
}

fn build_host_html(csp: &str) -> Vec<u8> {
    format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta http-equiv="Content-Security-Policy" content="{csp}">
<title>Wodget WASM Layout · Interactive Sankey Studio</title>
<link rel="stylesheet" href="/app.css">
</head>
<body>
<main id="app" class="sankey-wasm-studio"></main>
<script type="module" src="/host-mount.mjs"></script>
</body>
</html>
"#
    )
    .into_bytes()
}

fn build_host_mount_mjs(origin_id: usize) -> Vec<u8> {
    format!(
        r#"import {{ mount }} from '/dom-shell.mjs';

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

const handle = await mount(document.getElementById('app'), {{
  config: '/manifest.json',
  wir: '/app.wir',
  actorWasm: '/actor_wasm_runtime_core.wasm',
  brokerWasm: '/fetch_broker_wasm.wasm',
  capabilities: {{
    'platform.layout.sankey.v1': {{
      kind: 'wasm',
      url: '/platform-caps/sankey-layout-v1.wasm',
    }},
    'sankey.scenario_api.v1': {{
      kind: 'wasm',
      url: '/platform-caps/gateway-capability-v1.wasm',
      plan: scenarioApiPlan,
      opId: 0,
    }},
  }},
}});

globalThis.__SANKEY_WASM_DEMO__ = Object.freeze({{ handle }});
document.documentElement.dataset.ready = 'true';
"#
    )
    .into_bytes()
}

fn read_http_request(stream: &mut TcpStream) -> io::Result<Option<(String, String, Vec<u8>)>> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut buf = Vec::with_capacity(2048);
    let mut chunk = [0u8; 1024];
    let header_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        if buf.len() >= MAX_HTTP_HEADER_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "HTTP headers exceed limit",
            ));
        }
        match stream.read(&mut chunk) {
            Ok(0) => return Ok(None),
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(err) => return Err(err),
        }
    };
    let head_text = String::from_utf8_lossy(&buf[..header_end]);
    let mut lines = head_text.lines();
    let Some(req_line) = lines.next() else {
        return Ok(None);
    };
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_owned();
    let raw_target = parts.next().unwrap_or("/");
    let path = raw_target.split('?').next().unwrap_or("/").to_owned();
    let mut content_len = 0usize;
    for line in lines {
        if let Some((k, v)) = line.split_once(':')
            && k.eq_ignore_ascii_case("content-length")
            && let Ok(n) = v.trim().parse::<usize>()
        {
            content_len = n;
        }
    }
    if content_len > MAX_HTTP_BODY_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "HTTP body exceeds limit",
        ));
    }
    let mut body = buf[header_end..].to_vec();
    while body.len() < content_len {
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(content_len);
    Ok(Some((method, path, body)))
}

fn write_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    csp: &str,
    body: &[u8],
) {
    let header = format!(
        "HTTP/1.1 {status}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         Content-Security-Policy: {csp}\r\n\
         X-Content-Type-Options: nosniff\r\n\
         Cache-Control: no-store\r\n\
         Connection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(body);
}

fn handle_client(mut stream: TcpStream, state: &ServerState) {
    let Ok(Some((method, path, body))) = read_http_request(&mut stream) else {
        return;
    };

    if method == "POST" && path == "/api/sankey/scenario" {
        let req: ScenarioRequest = serde_json::from_slice(&body).unwrap_or(ScenarioRequest {
            dataset_id: "energy".to_owned(),
            scenario_id: "baseline".to_owned(),
        });
        let ds = if req.dataset_id.is_empty() {
            "energy"
        } else {
            req.dataset_id.as_str()
        };
        let sc = if req.scenario_id.is_empty() {
            "baseline"
        } else {
            req.scenario_id.as_str()
        };
        let key = format!("{ds}/{sc}");
        let payload = state
            .scenarios
            .get(&key)
            .or_else(|| state.scenarios.get(&format!("{ds}/baseline")))
            .or_else(|| state.scenarios.get("energy/baseline"))
            .map(Vec::as_slice)
            .unwrap_or(b"{}");
        write_response(
            &mut stream,
            "200 OK",
            "application/json; charset=utf-8",
            &state.csp,
            payload,
        );
        return;
    }

    if method != "GET" {
        write_response(
            &mut stream,
            "405 Method Not Allowed",
            "text/plain; charset=utf-8",
            &state.csp,
            b"method not allowed",
        );
        return;
    }

    match path.as_str() {
        "/" | "/index.html" => write_response(
            &mut stream,
            "200 OK",
            "text/html; charset=utf-8",
            &state.csp,
            &state.index_html,
        ),
        "/host-mount.mjs" => write_response(
            &mut stream,
            "200 OK",
            "text/javascript; charset=utf-8",
            &state.csp,
            &state.host_mount_mjs,
        ),
        "/dom-shell.mjs" => write_response(
            &mut stream,
            "200 OK",
            "text/javascript; charset=utf-8",
            &state.csp,
            state.bundle.dom_shell_mjs.as_bytes(),
        ),
        "/app.css" => write_response(
            &mut stream,
            "200 OK",
            "text/css; charset=utf-8",
            &state.csp,
            state.bundle.app_css.as_bytes(),
        ),
        "/app.wir" if state.bundle.app_wir.is_some() => write_response(
            &mut stream,
            "200 OK",
            "application/octet-stream",
            &state.csp,
            state.bundle.app_wir.as_deref().unwrap_or_default(),
        ),
        p if p.starts_with("/actor-")
            && p.ends_with(".wir")
            && state.bundle.binary_files.contains_key(&p[1..]) =>
        {
            write_response(
                &mut stream,
                "200 OK",
                "application/octet-stream",
                &state.csp,
                &state.bundle.binary_files[&p[1..]],
            )
        }
        "/manifest.json" => write_response(
            &mut stream,
            "200 OK",
            "application/json; charset=utf-8",
            &state.csp,
            state.bundle.manifest_json.as_bytes(),
        ),
        "/actor_wasm_runtime_core.wasm" | "/actor_wasm_runtime.wasm" => write_response(
            &mut stream,
            "200 OK",
            "application/wasm",
            &state.csp,
            &state.actor_wasm,
        ),
        "/fetch_broker_wasm.wasm" => write_response(
            &mut stream,
            "200 OK",
            "application/wasm",
            &state.csp,
            &state.broker_wasm,
        ),
        "/platform-caps/sankey-layout-v1.wasm" => write_response(
            &mut stream,
            "200 OK",
            "application/wasm",
            &state.csp,
            &state.sankey_layout_wasm,
        ),
        "/platform-caps/gateway-capability-v1.wasm" => write_response(
            &mut stream,
            "200 OK",
            "application/wasm",
            &state.csp,
            &state.gateway_wasm,
        ),
        _ => write_response(
            &mut stream,
            "404 Not Found",
            "text/plain; charset=utf-8",
            &state.csp,
            b"not found",
        ),
    }
}

fn main() -> io::Result<()> {
    let port: u16 = env::args()
        .nth(1)
        .map(|arg| {
            arg.parse::<u16>()
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, format!("bad port: {e}")))
        })
        .transpose()?
        .unwrap_or(DEFAULT_PORT);

    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let artifacts = load_wasm_artifacts(&repo_root)?;
    let sankey_layout_wasm = artifacts.sankey_layout.bytes;
    let sankey_wasm_path = artifacts.sankey_layout.path;
    let actor_wasm = artifacts.actor.bytes;
    let actor_wasm_path = artifacts.actor.path;
    let broker_wasm = artifacts.broker.bytes;
    let broker_wasm_path = artifacts.broker.path;
    let gateway_wasm = artifacts.gateway.bytes;
    let gateway_wasm_path = artifacts.gateway.path;

    let scenarios = load_scenarios(&repo_root)?;
    let listener = TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port))?;
    let actual_port = listener.local_addr()?.port();
    let origin = format!("http://127.0.0.1:{actual_port}");

    let sankey_digest = sha256_hex(&sankey_layout_wasm);
    let gateway_digest = sha256_hex(&gateway_wasm);

    let t0 = Instant::now();
    let entry = repo_root.join("examples/sankey-wasm-layout/app.wodget");
    let policy_path = repo_root.join("examples/sankey-wasm-layout/policy.json");
    let policy_text = fs::read_to_string(&policy_path)?;
    let policy = Policy::from_json(&policy_text)
        .map_err(|err| io::Error::other(format!("policy parse error: {err}")))?;
    let linked = source_files::load(&entry, None)
        .map_err(|err| io::Error::other(format!("module load error: {err}")))?;

    let (inputs, approval, checked_plans) =
        build_neutral_admission(&origin, &sankey_digest, &gateway_digest)?;

    let options = WasmEmitOptions {
        value_profile: Some(ValueProfile::Complete),
        embed: true,
        neutral_plans: checked_plans,
        ..WasmEmitOptions::default()
    };
    let bundle = compile_wasm_neutral_linked(
        &linked,
        &policy,
        Profile::Legacy,
        &inputs,
        &approval,
        &options,
    )
    .map_err(|err| io::Error::other(format!("compile_wasm_neutral_linked failed: {err}")))?;
    let compile_ms = t0.elapsed().as_secs_f64() * 1000.0;

    // Verify `pn3.embed.wasm.confined.v1` classification and `local_only` confinement!
    let fp = &bundle.manifest.fetch_profile;
    if fp.scope != "pn3.embed.wasm.confined.v1" || fp.ses_required {
        return Err(io::Error::other(format!(
            "unexpected fetch_profile classification: scope={} ses_required={}",
            fp.scope, fp.ses_required
        )));
    }
    if fp.status != FetchProfileStatus::ApplicableConditional {
        return Err(io::Error::other(format!(
            "expected fetch_profile status `applicable_conditional`, got {:?} (reasons={:?})",
            fp.status, fp.reasons
        )));
    }

    let layout_slot = *bundle
        .manifest
        .op_to_slot
        .get("compute_sankey")
        .ok_or_else(|| io::Error::other("missing compute_sankey route slot"))?;
    let layout_route = &bundle.manifest.routes[layout_slot];
    if !layout_route.local_only || layout_route.origin.is_some() || layout_route.method != "NONE" {
        return Err(io::Error::other(
            "compute_sankey route must be local_only with zero transport authority",
        ));
    }

    let origin_id = bundle
        .manifest
        .origins
        .get(&origin)
        .copied()
        .ok_or_else(|| io::Error::other("missing approved loopback origin_id in manifest"))?;

    let csp = format!(
        "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; connect-src 'self' {origin}; img-src 'self'; base-uri 'none'; form-action 'none'; object-src 'none'"
    );
    let index_html = build_host_html(&csp);
    let host_mount_mjs = build_host_mount_mjs(origin_id);

    println!("====================================================================");
    println!("  Wodget Confined-WASM Sankey Layout Studio");
    println!("  URL:                  {origin}/");
    println!("  API Endpoint:         POST {origin}/api/sankey/scenario");
    println!("  Layout Capability:    /platform-caps/sankey-layout-v1.wasm");
    println!(
        "    binary:             {} ({} B)",
        sankey_wasm_path.display(),
        sankey_layout_wasm.len()
    );
    println!("    sha256:             {sankey_digest}");
    println!("    trust / confinement: confined_wasm | allowed_imports: [] | local_only: true");
    println!(
        "  Gateway Capability:   {} ({} B)",
        gateway_wasm_path.display(),
        gateway_wasm.len()
    );
    println!(
        "  Actor / Broker WASM:  {} | {}",
        actor_wasm_path.display(),
        broker_wasm_path.display()
    );
    println!(
        "  Fetch Profile:        {} ({:?}, ses_required={})",
        fp.scope, fp.status, fp.ses_required
    );
    println!(
        "  Bundle Artifacts:     wir={} B (WIR v{}, profile={:?}) | app.css={} B | app.js=0 B | ses.js=0 B",
        bundle.total_wir_bytes(),
        bundle.manifest.wir_version,
        bundle.manifest.value_profile,
        bundle.app_css.len(),
    );
    println!("  Compiled in:          {compile_ms:.1} ms");
    println!("====================================================================");

    let state = Arc::new(ServerState {
        csp,
        index_html,
        host_mount_mjs,
        bundle,
        actor_wasm,
        broker_wasm,
        sankey_layout_wasm,
        gateway_wasm,
        scenarios,
    });

    for incoming in listener.incoming() {
        let Ok(stream) = incoming else {
            continue;
        };
        let state = Arc::clone(&state);
        thread::spawn(move || handle_client(stream, &state));
    }
    Ok(())
}
