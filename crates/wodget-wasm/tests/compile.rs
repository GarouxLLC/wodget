//! The in-memory entry point compiles to the WASM target by default (and to
//! the legacy JS+SES `web` target when requested) and reports rejections as
//! structured diagnostics.

use serde_json::{Value, json};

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

fn assert_hello_world_wasm(response: &Value) {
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

    let binary_files = response["binary_files"].as_array().unwrap();
    assert_eq!(binary_files, &[json!("app.wir")]);
    let wir_b64 = response["binary_contents"]["app.wir"].as_str().unwrap();
    assert!(!wir_b64.is_empty());
    let wir = decode_base64(wir_b64);
    assert!(wir.starts_with(b"WIR1"), "app.wir missing WIR1 magic");

    let manifest: Value = serde_json::from_str(files["manifest.json"].as_str().unwrap()).unwrap();
    assert_eq!(
        manifest["artifacts"]["app.wir"]["bytes"].as_u64(),
        Some(wir.len() as u64)
    );
}

#[test]
fn hello_world_compiles_to_wasm_files_by_default() {
    let response = run(json!({
        "entry": "app.wodget",
        "sources": {"app.wodget": read("examples/hello-world/app.wodget")},
        "policy": read("examples/hello-world/policy.json"),
    }));
    assert_hello_world_wasm(&response);
}

#[test]
fn hello_world_compiles_with_explicit_wasm_target() {
    let response = run(json!({
        "target": "wasm",
        "entry": "app.wodget",
        "sources": {"app.wodget": read("examples/hello-world/app.wodget")},
        "policy": read("examples/hello-world/policy.json"),
    }));
    assert_hello_world_wasm(&response);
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
    assert!(response["binary_contents"]["app.wir"].as_str().is_some());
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

fn pii(source: &str, contract: Option<&str>) -> Value {
    let mut request = json!({
        "entry": "app.wodget",
        "sources": {"app.wodget": source},
        "policy": read("examples/pii-flow/policy.json"),
    });
    if let Some(contract) = contract {
        request["flow_contract"] = json!(contract);
    }
    run(request)
}

#[test]
fn a_flow_contract_is_checked_before_compiling() {
    let source = read("examples/pii-flow/app.wodget");
    let contract = read("examples/pii-flow/flow.contract.json");

    let unchecked = pii(&source, None);
    assert_eq!(unchecked["status"], "compiled", "{unchecked}");
    assert_eq!(unchecked["target"], "wasm");
    assert_eq!(unchecked["flow"]["status"], "not_requested");
    assert_eq!(unchecked["flow"]["rules"], json!([]));

    let checked = pii(&source, Some(&contract));
    assert_eq!(checked["status"], "compiled", "{checked}");
    assert_eq!(checked["target"], "wasm");
    assert_eq!(checked["flow"]["status"], "checked");
    assert_eq!(
        checked["flow"]["rules"],
        json!([{"id": "ssn_stays_off_the_lobby_screen", "status": "passed"}])
    );
    let evidence: Value = serde_json::from_str(
        checked["files"]["flow-contract.evidence.json"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(evidence["status"], "checked");
    assert_eq!(evidence["contract_identity"], checked["flow"]["identity"]);
    let wir = decode_base64(checked["binary_contents"]["app.wir"].as_str().unwrap());
    assert!(wir.starts_with(b"WIR1"));

    let leak = source.replace(
        "invoke post_status(status);",
        "invoke post_status(\"Case received for \" + ssn);",
    );
    assert_ne!(leak, source);
    assert_eq!(pii(&leak, None)["status"], "compiled");
    let rejected = pii(&leak, Some(&contract));
    assert_eq!(rejected["status"], "rejected", "{rejected}");
    assert_eq!(rejected["flow"]["status"], "failed");
    assert_eq!(rejected["flow"]["rules"][0]["status"], "violated");
    let codes: Vec<&str> = rejected["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["code"].as_str())
        .collect();
    assert!(codes.contains(&"FLOW_CONTRACT_VIOLATION"), "{rejected}");
}

#[test]
fn a_malformed_contract_is_reported_against_the_contract_file() {
    let response = pii(
        &read("examples/pii-flow/app.wodget"),
        Some("{\"schema_version\": 1}"),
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
