//! The in-memory entry point compiles to the WASM target by default (and to
//! the legacy JS+SES `web` target when requested) and reports rejections as
//! structured diagnostics.

use serde_json::{Value, json};
use std::collections::BTreeMap;
use wodget::{
    check::Policy,
    modules,
    wasm::{self, WasmEmitOptions},
    web::profile::Profile,
};

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../");

fn read(path: &str) -> String {
    std::fs::read_to_string(format!("{ROOT}{path}"))
        .unwrap()
        .replace("\r\n", "\n")
}

fn run(request: Value) -> Value {
    let output = wodget_wasm::handle(request.to_string().as_bytes());
    serde_json::from_slice(&output).unwrap()
}

fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

fn decode_base64(input: &str) -> Vec<u8> {
    assert_eq!(input.len() % 4, 0, "base64 length must be a multiple of 4");
    let val = |b: u8| -> u8 {
        match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            other => panic!("unexpected base64 byte {other}"),
        }
    };
    let mut out = Vec::with_capacity(input.len() / 4 * 3);
    let (chunks, remainder) = input.as_bytes().as_chunks::<4>();
    assert!(
        remainder.is_empty(),
        "base64 length must be a multiple of 4"
    );
    for chunk in chunks {
        let a = val(chunk[0]);
        let b = val(chunk[1]);
        out.push((a << 2) | (b >> 4));
        if chunk[2] != b'=' {
            let c = val(chunk[2]);
            out.push((b << 4) | (c >> 2));
            if chunk[3] != b'=' {
                let d = val(chunk[3]);
                out.push((c << 6) | d);
            }
        }
    }
    out
}

fn assert_common_wasm_files(response: &Value) -> Value {
    assert_eq!(response["status"], "compiled", "{response}");
    assert_eq!(response["target"], "wasm", "{response}");
    let files = response["files"].as_object().unwrap();
    for name in [
        "index.html",
        "app.css",
        "dom-shell.mjs",
        "manifest.json",
        "flow-contract.evidence.json",
        "modules.json",
    ] {
        assert!(files.contains_key(name), "missing {name}");
    }
    assert!(
        !files.contains_key("app.js"),
        "WASM target must not emit app.js"
    );
    assert!(
        !files.contains_key("ses.js"),
        "WASM target must not emit ses.js"
    );

    let html = files["index.html"].as_str().unwrap();
    assert!(html.contains("Hello, Wodget"));
    assert!(
        html.contains("'wasm-unsafe-eval'"),
        "missing wasm-unsafe-eval CSP: {html}"
    );
    assert!(
        !html.contains("'unsafe-eval'"),
        "unexpected unsafe-eval CSP: {html}"
    );

    serde_json::from_str(files["manifest.json"].as_str().unwrap()).unwrap()
}

fn assert_hello_world_wasm_per_actor(response: &Value) {
    let manifest = assert_common_wasm_files(response);
    assert_eq!(manifest["host_abi_version"], 1);

    assert_eq!(manifest["actor_isolation"], "per_actor");
    assert_eq!(
        manifest["dom_shell_features"]["has_per_actor_isolation"],
        json!(true)
    );
    assert!(
        manifest["runtime"].get("wir").is_none(),
        "per_actor manifest must not reference app.wir: {}",
        manifest["runtime"]
    );
    assert!(
        manifest.get("relays").is_some(),
        "per_actor manifest must include relays"
    );

    let binary_files = response["binary_files"].as_array().unwrap();
    assert_eq!(binary_files, &[json!("actor-0.wir"), json!("actor-1.wir")]);
    let binary_contents = response["binary_contents"].as_object().unwrap();
    assert!(
        !binary_contents.contains_key("app.wir"),
        "per_actor mode must never emit app.wir"
    );
    assert!(
        manifest["artifacts"].get("app.wir").is_none(),
        "per_actor manifest must not record app.wir"
    );

    let actor_modules = manifest["runtime"]["actor_modules"].as_array().unwrap();
    assert_eq!(actor_modules.len(), 2);
    for (idx, module) in actor_modules.iter().enumerate() {
        assert_eq!(module["actor_idx"].as_u64(), Some(idx as u64));
        let wir_name = format!("actor-{idx}.wir");
        assert_eq!(module["wir"], format!("./{wir_name}"));
        let sha = module["sha256"].as_str().unwrap();
        assert!(
            is_sha256_hex(sha),
            "actor_modules[{idx}].sha256 must be a real 64-hex SHA-256 digest, got `{sha}`"
        );
        let wasm_fname = module["wasm"].as_str().unwrap().trim_start_matches("./");
        assert_eq!(
            manifest["artifacts"][wasm_fname]["sha256"].as_str(),
            Some(sha),
            "actor_modules[{idx}] digest must match manifest.artifacts[{wasm_fname}]"
        );

        let wir_b64 = binary_contents[&wir_name].as_str().unwrap();
        assert!(!wir_b64.is_empty());
        let wir = decode_base64(wir_b64);
        assert!(wir.starts_with(b"WIR1"), "{wir_name} missing WIR1 magic");
        assert_eq!(
            manifest["artifacts"][&wir_name]["bytes"].as_u64(),
            Some(wir.len() as u64)
        );
    }

    let broker_fname = manifest["runtime"]["broker_wasm"]
        .as_str()
        .unwrap()
        .trim_start_matches("./");
    let broker_sha = manifest["artifacts"][broker_fname]["sha256"]
        .as_str()
        .unwrap();
    assert!(
        is_sha256_hex(broker_sha),
        "broker runtime pin must be a real 64-hex SHA-256 digest"
    );

    let warnings = response["warnings"].as_array().unwrap();
    assert!(
        !warnings.iter().any(|w| w["code"] == "WASM_SHARED_ACTOR_VM"),
        "per_actor mode must not emit WASM_SHARED_ACTOR_VM warning: {warnings:?}"
    );
}

fn assert_hello_world_wasm_shared(response: &Value) {
    let manifest = assert_common_wasm_files(response);

    assert_eq!(manifest["actor_isolation"], "shared");
    assert_eq!(
        manifest["dom_shell_features"]["has_per_actor_isolation"],
        json!(false)
    );
    assert_eq!(manifest["runtime"]["wir"], "./app.wir");
    assert!(manifest["runtime"].get("actor_modules").is_none());
    assert!(manifest.get("relays").is_none());

    let binary_files = response["binary_files"].as_array().unwrap();
    assert_eq!(binary_files, &[json!("app.wir")]);
    let binary_contents = response["binary_contents"].as_object().unwrap();
    assert!(
        !binary_contents
            .keys()
            .any(|k| k.starts_with("actor-") && k.ends_with(".wir")),
        "shared mode must not emit actor-*.wir slices: {binary_contents:?}"
    );
    let wir_b64 = binary_contents["app.wir"].as_str().unwrap();
    assert!(!wir_b64.is_empty());
    let wir = decode_base64(wir_b64);
    assert!(wir.starts_with(b"WIR1"), "app.wir missing WIR1 magic");
    assert_eq!(
        manifest["artifacts"]["app.wir"]["bytes"].as_u64(),
        Some(wir.len() as u64)
    );

    let warnings = response["warnings"].as_array().unwrap();
    assert!(
        warnings.iter().any(|w| w["code"] == "WASM_SHARED_ACTOR_VM"),
        "shared mode must surface WASM_SHARED_ACTOR_VM warning: {warnings:?}"
    );
}

fn assert_matches_cli_bundle(
    response: &Value,
    entry: &str,
    sources: BTreeMap<String, String>,
    policy_json: &str,
    per_actor_isolation: bool,
) {
    let mut resolved = BTreeMap::new();
    for (path, text) in sources {
        resolved.insert(
            modules::resolve_path("", &format!("./{path}")).unwrap(),
            text,
        );
    }
    let entry_path = modules::resolve_path("", &format!("./{entry}")).unwrap();
    let linked = modules::link(&entry_path, &resolved)
        .unwrap()
        .with_asset_snapshots(&BTreeMap::new())
        .unwrap();
    let policy = Policy::from_json(policy_json).unwrap();
    let options = WasmEmitOptions {
        per_actor_isolation,
        staged_isolation: true,
        ..WasmEmitOptions::default()
    };
    let cli_bundle =
        wasm::compile_wasm_linked(&linked, &policy, Profile::default(), None, &options).unwrap();

    let mut expected_files = cli_bundle.extra_text_files;
    expected_files.insert("app.css".to_owned(), cli_bundle.app_css);
    expected_files.insert("dom-shell.mjs".to_owned(), cli_bundle.dom_shell_mjs);
    expected_files.insert("manifest.json".to_owned(), cli_bundle.manifest_json);
    if let Some(index_html) = cli_bundle.index_html {
        expected_files.insert("index.html".to_owned(), index_html);
    }

    let actual_files = response["files"].as_object().unwrap();
    assert_eq!(actual_files.len(), expected_files.len());
    for (name, expected_text) in &expected_files {
        assert_eq!(
            actual_files[name].as_str(),
            Some(expected_text.as_str()),
            "text artifact `{name}` diverged from CLI output"
        );
    }

    let mut expected_binaries = cli_bundle.binary_files;
    if let Some(app_wir) = cli_bundle.app_wir {
        expected_binaries.insert("app.wir".to_owned(), app_wir);
    }
    let expected_binary_names: Vec<Value> = expected_binaries.keys().map(|k| json!(k)).collect();
    assert_eq!(
        response["binary_files"].as_array().unwrap(),
        &expected_binary_names
    );
    let actual_binaries = response["binary_contents"].as_object().unwrap();
    assert_eq!(actual_binaries.len(), expected_binaries.len());
    for (name, expected_bytes) in &expected_binaries {
        let actual_bytes = decode_base64(actual_binaries[name].as_str().unwrap());
        assert_eq!(
            &actual_bytes, expected_bytes,
            "binary artifact `{name}` diverged from CLI output"
        );
    }

    let expected_warnings = serde_json::to_value(&cli_bundle.warnings).unwrap();
    assert_eq!(response["warnings"], expected_warnings);
}

#[test]
fn hello_world_compiles_to_per_actor_wasm_by_default_and_matches_explicit_true_and_cli() {
    let source = read("examples/hello-world/app.wodget");
    let policy = read("examples/hello-world/policy.json");

    let omitted = run(json!({
        "entry": "app.wodget",
        "sources": {"app.wodget": source},
        "policy": policy,
    }));
    let explicit_true = run(json!({
        "per_actor_isolation": true,
        "entry": "app.wodget",
        "sources": {"app.wodget": source},
        "policy": policy,
    }));

    assert_hello_world_wasm_per_actor(&omitted);
    assert_eq!(
        omitted, explicit_true,
        "omitted per_actor_isolation must produce identical output to per_actor_isolation: true"
    );

    let mut sources = BTreeMap::new();
    sources.insert("app.wodget".to_owned(), source);
    assert_matches_cli_bundle(&omitted, "app.wodget", sources, &policy, true);
}

#[test]
fn hello_world_compiles_with_explicit_wasm_target() {
    let response = run(json!({
        "target": "wasm",
        "entry": "app.wodget",
        "sources": {"app.wodget": read("examples/hello-world/app.wodget")},
        "policy": read("examples/hello-world/policy.json"),
    }));
    assert_hello_world_wasm_per_actor(&response);
}

#[test]
fn hello_world_compiles_to_shared_wasm_when_per_actor_isolation_is_false() {
    let source = read("examples/hello-world/app.wodget");
    let policy = read("examples/hello-world/policy.json");

    let shared = run(json!({
        "target": "wasm",
        "per_actor_isolation": false,
        "entry": "app.wodget",
        "sources": {"app.wodget": source},
        "policy": policy,
    }));

    assert_hello_world_wasm_shared(&shared);

    let mut sources = BTreeMap::new();
    sources.insert("app.wodget".to_owned(), source);
    assert_matches_cli_bundle(&shared, "app.wodget", sources, &policy, false);
}

#[test]
fn hello_world_compiles_to_legacy_web_files_when_requested() {
    let response = run(json!({
        "target": "web",
        "entry": "app.wodget",
        "sources": {"app.wodget": read("examples/hello-world/app.wodget")},
        "policy": read("examples/hello-world/policy.json"),
    }));
    assert_eq!(response["status"], "compiled", "{response}");
    assert_eq!(response["target"], "web", "{response}");
    let files = response["files"].as_object().unwrap();
    for name in ["index.html", "app.css", "app.js", "ses.js", "ir.json"] {
        assert!(files.contains_key(name), "missing {name}");
    }
    assert!(
        files["index.html"]
            .as_str()
            .unwrap()
            .contains("Hello, Wodget")
    );
    assert_eq!(response["binary_files"], json!([]));
    assert!(response.get("binary_contents").is_none());
}

#[test]
fn unknown_target_is_rejected_as_request_format() {
    let response = run(json!({
        "target": "native",
        "entry": "app.wodget",
        "sources": {"app.wodget": read("examples/hello-world/app.wodget")},
        "policy": read("examples/hello-world/policy.json"),
    }));
    assert_eq!(response["status"], "rejected", "{response}");
    assert_eq!(response["diagnostics"][0]["code"], "REQUEST_FORMAT");
}

#[test]
fn invalid_non_boolean_per_actor_isolation_is_rejected() {
    let source = read("examples/hello-world/app.wodget");
    let policy = read("examples/hello-world/policy.json");
    for invalid in [
        json!("true"),
        json!("false"),
        json!(1),
        json!(0),
        json!(null),
        json!([]),
        json!({}),
    ] {
        let response = run(json!({
            "per_actor_isolation": invalid,
            "entry": "app.wodget",
            "sources": {"app.wodget": source},
            "policy": policy,
        }));
        assert_eq!(
            response["status"], "rejected",
            "invalid={invalid}: {response}"
        );
        assert_eq!(
            response["diagnostics"][0]["code"], "REQUEST_FORMAT",
            "invalid={invalid}: {response}"
        );
    }
}

#[test]
fn per_actor_isolation_is_rejected_on_discover_and_web() {
    let source = read("examples/hello-world/app.wodget");
    let policy = read("examples/hello-world/policy.json");

    for flag in [json!(true), json!(false), json!("yes"), json!(null)] {
        let on_web = run(json!({
            "target": "web",
            "per_actor_isolation": flag,
            "entry": "app.wodget",
            "sources": {"app.wodget": source},
            "policy": policy,
        }));
        assert_eq!(on_web["status"], "rejected", "web flag={flag}: {on_web}");
        assert_eq!(
            on_web["diagnostics"][0]["code"], "REQUEST_FORMAT",
            "web flag={flag}: {on_web}"
        );

        let on_discover = run(json!({
            "operation": "discover",
            "per_actor_isolation": flag,
            "entry": "app.wodget",
            "sources": {"app.wodget": source},
        }));
        assert_eq!(
            on_discover["status"], "rejected",
            "discover flag={flag}: {on_discover}"
        );
        assert_eq!(
            on_discover["diagnostics"][0]["code"], "REQUEST_FORMAT",
            "discover flag={flag}: {on_discover}"
        );
    }
}

#[test]
fn imports_resolve_within_the_supplied_sources() {
    let response = run(json!({
        "entry": "app.wodget",
        "sources": {
            "app.wodget": read("examples/developer-guide/app.wodget"),
            "ui/panel.wodget": read("examples/developer-guide/ui/panel.wodget"),
        },
        "policy": read("examples/developer-guide/policy.json"),
    }));
    assert_eq!(response["status"], "compiled", "{response}");
    assert_eq!(response["target"], "wasm", "{response}");
    assert_eq!(
        response["binary_files"],
        json!(["actor-0.wir", "actor-1.wir"])
    );
    assert!(response["binary_contents"].get("app.wir").is_none());
    assert!(
        response["binary_contents"]["actor-0.wir"]
            .as_str()
            .is_some()
    );
    assert!(
        response["binary_contents"]["actor-1.wir"]
            .as_str()
            .is_some()
    );
}

#[test]
fn type_errors_are_located_diagnostics() {
    let source = read("examples/hello-world/app.wodget").replace("count + 1", "\"two\"");
    let response = run(json!({
        "entry": "app.wodget",
        "sources": {"app.wodget": source},
        "policy": read("examples/hello-world/policy.json"),
    }));
    assert_eq!(response["status"], "rejected", "{response}");
    let diagnostic = &response["diagnostics"][0];
    assert!(diagnostic["code"].as_str().is_some_and(|c| !c.is_empty()));
    assert!(diagnostic["line"].as_u64().unwrap() > 1, "{diagnostic}");
}

#[test]
fn malformed_requests_and_missing_entries_are_rejected() {
    let bad = wodget_wasm::handle(b"{\"entry\": 1}");
    let bad: Value = serde_json::from_slice(&bad).unwrap();
    assert_eq!(bad["diagnostics"][0]["code"], "REQUEST_FORMAT");
    let missing = run(json!({"entry": "app.wodget", "sources": {}, "policy": "{}"}));
    assert_eq!(missing["status"], "rejected");
}

fn pii(source: &str, contract: Option<&str>, per_actor_isolation: Option<bool>) -> Value {
    let mut request = json!({
        "entry": "app.wodget",
        "sources": {"app.wodget": source},
        "policy": read("examples/pii-flow/policy.json"),
    });
    if let Some(contract) = contract {
        request["flow_contract"] = json!(contract);
    }
    if let Some(enabled) = per_actor_isolation {
        request["per_actor_isolation"] = json!(enabled);
    }
    run(request)
}

#[test]
fn a_flow_contract_is_checked_before_compiling_in_both_isolation_modes() {
    let source = read("examples/pii-flow/app.wodget");
    let contract = read("examples/pii-flow/flow.contract.json");

    let unchecked = pii(&source, None, None);
    assert_eq!(unchecked["status"], "compiled", "{unchecked}");
    assert_eq!(unchecked["target"], "wasm");
    assert_eq!(unchecked["flow"]["status"], "not_requested");
    assert_eq!(unchecked["flow"]["rules"], json!([]));

    let checked_per_actor = pii(&source, Some(&contract), None);
    assert_eq!(
        checked_per_actor["status"], "compiled",
        "{checked_per_actor}"
    );
    assert_eq!(checked_per_actor["target"], "wasm");
    assert_eq!(checked_per_actor["flow"]["status"], "checked");
    assert_eq!(
        checked_per_actor["flow"]["rules"],
        json!([{"id": "ssn_stays_off_the_lobby_screen", "status": "passed"}])
    );
    let evidence: Value = serde_json::from_str(
        checked_per_actor["files"]["flow-contract.evidence.json"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(evidence["status"], "checked");
    assert_eq!(
        evidence["contract_identity"],
        checked_per_actor["flow"]["identity"]
    );
    assert_eq!(
        checked_per_actor["binary_files"],
        json!(["actor-0.wir", "actor-1.wir"])
    );
    assert!(
        checked_per_actor["binary_contents"]
            .get("app.wir")
            .is_none()
    );
    for slice in ["actor-0.wir", "actor-1.wir"] {
        let wir = decode_base64(
            checked_per_actor["binary_contents"][slice]
                .as_str()
                .unwrap(),
        );
        assert!(wir.starts_with(b"WIR1"), "{slice} missing WIR1 magic");
    }

    let checked_shared = pii(&source, Some(&contract), Some(false));
    assert_eq!(checked_shared["status"], "compiled", "{checked_shared}");
    assert_eq!(checked_shared["flow"]["status"], "checked");
    assert_eq!(checked_shared["binary_files"], json!(["app.wir"]));
    assert!(
        checked_shared["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["code"] == "WASM_SHARED_ACTOR_VM")
    );

    let leak = source.replace(
        "invoke post_status(status);",
        "invoke post_status(\"Case received for \" + ssn);",
    );
    assert_ne!(leak, source);
    assert_eq!(pii(&leak, None, None)["status"], "compiled");
    assert_eq!(pii(&leak, None, Some(false))["status"], "compiled");

    let rejected_default = pii(&leak, Some(&contract), None);
    let rejected_per_actor = pii(&leak, Some(&contract), Some(true));
    let rejected_shared = pii(&leak, Some(&contract), Some(false));
    assert_eq!(rejected_default, rejected_per_actor);
    assert_eq!(
        rejected_default, rejected_shared,
        "flow contract violation must be rejected identically in per_actor and shared modes"
    );

    assert_eq!(rejected_default["status"], "rejected", "{rejected_default}");
    assert_eq!(rejected_default["flow"]["status"], "failed");
    assert_eq!(rejected_default["flow"]["rules"][0]["status"], "violated");
    let codes: Vec<&str> = rejected_default["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["code"].as_str())
        .collect();
    assert!(
        codes.contains(&"FLOW_CONTRACT_VIOLATION"),
        "{rejected_default}"
    );
}

#[test]
fn a_malformed_contract_is_reported_against_the_contract_file() {
    let response = pii(
        &read("examples/pii-flow/app.wodget"),
        Some("{\"schema_version\": 1}"),
        None,
    );
    assert_eq!(response["status"], "rejected", "{response}");
    let diagnostic = &response["diagnostics"][0];
    assert_eq!(diagnostic["code"], "FLOW_CONTRACT_INVALID");
    assert_eq!(diagnostic["source"], wodget_wasm::CONTRACT_FILE);
}

#[test]
fn discovery_lists_input_sites_and_capabilities_without_a_policy() {
    let response = run(json!({
        "operation": "discover",
        "entry": "app.wodget",
        "sources": {"app.wodget": read("examples/pii-flow/app.wodget")},
    }));
    assert_eq!(response["status"], "discovered", "{response}");
    assert_eq!(response["input_sites"], json!(["actor:intake/ssn"]));
    assert_eq!(
        response["capabilities"],
        json!([
            {"name": "post_status", "kind": "write"},
            {"name": "store_ssn", "kind": "write"}
        ])
    );
    let unknown = run(json!({"operation": "erase", "entry": "app.wodget", "sources": {}}));
    assert_eq!(unknown["diagnostics"][0]["code"], "REQUEST_FORMAT");
}

#[test]
fn schema_version_2_allow_only_and_require_flow_contract_work_in_browser_compiler() {
    let source = read("examples/pii-flow/app.wodget");
    let policy = read("examples/pii-flow/policy.json");
    let v2_contract = json!({
        "schema_version": 2,
        "nodes": [
            {"id": "ssn", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:intake/ssn", "field_path": []}},
            {"id": "store", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "store_ssn", "field_path": []}}
        ],
        "edges": [],
        "restrictions": [
            {"id": "ssn_only_store", "from": "ssn", "allow": ["store"], "label": "allow_only"}
        ]
    })
    .to_string();

    // require_flow_contract rejects missing contract with FLOW_CONTRACT_REQUIRED.
    let missing = run(json!({
        "entry": "app.wodget",
        "sources": {"app.wodget": source},
        "policy": policy,
        "require_flow_contract": true,
    }));
    assert_eq!(missing["status"], "rejected", "{missing}");
    assert_eq!(missing["diagnostics"][0]["code"], "FLOW_CONTRACT_REQUIRED");

    // require_flow_contract rejects empty 0-rule contract with FLOW_CONTRACT_REQUIRED.
    let empty = run(json!({
        "entry": "app.wodget",
        "sources": {"app.wodget": source},
        "policy": policy,
        "flow_contract": r#"{"schema_version":2,"nodes":[],"edges":[],"restrictions":[]}"#,
        "require_flow_contract": true,
    }));
    assert_eq!(empty["status"], "rejected", "{empty}");
    assert_eq!(empty["diagnostics"][0]["code"], "FLOW_CONTRACT_REQUIRED");

    // Valid v2 allow_only contract passes with require_flow_contract: true.
    let ok = run(json!({
        "entry": "app.wodget",
        "sources": {"app.wodget": source},
        "policy": policy,
        "flow_contract": v2_contract,
        "require_flow_contract": true,
    }));
    assert_eq!(ok["status"], "compiled", "{ok}");
    assert_eq!(ok["flow"]["status"], "checked");
    assert_eq!(
        ok["flow"]["rules"],
        json!([{"id": "ssn_only_store", "status": "passed"}])
    );

    // Violating program fails closed under v2 allow_only.
    let leak = source.replace(
        "invoke post_status(status);",
        "invoke post_status(\"Case received for \" + ssn);",
    );
    let bad = run(json!({
        "entry": "app.wodget",
        "sources": {"app.wodget": leak},
        "policy": policy,
        "flow_contract": v2_contract,
        "require_flow_contract": true,
    }));
    assert_eq!(bad["status"], "rejected", "{bad}");
    assert_eq!(bad["flow"]["status"], "failed");
    assert_eq!(
        bad["flow"]["rules"],
        json!([{"id": "ssn_only_store", "status": "violated"}])
    );
    assert_eq!(bad["diagnostics"][0]["code"], "FLOW_CONTRACT_VIOLATION");
}

#[test]
fn default_profile_is_web_uix_1_and_web_legacy_opt_out_stays_supported() {
    assert_eq!(Profile::default(), Profile::Uix1);

    // UIX-1 source (scoped slots) compiles with `profile` omitted, and is
    // rejected when explicitly opting into `web-legacy`.
    let uix_source = read("examples/uix-slots.wodget");
    let uix_policy = read("examples/uix-native-policy.json");

    let default_ok = run(json!({
        "entry": "app.wodget",
        "sources": {"app.wodget": uix_source},
        "policy": uix_policy,
    }));
    assert_eq!(default_ok["status"], "compiled", "{default_ok}");

    let legacy_rejects_uix = run(json!({
        "entry": "app.wodget",
        "sources": {"app.wodget": uix_source},
        "policy": uix_policy,
        "profile": "web-legacy",
    }));
    assert_eq!(
        legacy_rejects_uix["status"], "rejected",
        "{legacy_rejects_uix}"
    );
    assert_eq!(legacy_rejects_uix["diagnostics"][0]["code"], "UIX_PROFILE");

    // Legacy source with an unscoped pseudo-class selector is rejected under
    // the web-uix-1 default and admitted with explicit `"profile": "web-legacy"`.
    let legacy_source = r#"app "Legacy CSS" {
        layout workspace;
        style { button:hover { color: #000; } }
        actor main { view { <button>Hi</button> } }
    }"#;
    let minimal_policy = r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#;

    let default_rejects_legacy = run(json!({
        "entry": "app.wodget",
        "sources": {"app.wodget": legacy_source},
        "policy": minimal_policy,
    }));
    assert_eq!(
        default_rejects_legacy["status"], "rejected",
        "{default_rejects_legacy}"
    );
    assert_eq!(
        default_rejects_legacy["diagnostics"][0]["code"],
        "UIX_STYLE_HOST_SELECTOR"
    );

    let legacy_admits = run(json!({
        "entry": "app.wodget",
        "sources": {"app.wodget": legacy_source},
        "policy": minimal_policy,
        "profile": "web-legacy",
    }));
    assert_eq!(legacy_admits["status"], "compiled", "{legacy_admits}");
}

#[test]
fn web_and_wasm_targets_propagate_flow_contracts_consistently_across_all_modes() {
    use wodget::{check::ContractOptions, flow_contract::Contract, web::ApplicationBase};

    let source = read("examples/pii-flow/app.wodget");
    let leak = source.replace(
        "invoke post_status(status);",
        "invoke post_status(\"Case received for \" + ssn);",
    );
    assert_ne!(leak, source);
    let policy = read("examples/pii-flow/policy.json");

    let empty_v1 = r#"{"schema_version":1,"nodes":[],"edges":[]}"#;
    let empty_v2 = r#"{"schema_version":2,"nodes":[],"edges":[],"restrictions":[]}"#;
    let v1_forbid = read("examples/pii-flow/flow.contract.json");
    let v2_allow_only = json!({
        "schema_version": 2,
        "nodes": [
            {"id": "ssn", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:intake/ssn", "field_path": []}},
            {"id": "store", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "store_ssn", "field_path": []}}
        ],
        "edges": [],
        "restrictions": [
            {"id": "ssn_only_store", "from": "ssn", "allow": ["store"], "label": "allow_only"}
        ]
    })
    .to_string();
    let v2_mixed = json!({
        "schema_version": 2,
        "nodes": [
            {"id": "ssn", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:intake/ssn", "field_path": []}},
            {"id": "lobby", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "post_status", "field_path": []}},
            {"id": "store", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "store_ssn", "field_path": []}}
        ],
        "edges": [
            {"id": "forbid_lobby", "from": "ssn", "to": "lobby", "label": "forbid"}
        ],
        "restrictions": [
            {"id": "allow_store", "from": "ssn", "allow": ["store"], "label": "allow_only"}
        ]
    })
    .to_string();
    let v2_unresolved = json!({
        "schema_version": 2,
        "nodes": [
            {"id": "ssn", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:intake/ssn", "field_path": []}},
            {"id": "missing", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "does_not_exist", "field_path": []}}
        ],
        "edges": [],
        "restrictions": [
            {"id": "allow_missing", "from": "ssn", "allow": ["missing"], "label": "allow_only"}
        ]
    })
    .to_string();

    let assert_compiled_agreement = |target: &str,
                                     response: &Value,
                                     expected_identity: &str,
                                     expected_status: &str,
                                     expected_rules: Value| {
        assert_eq!(
            response["status"], "compiled",
            "target={target}: {response}"
        );
        assert_eq!(response["target"], target, "{response}");
        assert_eq!(
            response["flow"]["identity"], expected_identity,
            "target={target}: {response}"
        );
        assert_eq!(
            response["flow"]["status"], expected_status,
            "target={target}: {response}"
        );
        assert_eq!(
            response["flow"]["rules"], expected_rules,
            "target={target}: {response}"
        );

        let evidence: Value = serde_json::from_str(
            response["files"]["flow-contract.evidence.json"]
                .as_str()
                .expect("flow-contract.evidence.json present"),
        )
        .expect("parse flow-contract.evidence.json");
        assert_eq!(evidence["schema_version"], 2, "target={target}: {evidence}");
        assert_eq!(
            evidence["contract_identity"], response["flow"]["identity"],
            "target={target}: evidence identity must match response flow.identity"
        );
        assert_eq!(
            evidence["status"], response["flow"]["status"],
            "target={target}: evidence status must match response flow.status"
        );

        if target == "wasm" {
            let manifest: Value = serde_json::from_str(
                response["files"]["manifest.json"]
                    .as_str()
                    .expect("manifest.json present"),
            )
            .expect("parse manifest.json");
            let fc = &manifest["flow_contract"];
            assert_eq!(fc["schema_version"], 2, "{manifest}");
            assert_eq!(fc["contract_identity"], response["flow"]["identity"]);
            assert_eq!(fc["status"], response["flow"]["status"]);
            assert_eq!(
                fc["rule_count"].as_u64(),
                Some(expected_rules.as_array().unwrap().len() as u64)
            );
        }
    };

    for target in ["web", "wasm"] {
        // 1. Absent optional contract
        let absent = run(json!({
            "target": target,
            "entry": "app.wodget",
            "sources": {"app.wodget": source},
            "policy": policy,
        }));
        assert_compiled_agreement(
            target,
            &absent,
            &Contract::empty().identity(),
            "not_requested",
            json!([]),
        );

        // 2. Empty optional contracts (v1 and v2)
        for empty_raw in [empty_v1, empty_v2] {
            let parsed = Contract::from_boundary(Some(empty_raw)).unwrap();
            let resp = run(json!({
                "target": target,
                "entry": "app.wodget",
                "sources": {"app.wodget": source},
                "policy": policy,
                "flow_contract": empty_raw,
            }));
            assert_compiled_agreement(
                target,
                &resp,
                &parsed.identity(),
                "not_requested",
                json!([]),
            );
        }

        // 3. Required missing -> FLOW_CONTRACT_REQUIRED, no artifacts emitted
        let req_missing = run(json!({
            "target": target,
            "entry": "app.wodget",
            "sources": {"app.wodget": source},
            "policy": policy,
            "require_flow_contract": true,
        }));
        assert_eq!(
            req_missing["status"], "rejected",
            "target={target}: {req_missing}"
        );
        assert_eq!(
            req_missing["diagnostics"][0]["code"],
            "FLOW_CONTRACT_REQUIRED"
        );
        assert!(req_missing.get("files").is_none());

        // 4. Required empty (v1 and v2) -> FLOW_CONTRACT_REQUIRED, no artifacts emitted
        for empty_raw in [empty_v1, empty_v2] {
            let req_empty = run(json!({
                "target": target,
                "entry": "app.wodget",
                "sources": {"app.wodget": source},
                "policy": policy,
                "flow_contract": empty_raw,
                "require_flow_contract": true,
            }));
            assert_eq!(
                req_empty["status"], "rejected",
                "target={target}: {req_empty}"
            );
            assert_eq!(
                req_empty["diagnostics"][0]["code"],
                "FLOW_CONTRACT_REQUIRED"
            );
            assert!(req_empty.get("files").is_none());
        }

        // 5. Passing v1 forbid, v2 restriction-only, and v2 mixed forbid+allow_only
        for (raw, expected_rules) in [
            (
                v1_forbid.as_str(),
                json!([{"id": "ssn_stays_off_the_lobby_screen", "status": "passed"}]),
            ),
            (
                v2_allow_only.as_str(),
                json!([{"id": "ssn_only_store", "status": "passed"}]),
            ),
            (
                v2_mixed.as_str(),
                json!([
                    {"id": "allow_store", "status": "passed"},
                    {"id": "forbid_lobby", "status": "passed"}
                ]),
            ),
        ] {
            let parsed = Contract::from_boundary(Some(raw)).unwrap();
            let resp = run(json!({
                "target": target,
                "entry": "app.wodget",
                "sources": {"app.wodget": source},
                "policy": policy,
                "flow_contract": raw,
                "require_flow_contract": true,
            }));
            assert_compiled_agreement(target, &resp, &parsed.identity(), "checked", expected_rules);

            // Exact artifact parity with CLI/library compilation for Target::Web
            if target == "web" {
                let mut src_map = BTreeMap::new();
                src_map.insert("app.wodget".to_owned(), source.clone());
                let linked = modules::link("app.wodget", &src_map)
                    .unwrap()
                    .with_asset_snapshots(&BTreeMap::new())
                    .unwrap();
                let pol = Policy::from_json(&policy).unwrap();
                let cli_artifacts = linked
                    .compile_profile_at_with_contract(
                        &pol,
                        false,
                        Profile::default(),
                        &ApplicationBase::default(),
                        ContractOptions::new(&parsed),
                    )
                    .unwrap();
                let actual_files = resp["files"].as_object().unwrap();
                assert_eq!(actual_files.len(), cli_artifacts.files.len());
                for (name, expected_text) in &cli_artifacts.files {
                    assert_eq!(
                        actual_files[name].as_str(),
                        Some(expected_text.as_str()),
                        "web artifact `{name}` diverged from compile_profile_at_with_contract"
                    );
                }
            }
        }

        // 6. Failed contracts (violated v1, violated v2 allow_only, violated mixed, unresolved)
        for (src, raw, expected_code, expected_rules) in [
            (
                &leak,
                v1_forbid.as_str(),
                "FLOW_CONTRACT_VIOLATION",
                json!([{"id": "ssn_stays_off_the_lobby_screen", "status": "violated"}]),
            ),
            (
                &leak,
                v2_allow_only.as_str(),
                "FLOW_CONTRACT_VIOLATION",
                json!([{"id": "ssn_only_store", "status": "violated"}]),
            ),
            (
                &leak,
                v2_mixed.as_str(),
                "FLOW_CONTRACT_VIOLATION",
                json!([
                    {"id": "allow_store", "status": "violated"},
                    {"id": "forbid_lobby", "status": "violated"}
                ]),
            ),
            (
                &source,
                v2_unresolved.as_str(),
                "FLOW_CONTRACT_UNRESOLVED",
                json!([{"id": "allow_missing", "status": "unresolved"}]),
            ),
        ] {
            let parsed = Contract::from_boundary(Some(raw)).unwrap();
            let resp = run(json!({
                "target": target,
                "entry": "app.wodget",
                "sources": {"app.wodget": src},
                "policy": policy,
                "flow_contract": raw,
                "require_flow_contract": true,
            }));
            assert_eq!(resp["status"], "rejected", "target={target}: {resp}");
            assert!(
                resp.get("files").is_none(),
                "failed contract must not publish files"
            );
            assert_eq!(resp["flow"]["identity"], parsed.identity());
            assert_eq!(resp["flow"]["status"], "failed");
            assert_eq!(resp["flow"]["rules"], expected_rules);
            assert!(
                resp["diagnostics"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|d| d["code"] == expected_code),
                "target={target}: expected {expected_code}, got {resp}"
            );
        }
    }
}

#[test]
fn grouped_restriction_reports_from_and_preserves_single_rule_compatibility() {
    let policy = json!({
        "schema_version": 3,
        "data": {
            "vault": {"fields": {"v": "text"}},
            "lobby": {"fields": {"msg": "text"}}
        },
        "capabilities": {
            "save_vault": {"store": "vault", "field": "v"},
            "post_lobby": {"store": "lobby", "field": "msg"}
        },
        "actors": {
            "intake": {"reads": [], "uses": ["save_vault", "post_lobby"]}
        }
    })
    .to_string();
    let pass_src = r#"app "WasmGrouped" {
        layout workspace;
        data vault { v: text = ""; }
        data lobby { msg: text = ""; }
        capability save_vault writes vault.v;
        capability post_lobby writes lobby.msg;
        actor intake {
            uses save_vault, post_lobby;
            state first_name: text = "";
            state ssn: text = "";
            action save() { invoke save_vault(first_name); invoke save_vault(ssn); }
            action announce() { invoke post_lobby("ok"); }
            view {
                <input type="text" input="first_name" bind:value={first_name}>
                <input type="text" input="ssn" bind:value={ssn}>
                <button on:click={save()}>Save</button>
                <button on:click={announce()}>Announce</button>
            }
        }
    }"#;
    let mixed_src = pass_src.replace(r#"invoke post_lobby("ok");"#, "invoke post_lobby(ssn);");
    let contract = json!({
        "schema_version": 2,
        "nodes": [
            {"id": "first_name", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:intake/first_name", "field_path": []}},
            {"id": "ssn", "kind": "source", "endpoint": {"kind": "user_input", "input": "actor:intake/ssn", "field_path": []}},
            {"id": "vault", "kind": "sink", "endpoint": {"kind": "capability_argument", "capability": "save_vault", "field_path": []}}
        ],
        "allow_lists": [
            {"id": "vault_only", "allow": ["vault"]}
        ],
        "edges": [],
        "restrictions": [
            {"id": "pii_group", "from": ["first_name", "ssn"], "allow_ref": "vault_only", "label": "allow_only"},
            {"id": "single_rule", "from": "first_name", "allow_ref": "vault_only", "label": "allow_only"}
        ]
    })
    .to_string();

    for target in ["wasm", "web"] {
        // Mixed pass/violate in grouped restriction + single-source passing rule.
        let mixed = run(json!({
            "target": target,
            "entry": "app.wodget",
            "sources": {"app.wodget": mixed_src},
            "policy": policy,
            "flow_contract": contract,
            "require_flow_contract": true,
        }));
        assert_eq!(mixed["status"], "rejected", "target={target}: {mixed}");
        assert_eq!(mixed["flow"]["status"], "failed");
        assert_eq!(
            mixed["flow"]["rules"],
            json!([
                {"id": "pii_group", "from": "first_name", "status": "passed"},
                {"id": "pii_group", "from": "ssn", "status": "violated"},
                {"id": "single_rule", "status": "passed"}
            ]),
            "target={target}: grouped rules must carry `from` while single-source rules omit it"
        );

        // All passing grouped restriction + single-source rule.
        let passed = run(json!({
            "target": target,
            "entry": "app.wodget",
            "sources": {"app.wodget": pass_src},
            "policy": policy,
            "flow_contract": contract,
            "require_flow_contract": true,
        }));
        assert_eq!(passed["status"], "compiled", "target={target}: {passed}");
        assert_eq!(passed["flow"]["status"], "checked");
        assert_eq!(
            passed["flow"]["rules"],
            json!([
                {"id": "pii_group", "from": "first_name", "status": "passed"},
                {"id": "pii_group", "from": "ssn", "status": "passed"},
                {"id": "single_rule", "status": "passed"}
            ])
        );
    }
}

#[test]
fn wasm_target_emits_lazy_adapters_separately_and_loads_them_only_when_used() {
    let minimal_policy = json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "actors": {
            "main": {"reads": [], "uses": []}
        }
    })
    .to_string();
    let minimal_src = r#"app "Minimal" {
        layout workspace;
        actor main {
            state label: text = "ok";
            view { <p>{label}</p> }
        }
    }"#;
    let min_res = run(json!({
        "target": "wasm",
        "entry": "app.wodget",
        "sources": {"app.wodget": minimal_src},
        "policy": minimal_policy,
    }));
    assert_eq!(min_res["status"], "compiled", "{min_res}");
    let min_files = min_res["files"].as_object().unwrap();
    let min_manifest: Value =
        serde_json::from_str(min_files["manifest.json"].as_str().unwrap()).unwrap();
    assert!(
        !min_files.keys().any(|k| k.starts_with("adapters/")),
        "minimal app must emit 0 adapter modules"
    );
    assert!(
        min_manifest["runtime"].get("adapters").is_none(),
        "minimal manifest must omit empty runtime.adapters"
    );

    let map_src = read("examples/map.wodget");
    let map_policy = read("examples/map-policy.json");
    let map_res = run(json!({
        "target": "wasm",
        "entry": "app.wodget",
        "sources": {"app.wodget": map_src},
        "policy": map_policy,
    }));
    assert_eq!(map_res["status"], "compiled", "{map_res}");
    let map_files = map_res["files"].as_object().unwrap();
    let map_manifest: Value =
        serde_json::from_str(map_files["manifest.json"].as_str().unwrap()).unwrap();
    assert_eq!(
        map_manifest["dom_shell_features"]["has_canvas"],
        json!(true)
    );
    let canvas_ref = &map_manifest["runtime"]["adapters"]["canvas_points"];
    assert_eq!(canvas_ref["module"], json!("./adapters/canvas.mjs"));
    assert_eq!(canvas_ref["feature"], json!("has_canvas"));
    let canvas_js = map_files
        .get("adapters/canvas.mjs")
        .and_then(Value::as_str)
        .expect("map app must emit standalone adapters/canvas.mjs");
    assert!(canvas_js.contains("export function mountAdapter("));
    assert_eq!(
        canvas_ref["bytes"].as_u64().unwrap() as usize,
        canvas_js.len()
    );
    assert!(is_sha256_hex(canvas_ref["sha256"].as_str().unwrap()));
    assert_eq!(
        map_manifest["artifacts"]["adapters/canvas.mjs"]["sha256"],
        canvas_ref["sha256"]
    );
    let plain = min_files["dom-shell.mjs"].as_str().unwrap();
    let rich = map_files["dom-shell.mjs"].as_str().unwrap();
    assert!(!plain.contains("function loadSriModuleScript("));
    assert!(rich.contains("function loadSriModuleScript("));
    assert!(!rich.contains("export function mountAdapter("));
}
