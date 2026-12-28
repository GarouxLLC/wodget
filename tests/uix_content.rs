#[path = "support/flow_contract.rs"]
mod flow_contract;
use serde_json::json;
use wodget::{
    check,
    flow_contract::{RuleStatus, vocabulary::DependencyKind},
    parser,
    web::profile::Profile,
};

fn check_source(
    source: &str,
    profile: Profile,
) -> Result<wodget::artifacts::Artifacts, wodget::Diagnostic> {
    let p = parser::parse(source)?;
    let policy =
        serde_json::from_str(include_str!("../examples/uix-document-values-policy.json")).unwrap();
    Ok(wodget::web::emit(&check::check_profile(
        &p, &policy, profile,
    )?))
}
const SOURCE: &str = include_str!("../examples/uix-document-values.wodget");

#[test]
fn ordinary_document_records_compile_without_special_doc_runtime() {
    let artifacts = check_source(SOURCE, Profile::Uix1).unwrap();
    assert!(!artifacts.files["app.js"].contains("\"UIX-07.values\""));
    assert!(!artifacts.files["app.js"].contains("createDocumentValueStore"));
}

#[test]
fn retired_builtin_doc_types_are_rejected_in_source() {
    for bad in [
        "state source: option<doc_text> = null;",
        "state current: option<document> = null;",
        "state current: option<document_value> = null;",
    ] {
        let replaced = SOURCE.replace("state source: option<text> = null;", bad);
        assert!(
            check_source(&replaced, Profile::Uix1).is_err(),
            "retired builtin type must be rejected: {bad}"
        );
    }
}

#[test]
fn content_contract_tracks_loaded_source_reaching_confined_parse_capability() {
    let p = parser::parse(SOURCE).unwrap();
    let policy: check::Policy =
        serde_json::from_str(include_str!("../examples/uix-document-values-policy.json")).unwrap();
    check::check_profile(&p, &policy, Profile::Uix1).unwrap();
    let contract = flow_contract::contract(
        vec![
            flow_contract::result("loaded", "load", json!(["source"])),
            flow_contract::argument("parsed", "parse", json!(["source"])),
        ],
        &[("r1", "loaded", "parsed")],
    );
    let report = flow_contract::violated(&p, &policy, Profile::Uix1, &contract);
    assert_eq!(flow_contract::status(&report, "r1"), RuleStatus::Violated);
    assert_eq!(dependency(&report, "r1"), Some(DependencyKind::Value));

    let unloaded = SOURCE.replace("set source = v.source;", "");
    assert_ne!(unloaded, SOURCE);
    let p = parser::parse(&unloaded).unwrap();
    check::check_profile(&p, &policy, Profile::Uix1).unwrap();
    let report = flow_contract::passed(&p, &policy, Profile::Uix1, &contract);
    assert_eq!(flow_contract::status(&report, "r1"), RuleStatus::Passed);
}

fn dependency(
    report: &wodget::flow_contract::analysis::Report,
    rule: &str,
) -> Option<wodget::flow_contract::vocabulary::DependencyKind> {
    report
        .rules
        .iter()
        .find(|item| item.id == rule)
        .unwrap_or_else(|| panic!("no rule {rule}"))
        .dependency
}
