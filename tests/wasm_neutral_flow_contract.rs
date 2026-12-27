use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::PathBuf,
    process::Command as ProcessCommand,
    sync::atomic::{AtomicU64, Ordering},
};
use wodget::{
    backends::{
        wasm::{
            RELAY_KIND_INVALIDATION, RELAY_KIND_STORE, RelayFlowEdge, WasmEmitOptions,
            WasmManifest, compile_wasm_neutral_linked_with_contract,
        },
        web::profile::Profile,
    },
    boundary::admission as boundary,
    check::{ContractOptions, Policy as WodgetPolicy},
    flow_contract::{Contract as FlowContract, RuleStatus, analysis::Limits as FlowLimits},
    modules,
    providers::neutral::{
        abi::{Delivery, Trust},
        admission::{Inputs as NeutralInputs, Package as NeutralPackage},
        binding::{self as neutral_binding, Manifest as NeutralManifest},
        contract::{
            self as neutral_contract, Contract as NeutralContract, Limits as NeutralLimits,
        },
    },
};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn unique_temp_dir(tag: &str) -> PathBuf {
    let n = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "wodget-pn-wasm-fc-{tag}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp test dir");
    dir
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

fn unminified_options(per_actor_isolation: bool) -> WasmEmitOptions {
    WasmEmitOptions {
        minify_js: false,
        per_actor_isolation,
        ..WasmEmitOptions::default()
    }
}

struct NeutralRelayFixture {
    inputs: NeutralInputs,
    package_json: String,
    approval: boundary::Policy,
    policy: WodgetPolicy,
}

/// Builds a two-actor provider-neutral (`ConfinedWasm`) fixture with:
/// - Shared store `shared { note: text }` + write capability `write_note` (`intake` -> `publisher`)
/// - Local `ConfinedWasm` neutral mutation `send_secret(text) -> text` (used by `intake`)
/// - Local `ConfinedWasm` neutral mutation `send_public(text) -> text` (used by `intake` & `publisher`)
fn build_two_actor_neutral_fixture() -> NeutralRelayFixture {
    let inv_plan = json!({
        "schema_version": 1,
        "family": "invocation",
        "audience": "current_invocation",
        "destination": "host:invocation"
    });
    let inv_digest = sha256_hex(&serde_json::to_vec(&inv_plan).unwrap());

    let mut operations = serde_json::Map::new();
    let mut exports = serde_json::Map::new();
    let mut operator_exports = serde_json::Map::new();
    let mut policy_operations = serde_json::Map::new();
    let mut policy_providers = serde_json::Map::new();

    for op_name in ["send_secret", "send_public"] {
        let ports = vec![
            json!({"id":"pn.identity","direction":"ingress","family":"identity","schema":{"kind":"text"}}),
            json!({"id":"pn.completion","direction":"ingress","family":"completion","schema":{"kind":"bool"}}),
        ];
        let mut grants = serde_json::Map::new();
        grants.insert(
            "pn.identity".into(),
            json!({"direction":"ingress","family":"identity","audience":"current_invocation","destination":"host:invocation","plan_digest":&inv_digest}),
        );
        grants.insert(
            "pn.completion".into(),
            json!({"direction":"ingress","family":"completion","audience":"current_invocation","destination":"host:invocation","plan_digest":&inv_digest}),
        );

        operations.insert(
            op_name.into(),
            json!({
                "kind": "mutation",
                "input": {"kind": "text"},
                "output": {"kind": "text"},
                "ports": ports,
                "limits": NeutralLimits::default(),
                "errors": "host_failure1",
                "retry": "no_automatic_retry"
            }),
        );
        exports.insert(
            op_name.into(),
            json!({"contract_digest": "", "operation": op_name, "ports": grants}),
        );
        operator_exports.insert(
            op_name.into(),
            json!({"contract_digest": "", "operation": op_name, "kind": "mutation", "limits": NeutralLimits::default(), "ports": grants}),
        );
        policy_operations.insert(
            op_name.into(),
            json!({"kind": "mutation", "input": "text", "output": "text", "binding": op_name}),
        );
        policy_providers.insert(
            op_name.into(),
            json!({"transport": "neutral", "configuration": {"binding": "pn.cap", "export": op_name}}),
        );
    }

    let raw_contract: NeutralContract = serde_json::from_value(json!({
        "schema_version": 1,
        "abi": "pn2",
        "codec": "pn_value1",
        "schemas": {},
        "operations": operations
    }))
    .unwrap();
    let checked_contract = neutral_contract::validate(raw_contract.clone()).unwrap();
    let contract_digest = checked_contract.digest();
    for exp in exports.values_mut().chain(operator_exports.values_mut()) {
        exp["contract_digest"] = contract_digest.clone().into();
    }

    let impl_digest = sha256_hex(b"\0asm\x01\0\0\0s5-pn-wasm-flow-contract");
    let manifest: NeutralManifest = serde_json::from_value(json!({
        "schema_version": 1,
        "id": "pn.cap",
        "abi": "pn2",
        "codec": "pn_value1",
        "delivery": Delivery::Runtime,
        "trust": Trust::ConfinedWasm,
        "instance_scope": "invocation",
        "implementation_digest": &impl_digest,
        "source_digest": &impl_digest,
        "allowed_imports": ["wasi_snapshot_preview1.fd_write"],
        "configuration": {
            "contract_digest": &contract_digest,
            "schema": {"kind": "bool"},
            "custody": "browser",
            "value": {"tag": "bool", "value": false}
        },
        "exports": exports
    }))
    .unwrap();
    let checked_binding = neutral_binding::validate(
        manifest.clone(),
        &BTreeMap::from([(contract_digest.clone(), checked_contract)]),
    )
    .unwrap();
    let package = NeutralPackage {
        schema_version: 1,
        contracts: BTreeMap::from([(contract_digest, raw_contract)]),
        bindings: BTreeMap::from([("pn.cap".into(), manifest)]),
    };
    let package_json = serde_json::to_string_pretty(&package).unwrap();
    let inputs = NeutralInputs::validate(package).expect("validate neutral package");

    let approval: boundary::Policy = serde_json::from_value(json!({
        "schema_version": 2,
        "bindings": {
            "pn.cap": {
                "digest": checked_binding.digest(),
                "delivery": Delivery::Runtime,
                "trust": Trust::ConfinedWasm,
                "exports": operator_exports
            }
        },
        "actors": {
            "intake": {
                "send_secret": {"binding": "pn.cap", "export": "send_secret"},
                "send_public": {"binding": "pn.cap", "export": "send_public"}
            },
            "publisher": {
                "send_public": {"binding": "pn.cap", "export": "send_public"}
            }
        },
        "relays": [
            {
                "location": {
                    "kind": "shared_field",
                    "store": "shared",
                    "field": "note"
                },
                "writers": [
                    {
                        "endpoint": {
                            "actor": "intake",
                            "port": "shared_write",
                            "name": "write_note"
                        }
                    }
                ],
                "readers": [
                    {
                        "endpoint": {
                            "actor": "publisher",
                            "port": "shared_read",
                            "name": "shared.note"
                        }
                    }
                ]
            }
        ]
    }))
    .unwrap();

    let policy = WodgetPolicy::from_value(json!({
        "schema_version": 3,
        "data": {
            "shared": {
                "fields": {
                    "note": "text"
                }
            }
        },
        "capabilities": {
            "write_note": {
                "store": "shared",
                "field": "note"
            }
        },
        "records": {},
        "actors": {
            "intake": {
                "reads": [],
                "uses": ["write_note", "send_secret", "send_public"]
            },
            "publisher": {
                "reads": ["shared"],
                "uses": ["send_public"]
            }
        },
        "operations": policy_operations,
        "providers": policy_providers
    }))
    .unwrap();

    NeutralRelayFixture {
        inputs,
        package_json,
        approval,
        policy,
    }
}

fn forbid_secret_to_public_contract() -> (FlowContract, String) {
    let raw = json!({
        "schema_version": 1,
        "nodes": [
            {
                "id": "secret_in",
                "kind": "source",
                "endpoint": {
                    "kind": "user_input",
                    "input": "actor:intake/secret_in",
                    "field_path": []
                }
            },
            {
                "id": "public_sink",
                "kind": "sink",
                "endpoint": {
                    "kind": "capability_argument",
                    "capability": "send_public",
                    "field_path": []
                }
            }
        ],
        "edges": [
            {
                "id": "no_secret_to_public",
                "from": "secret_in",
                "to": "public_sink",
                "label": "forbid"
            }
        ]
    })
    .to_string();
    let contract = FlowContract::from_boundary(Some(&raw)).expect("parse flow contract");
    (contract, raw)
}

fn link_single(source: &str) -> modules::LinkedProgram {
    modules::link(
        "app.wodget",
        &BTreeMap::from([("app.wodget".to_owned(), source.to_owned())]),
    )
    .expect("link single-file program")
}

const PASSING_TWO_ACTOR_SOURCE: &str = r#"
app "PnWasmFlowPass" {
  layout workspace;
  data shared {
    note: text = "";
  }
  capability write_note writes shared.note;
  capability send_secret mutation(text) -> text;
  capability send_public mutation(text) -> text;

  actor intake {
    uses write_note, send_secret, send_public;
    state secret: text = "";
    state public_msg: text = "";

    action submit_secret() {
      let _r = await send_secret(secret);
    }

    action publish_note() {
      invoke write_note(public_msg);
    }

    view {
      <div>
        <input input="secret_in" type="text" bind:value={secret}>
        <input input="public_in" type="text" bind:value={public_msg}>
        <button on:click={submit_secret()}>Save Secret</button>
        <button on:click={publish_note()}>Publish Public</button>
      </div>
    }
  }

  actor publisher {
    reads shared;
    uses send_public;

    action broadcast() {
      let _r = await send_public(shared.note);
    }

    view {
      <div>
        <p>{shared.note}</p>
        <button on:click={broadcast()}>Broadcast</button>
      </div>
    }
  }
}
"#;

const DIRECT_LEAK_SOURCE: &str = r#"
app "PnWasmFlowDirectLeak" {
  layout workspace;
  data shared {
    note: text = "";
  }
  capability write_note writes shared.note;
  capability send_secret mutation(text) -> text;
  capability send_public mutation(text) -> text;

  actor intake {
    uses write_note, send_secret, send_public;
    state secret: text = "";

    action leak_directly() {
      let _r = await send_public(secret);
    }

    view {
      <div>
        <input input="secret_in" type="text" bind:value={secret}>
        <button on:click={leak_directly()}>Leak</button>
      </div>
    }
  }

  actor publisher {
    reads shared;
    uses send_public;

    action broadcast() {
      let _r = await send_public(shared.note);
    }

    view {
      <div>
        <p>{shared.note}</p>
        <button on:click={broadcast()}>Broadcast</button>
      </div>
    }
  }
}
"#;

const B06_RELAY_LEAK_SOURCE: &str = r#"
app "PnWasmFlowB06RelayLeak" {
  layout workspace;
  data shared {
    note: text = "";
  }
  capability write_note writes shared.note;
  capability send_secret mutation(text) -> text;
  capability send_public mutation(text) -> text;

  actor intake {
    uses write_note, send_secret, send_public;
    state secret: text = "";

    action smuggle_via_store() {
      invoke write_note(secret);
    }

    view {
      <div>
        <input input="secret_in" type="text" bind:value={secret}>
        <button on:click={smuggle_via_store()}>Smuggle</button>
      </div>
    }
  }

  actor publisher {
    reads shared;
    uses send_public;

    action broadcast() {
      let _r = await send_public(shared.note);
    }

    view {
      <div>
        <p>{shared.note}</p>
        <button on:click={broadcast()}>Broadcast</button>
      </div>
    }
  }
}
"#;

#[test]
fn neutral_wasm_passing_flow_contract_legacy_and_option_b_with_ai06() {
    let fixture = build_two_actor_neutral_fixture();
    let linked = link_single(PASSING_TWO_ACTOR_SOURCE);
    let (contract, _) = forbid_secret_to_public_contract();
    let expected_identity = contract.identity();

    for per_actor_isolation in [false, true] {
        let bundle = compile_wasm_neutral_linked_with_contract(
            &linked,
            &fixture.policy,
            Profile::Legacy,
            &fixture.inputs,
            &fixture.approval,
            Some(ContractOptions::new(&contract)),
            &unminified_options(per_actor_isolation),
        )
        .unwrap_or_else(|err| {
            panic!(
                "passing neutral flow contract failed (per_actor_isolation={per_actor_isolation}): {}",
                err.diagnostic
            )
        });

        assert_eq!(bundle.manifest.flow_contract.schema_version, 2);
        assert_eq!(bundle.manifest.flow_contract.status, "checked");
        assert_eq!(
            bundle.manifest.flow_contract.contract_identity,
            expected_identity
        );
        assert_eq!(bundle.manifest.flow_contract.rule_count, 1);

        let evidence: Value = serde_json::from_str(
            bundle
                .extra_text_files
                .get("flow-contract.evidence.json")
                .expect("flow-contract.evidence.json emitted"),
        )
        .expect("parse flow-contract.evidence.json");
        assert_eq!(evidence["schema_version"], 2);
        assert_eq!(evidence["contract_identity"], expected_identity);
        assert_eq!(evidence["status"], "checked");

        assert!(!bundle.extra_text_files.contains_key("app.js"));
        assert!(!bundle.extra_text_files.contains_key("ses.js"));
        assert!(bundle.extra_text_files.contains_key("modules.json"));

        if per_actor_isolation {
            let actor_modules = bundle
                .manifest
                .runtime
                .actor_modules
                .as_ref()
                .expect("Option B bundle emits per-actor modules");
            assert_eq!(actor_modules.len(), 2);
            assert!(bundle.binary_files.contains_key("actor-0.wir"));
            assert!(bundle.binary_files.contains_key("actor-1.wir"));

            let relays = bundle
                .manifest
                .relays
                .as_ref()
                .expect("Option B bundle emits relay manifest");
            assert!(
                !relays.declared_writes.is_empty(),
                "expected B06 declared_writes for write_note"
            );
            assert!(
                !relays.approved_writes.is_empty(),
                "expected B06 approved_writes for write_note"
            );
            assert!(
                !relays.approved_reads.is_empty(),
                "expected B06 approved_reads for shared"
            );
            assert!(
                !relays.flow_graph_relays.is_empty(),
                "expected B06 flow_graph_relays entry"
            );

            // Independently assert AI-06 coverage over the emitted relay manifest.
            for write in &relays.declared_writes {
                if !relays.approved_writes.contains(write) {
                    continue;
                }
                for read in &relays.approved_reads {
                    if read.store_id != write.store_id {
                        continue;
                    }
                    let expected = RelayFlowEdge {
                        kind: RELAY_KIND_STORE,
                        writer_actor: write.writer_actor,
                        reader_actor: read.reader_actor,
                        channel_id: write.store_id,
                        sub_id: write.field_id,
                    };
                    assert!(
                        relays.flow_graph_relays.contains(&expected),
                        "AI-06 store relay edge {expected:?} missing from flow_graph_relays"
                    );
                }
            }
            for inv in &relays.declared_invalidations {
                if !relays.approved_invalidations.contains(inv) {
                    continue;
                }
                let expected = RelayFlowEdge {
                    kind: RELAY_KIND_INVALIDATION,
                    writer_actor: inv.writer_actor,
                    reader_actor: inv.reader_actor,
                    channel_id: inv.op_id,
                    sub_id: inv.query_id,
                };
                assert!(
                    relays.flow_graph_relays.contains(&expected),
                    "AI-06 invalidation relay edge {expected:?} missing from flow_graph_relays"
                );
            }
        } else {
            assert!(bundle.manifest.runtime.actor_modules.is_none());
            assert!(bundle.manifest.relays.is_none());
        }
    }
}

#[test]
fn neutral_wasm_violated_flow_contract_direct_and_b06_relay_fail_closed() {
    let fixture = build_two_actor_neutral_fixture();
    let (contract, _) = forbid_secret_to_public_contract();

    for (label, source) in [
        ("direct_leak", DIRECT_LEAK_SOURCE),
        ("b06_store_relay_leak", B06_RELAY_LEAK_SOURCE),
    ] {
        let linked = link_single(source);
        for per_actor_isolation in [false, true] {
            let failure = compile_wasm_neutral_linked_with_contract(
                &linked,
                &fixture.policy,
                Profile::Legacy,
                &fixture.inputs,
                &fixture.approval,
                Some(ContractOptions::new(&contract)),
                &unminified_options(per_actor_isolation),
            )
            .err()
            .unwrap_or_else(|| {
                panic!(
                    "{label} (per_actor_isolation={per_actor_isolation}) MUST fail closed on flow contract violation"
                )
            });

            assert_eq!(
                failure.diagnostic.code, "FLOW_CONTRACT_VIOLATION",
                "{label} (per_actor_isolation={per_actor_isolation}) expected FLOW_CONTRACT_VIOLATION, got: {:?}",
                failure.diagnostic
            );
            let report = failure
                .report
                .as_ref()
                .expect("violated flow contract must attach report");
            assert_eq!(report.status, None);
            assert_eq!(report.rules.len(), 1);
            assert_eq!(report.rules[0].id, "no_secret_to_public");
            assert_eq!(report.rules[0].status, RuleStatus::Violated);
        }
    }

    // Budget exhaustion must fail closed as FLOW_CONTRACT_INCOMPLETE (zero bundle).
    let linked = link_single(PASSING_TWO_ACTOR_SOURCE);
    let tiny_limits = ContractOptions {
        contract: &contract,
        limits: FlowLimits {
            graph_edges: 1,
            solve_steps: 1,
        },
    };
    let incomplete = compile_wasm_neutral_linked_with_contract(
        &linked,
        &fixture.policy,
        Profile::Legacy,
        &fixture.inputs,
        &fixture.approval,
        Some(tiny_limits),
        &unminified_options(true),
    )
    .err()
    .expect("tiny flow graph budget must fail closed");
    assert_eq!(incomplete.diagnostic.code, "FLOW_CONTRACT_INCOMPLETE");
    assert!(incomplete.report.is_none());
}

#[test]
fn cli_target_wasm_providers_compile_enforces_flow_contract_and_rejects_non_wasm() {
    let wodget_bin = PathBuf::from(env!("CARGO_BIN_EXE_wodget"));
    let fixture = build_two_actor_neutral_fixture();
    let (contract, contract_json) = forbid_secret_to_public_contract();
    let expected_identity = contract.identity();

    let temp = unique_temp_dir("cli-pn-wasm-fc");
    let pass_src = temp.join("pass.wodget");
    let leak_src = temp.join("leak.wodget");
    let pol_path = temp.join("policy.json");
    let pkg_path = temp.join("package.json");
    let app_path = temp.join("approval.json");
    let fc_path = temp.join("flow.contract.json");
    let out_pass = temp.join("out-pass");
    let out_fail = temp.join("out-fail");
    let out_non_wasm = temp.join("out-non-wasm");

    fs::write(&pass_src, PASSING_TWO_ACTOR_SOURCE).unwrap();
    fs::write(&leak_src, B06_RELAY_LEAK_SOURCE).unwrap();
    fs::write(
        &pol_path,
        serde_json::to_string_pretty(&fixture.policy).unwrap(),
    )
    .unwrap();
    fs::write(&pkg_path, &fixture.package_json).unwrap();
    fs::write(
        &app_path,
        serde_json::to_string_pretty(&fixture.approval).unwrap(),
    )
    .unwrap();
    fs::write(&fc_path, &contract_json).unwrap();

    // 1. Passing flow contract succeeds on `--target=wasm providers-compile`.
    let pass_out = ProcessCommand::new(&wodget_bin)
        .arg("--target=wasm")
        .arg("--no-minify-js")
        .arg(format!("--flow-contract={}", fc_path.display()))
        .arg("providers-compile")
        .arg(&pass_src)
        .arg(&pol_path)
        .arg(&pkg_path)
        .arg(&app_path)
        .arg(&out_pass)
        .output()
        .expect("run wodget --target=wasm --flow-contract providers-compile (pass)");
    assert!(
        pass_out.status.success(),
        "expected passing --target=wasm providers-compile --flow-contract to succeed; stderr:\n{}",
        String::from_utf8_lossy(&pass_out.stderr)
    );
    let stdout = String::from_utf8_lossy(&pass_out.stdout);
    assert!(
        stdout.contains(&format!(
            "flow contract {expected_identity}: checked (1 rules)"
        )),
        "unexpected stdout summary: {stdout}"
    );
    let manifest: WasmManifest = serde_json::from_str(
        &fs::read_to_string(out_pass.join("manifest.json")).expect("read manifest.json"),
    )
    .expect("parse manifest.json");
    assert_eq!(manifest.flow_contract.status, "checked");
    assert_eq!(manifest.flow_contract.contract_identity, expected_identity);
    assert_eq!(manifest.flow_contract.rule_count, 1);
    assert!(manifest.dom_shell_features.has_per_actor_isolation);
    assert_eq!(
        manifest
            .runtime
            .actor_modules
            .as_ref()
            .expect("default --target=wasm providers-compile emits actor_modules")
            .len(),
        2
    );
    assert!(
        manifest.relays.is_some(),
        "default --target=wasm providers-compile emits relays"
    );
    assert!(out_pass.join("actor-0.wir").is_file());
    assert!(out_pass.join("actor-1.wir").is_file());
    assert!(!out_pass.join("app.js").exists());
    assert!(!out_pass.join("ses.js").exists());

    // 1b. `--no-per-actor-isolation` also applies to `--target=wasm providers-compile`.
    let out_pass_legacy = temp.join("out-pass-legacy");
    let pass_legacy_out = ProcessCommand::new(&wodget_bin)
        .arg("--target=wasm")
        .arg("--no-minify-js")
        .arg("--no-per-actor-isolation")
        .arg(format!("--flow-contract={}", fc_path.display()))
        .arg("providers-compile")
        .arg(&pass_src)
        .arg(&pol_path)
        .arg(&pkg_path)
        .arg(&app_path)
        .arg(&out_pass_legacy)
        .output()
        .expect("run wodget --target=wasm --no-per-actor-isolation providers-compile");
    assert!(
        pass_legacy_out.status.success(),
        "expected --no-per-actor-isolation --target=wasm providers-compile to succeed; stderr:\n{}",
        String::from_utf8_lossy(&pass_legacy_out.stderr)
    );
    let legacy_manifest: WasmManifest = serde_json::from_str(
        &fs::read_to_string(out_pass_legacy.join("manifest.json"))
            .expect("read legacy manifest.json"),
    )
    .expect("parse legacy manifest.json");
    assert!(!legacy_manifest.dom_shell_features.has_per_actor_isolation);
    assert_eq!(legacy_manifest.runtime.actor_modules, None);
    assert_eq!(legacy_manifest.relays, None);
    assert!(!out_pass_legacy.join("actor-0.wir").exists());

    // 2. Violated flow contract fails closed on `--target=wasm providers-compile` and emits zero bundle.
    let fail_out = ProcessCommand::new(&wodget_bin)
        .arg("--target=wasm")
        .arg("--no-minify-js")
        .arg(format!("--flow-contract={}", fc_path.display()))
        .arg("providers-compile")
        .arg(&leak_src)
        .arg(&pol_path)
        .arg(&pkg_path)
        .arg(&app_path)
        .arg(&out_fail)
        .output()
        .expect("run wodget --target=wasm --flow-contract providers-compile (violated)");
    assert!(
        !fail_out.status.success(),
        "violated --flow-contract must fail closed on --target=wasm providers-compile"
    );
    let fail_stderr = String::from_utf8_lossy(&fail_out.stderr);
    assert!(
        fail_stderr.contains("FLOW_CONTRACT_VIOLATION"),
        "expected FLOW_CONTRACT_VIOLATION in stderr, got:\n{fail_stderr}"
    );
    assert!(
        !out_fail.join("manifest.json").exists(),
        "failed flow contract must not emit manifest.json"
    );
    assert!(
        !out_fail.join("app.wir").exists(),
        "failed flow contract must not emit app.wir"
    );

    // 3. Non-WASM `providers-compile` MUST still reject `--flow-contract`.
    let exp_out = ProcessCommand::new(&wodget_bin)
        .arg(format!("--flow-contract={}", fc_path.display()))
        .arg("providers-compile")
        .arg("--experimental")
        .arg(&pass_src)
        .arg(&pol_path)
        .arg(&pkg_path)
        .arg(&app_path)
        .arg(&pol_path)
        .arg(&temp)
        .arg(&out_non_wasm)
        .output()
        .expect("run non-WASM providers-compile --experimental with --flow-contract");
    assert!(
        !exp_out.status.success(),
        "non-WASM providers-compile --experimental must reject --flow-contract"
    );
    let exp_stderr = String::from_utf8_lossy(&exp_out.stderr);
    assert!(
        exp_stderr.contains("--flow-contract"),
        "expected --flow-contract rejection for non-WASM providers-compile, got:\n{exp_stderr}"
    );
    assert!(!out_non_wasm.exists());

    let web_out = ProcessCommand::new(&wodget_bin)
        .arg("--target=web")
        .arg(format!("--flow-contract={}", fc_path.display()))
        .arg("providers-compile")
        .arg(&pass_src)
        .arg(&pol_path)
        .arg(&pkg_path)
        .arg(&app_path)
        .arg(&out_non_wasm)
        .output()
        .expect("run --target=web providers-compile with --flow-contract");
    assert!(
        !web_out.status.success(),
        "--target=web providers-compile must reject --flow-contract"
    );
    let web_stderr = String::from_utf8_lossy(&web_out.stderr);
    assert!(
        web_stderr.contains("--flow-contract"),
        "expected --flow-contract rejection for --target=web providers-compile, got:\n{web_stderr}"
    );

    let _ = fs::remove_dir_all(&temp);
}

#[test]
fn flow_lower_trusted_assumptions_codifies_premises_and_exclusions() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let path = repo_root.join("verification/flow-lower/trusted-assumptions.json");
    let doc: Value =
        serde_json::from_str(&fs::read_to_string(&path).expect("read trusted-assumptions.json"))
            .expect("trusted-assumptions.json must be valid JSON");

    for premise in ["L-A1", "L-A2", "L-A3"] {
        assert!(
            doc["premises"][premise].is_object(),
            "missing premise {premise}"
        );
    }
    assert_eq!(
        doc["related_assumption_sets"]["wasm_confinement"]["premises"],
        json!(["W-A1", "W-A2", "W-A3", "W-A4", "W-A5"])
    );
    assert_eq!(
        doc["related_assumption_sets"]["ses_fetch"]["premises"],
        json!(["F-A1", "F-A2", "F-A3", "F-A4", "F-A5", "F-A6"])
    );

    let exclusions = doc["flow_path_exclusions"]
        .as_object()
        .expect("flow_path_exclusions must be an object");
    for (key, expected_ids, expected_premise) in [
        ("css_availability", vec!["U13", "U14"], "W-A5"),
        ("pn_classic_embed_lazy_fonts", vec!["K09", "F15"], "W-A5"),
        ("ssr_host_config_inputs", vec!["S14"], "W-A4"),
        (
            "limit_25_runtime_throws",
            vec!["F01", "F02", "F05", "F16", "U16"],
            "W-A5",
        ),
    ] {
        let entry = exclusions
            .get(key)
            .unwrap_or_else(|| panic!("missing flow_path_exclusions.{key}"));
        let ids: Vec<&str> = entry["inventory_ids"]
            .as_array()
            .expect("inventory_ids array")
            .iter()
            .map(|v| v.as_str().expect("string id"))
            .collect();
        for id in expected_ids {
            assert!(
                ids.contains(&id),
                "exclusion {key} missing inventory id {id}"
            );
        }
        let premises: Vec<&str> = entry["premise_refs"]
            .as_array()
            .expect("premise_refs array")
            .iter()
            .map(|v| v.as_str().expect("string premise"))
            .collect();
        assert!(
            premises.contains(&expected_premise),
            "exclusion {key} missing premise {expected_premise}"
        );
    }
}
