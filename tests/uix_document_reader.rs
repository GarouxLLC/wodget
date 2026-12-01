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
fn reader_contract_selects_its_feature_and_closed_asset_port() {
    let p = parser::parse(SOURCE).unwrap();
    let mut policy = reader_policy();
    let artifacts = web::emit(&check::check_profile(&p, &policy, Profile::Uix1).unwrap());
    let features: serde_json::Value =
        serde_json::from_str(&artifacts.files["features.json"]).unwrap();
    assert!(
        features["required_features"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f == "UIX-07.reader")
    );
    let ir: serde_json::Value = serde_json::from_str(&artifacts.files["ir.json"]).unwrap();
    assert_eq!(ir["schema_version"], 38);
    assert_eq!(
        check::check_profile(&p, &policy, Profile::Legacy)
            .err()
            .unwrap()
            .code,
        "UIX_PROFILE"
    );
    policy.providers.get_mut("reader").unwrap().adapter = Some("canvas_points".into());
    assert_eq!(
        check::check_profile(&p, &policy, Profile::Uix1)
            .err()
            .unwrap()
            .code,
        "ASSET_LOCAL_ONLY"
    );
}

#[test]
fn interactive_reader_rejects_adapter_configuration() {
    let p = parser::parse(SOURCE).unwrap();
    let mut policy = reader_policy();
    policy.providers.get_mut("reader").unwrap().configuration =
        Some(serde_json::json!({"html":true}));
    assert_eq!(
        check::check_profile(&p, &policy, Profile::Uix1)
            .err()
            .unwrap()
            .code,
        "HOST_SCHEMA"
    );
}

/// F1 host delivery into an operation, converted: the label veto on the
/// document shown by the reader is stated as a contract from the loaded
/// document to the reader's argument. F28 (reader input within presentation
/// clearance) is retired with no endpoint.
#[test]
fn reader_contract_forbids_a_loaded_document_reaching_the_reader() {
    let p = parser::parse(SOURCE).unwrap();
    let policy = reader_policy();
    check::check_profile(&p, &policy, Profile::Uix1).unwrap();
    let contract = flow_contract::contract(
        vec![
            flow_contract::result("loaded", "load", json!(["document"])),
            flow_contract::argument("shown", "reader", json!(["document"])),
        ],
        &[("r1", "loaded", "shown")],
    );
    let report = flow_contract::violated(&p, &policy, Profile::Uix1, &contract);
    assert_eq!(flow_contract::status(&report, "r1"), RuleStatus::Violated);
    assert_eq!(
        report.rules[0].dependency,
        Some(wodget::flow_contract::vocabulary::DependencyKind::Value)
    );
    // Counter-case: the same rule on a program that differs only in that the
    // load handler no longer stores the loaded document, which then no
    // longer reaches the reader as a value. Before the coverage reviews of
    // 2026-11-14 the rule passed. The page retains the arriving document and
    // counts it against its document ceilings, which decide how the calls
    // that carry a document end (limit 39 of docs/flow-contract-analysis.md),
    // so it stays a control dependency.
    let unloaded = SOURCE.replace("set current = value.document;", "");
    assert_ne!(unloaded, SOURCE);
    let p = parser::parse(&unloaded).unwrap();
    check::check_profile(&p, &policy, Profile::Uix1).unwrap();
    let report = flow_contract::violated(&p, &policy, Profile::Uix1, &contract);
    assert_eq!(flow_contract::status(&report, "r1"), RuleStatus::Violated);
    assert_eq!(
        report.rules[0].dependency,
        Some(wodget::flow_contract::vocabulary::DependencyKind::Control)
    );
}
