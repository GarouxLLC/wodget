#[path = "support/flow_contract.rs"]
mod flow_contract;
use serde_json::json;
use wodget::{
    check::Policy,
    flow_contract::RuleStatus,
    parser,
    providers::neutral::{admission, doc_markdown},
    web::{self, profile::Profile},
};

const SOURCE: &str = include_str!("../examples/uix-document-reader.wodget");
const TEST_DOC_MARKDOWN_DIGEST: &str =
    "0000000000000000000000000000000000000000000000000000000000000000";

fn reader_policy() -> Policy {
    serde_json::from_str(include_str!("../examples/uix-document-reader-policy.json")).unwrap()
}

fn reader_neutral(policy: &Policy) -> (admission::Inputs, wodget::boundary::admission::Policy) {
    doc_markdown::admission_for_policy(policy, TEST_DOC_MARKDOWN_DIGEST)
        .expect("build doc_markdown_v1 neutral admission")
}

#[test]
fn reader_example_renders_ordinary_records_without_retired_host_adapters() {
    let p = parser::parse(SOURCE).unwrap();
    let policy = reader_policy();
    let (inputs, approval) = reader_neutral(&policy);
    let checked = admission::check(&p, &policy, Profile::Uix1, &inputs, &approval).unwrap();
    let artifacts = web::emit(checked.checked());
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
    let (inputs, approval) = reader_neutral(&policy);
    let p = parser::parse(SOURCE).unwrap();
    assert!(admission::check(&p, &policy, Profile::Uix1, &inputs, &approval).is_err());
}

#[test]
fn reader_contract_tracks_loaded_document_flowing_to_export() {
    let p = parser::parse(SOURCE).unwrap();
    let policy = reader_policy();
    let (inputs, approval) = reader_neutral(&policy);
    admission::check(&p, &policy, Profile::Uix1, &inputs, &approval).unwrap();
    let contract = flow_contract::contract(
        vec![
            flow_contract::result("loaded", "load", json!(["document"])),
            flow_contract::argument("exported", "export_doc", json!(["document"])),
        ],
        &[("r1", "loaded", "exported")],
    );
    let report =
        flow_contract::violated_neutral(&p, &policy, Profile::Uix1, &inputs, &approval, &contract);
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
    admission::check(&p, &policy, Profile::Uix1, &inputs, &approval).unwrap();
    let report =
        flow_contract::passed_neutral(&p, &policy, Profile::Uix1, &inputs, &approval, &contract);
    assert_eq!(flow_contract::status(&report, "r1"), RuleStatus::Passed);
}
