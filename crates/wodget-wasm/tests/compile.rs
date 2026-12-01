//! The in-memory entry point produces the same kinds of artifacts as
//! `compile-web` and reports rejections as structured diagnostics.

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

#[test]
fn hello_world_compiles_to_web_files() {
    let response = run(json!({
        "entry": "app.wodget",
        "sources": {"app.wodget": read("examples/hello-world/app.wodget")},
        "policy": read("examples/hello-world/policy.json"),
    }));
    assert_eq!(response["status"], "compiled", "{response}");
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
    assert_eq!(unchecked["flow"]["status"], "not_requested");
    assert_eq!(unchecked["flow"]["rules"], json!([]));

    let checked = pii(&source, Some(&contract));
    assert_eq!(checked["status"], "compiled", "{checked}");
    assert_eq!(checked["flow"]["status"], "checked");
    assert_eq!(
        checked["flow"]["rules"],
        json!([{"id": "ssn_stays_off_the_lobby_screen", "status": "passed"}])
    );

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
