#[path = "support/flow_contract.rs"]
mod flow_contract;
use serde_json::json;
use wodget::{
    check::{self, Policy},
    flow_contract::RuleStatus,
    parser,
    web::{self, profile::Profile},
};

const SOURCE: &str = include_str!("../examples/uix-document-reader.wodget");
fn reader_policy() -> Policy {
    serde_json::from_str(include_str!("../examples/uix-document-reader-policy.json")).unwrap()
}

#[test]
fn reader_example_renders_ordinary_records_without_retired_host_adapters() {
    let p = parser::parse(SOURCE).unwrap();
    let policy = reader_policy();
    let checked = check::check_profile(&p, &policy, Profile::Uix1).unwrap();
    let artifacts = web::emit(&checked);
    assert!(!artifacts.files["app.js"].contains("document_reader"));
    assert!(!artifacts.files["app.js"].contains("createDocumentValueStore"));
    assert!(artifacts.files["app.js"].contains("doc-root"));
}

#[test]
fn retired_document_reader_host_adapter_is_rejected() {
    let mut policy = reader_policy();
    policy.providers.insert(
        "load".into(),
        serde_json::from_value(json!({"transport":"host","adapter":"document_reader"})).unwrap(),
    );
    let p = parser::parse(SOURCE).unwrap();
    assert!(check::check_profile(&p, &policy, Profile::Uix1).is_err());
}

#[test]
fn reader_contract_tracks_loaded_document_flowing_to_export() {
    let p = parser::parse(SOURCE).unwrap();
    let policy = reader_policy();
    check::check_profile(&p, &policy, Profile::Uix1).unwrap();
    let contract = flow_contract::contract(
        vec![
            flow_contract::result("loaded", "load", json!(["document"])),
            flow_contract::argument("exported", "export_doc", json!(["document"])),
        ],
        &[("r1", "loaded", "exported")],
    );
    let report = flow_contract::violated(&p, &policy, Profile::Uix1, &contract);
    assert_eq!(flow_contract::status(&report, "r1"), RuleStatus::Violated);
    assert_eq!(
        report.rules[0].dependency,
        Some(wodget::flow_contract::vocabulary::DependencyKind::Value)
    );

    // Counter-case: when `loaded` does not read `v.document`, the loaded document
    // no longer reaches `export_doc` at all.
    let unloaded = SOURCE.replace("set current = v.document;", "").replace(
        r#"set status = "Loaded " + text(length(v.document.blocks)) + " blocks";"#,
        r#"set status = "Loaded";"#,
    );
    assert_ne!(unloaded, SOURCE);
    let p = parser::parse(&unloaded).unwrap();
    check::check_profile(&p, &policy, Profile::Uix1).unwrap();
    let report = flow_contract::passed(&p, &policy, Profile::Uix1, &contract);
    assert_eq!(flow_contract::status(&report, "r1"), RuleStatus::Passed);
}
