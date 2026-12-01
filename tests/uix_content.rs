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
fn source_document_types_are_checked_and_profile_negotiated() {
    let artifacts = check_source(SOURCE, Profile::Uix1).unwrap();
    assert!(artifacts.files["app.js"].contains("UIX-07.values"));
    assert!(check_source(SOURCE, Profile::Legacy).is_err());
}

#[test]
fn nominal_content_cannot_coerce_to_text_or_render_as_an_attribute() {
    for replacement in [
        "state source: option<doc_text> = \"text\";",
        "state source: option<doc_text> = 1;",
    ] {
        assert!(
            check_source(
                &SOURCE.replace("state source: option<doc_text> = null;", replacement),
                Profile::Uix1
            )
            .is_err()
        );
    }
    for view in ["<p>{current}</p>", "<p title={source}>text</p>"] {
        assert!(
            check_source(
                &SOURCE.replace("<p class=\"characters\">{characters}</p>", view),
                Profile::Uix1
            )
            .is_err()
        );
    }
}

/// F1 await into an operation, converted: the label veto on stored source
/// text reaching the parse service is stated as a contract over the textarea
/// that edits it and over the loaded source.
#[test]
fn content_contract_forbids_typed_and_loaded_source_reaching_the_parse_service() {
    let source = SOURCE.replace(
        "<textarea class=\"source\" bind:value={source}>",
        "<textarea input=\"source_text\" class=\"source\" bind:value={source}>",
    );
    assert_ne!(source, SOURCE);
    let p = parser::parse(&source).unwrap();
    let policy: check::Policy =
        serde_json::from_str(include_str!("../examples/uix-document-values-policy.json")).unwrap();
    check::check_profile(&p, &policy, Profile::Uix1).unwrap();
    let contract = flow_contract::contract(
        vec![
            flow_contract::input("typed", "actor:main/source_text"),
            flow_contract::result("loaded", "load", json!(["source"])),
            flow_contract::argument("parsed", "parse", json!(["source"])),
        ],
        &[("r1", "typed", "parsed"), ("r2", "loaded", "parsed")],
    );
    let report = flow_contract::violated(&p, &policy, Profile::Uix1, &contract);
    assert_eq!(
        ["r1", "r2"].map(|rule| flow_contract::status(&report, rule)),
        [RuleStatus::Violated, RuleStatus::Violated]
    );
    assert_eq!(
        ["r1", "r2"].map(|rule| dependency(&report, rule)),
        [Some(DependencyKind::Value), Some(DependencyKind::Value)]
    );
    // Counter-cases: the same rules on programs that differ only in that one
    // source, or both, no longer reaches the parse argument as a value. The
    // named textarea edits the exported text instead of the stored source,
    // and the load handler no longer stores the loaded source.
    //
    // Before the coverage reviews of 2026-11-14 the typed text passed in the
    // first case. It is now a control dependency there: the exported text it
    // edits is a document text the page retains and counts against its
    // document ceilings, which decide how the load call ends (limit 39 of
    // docs/flow-contract-analysis.md), and the load handler still stores
    // what that call returns into the parse argument. Before the second
    // coverage review of 2026-11-14 the loaded source passed in the second
    // case. It is now a control dependency there: the page retains it, and
    // the ledger also decides whether text typed into the textarea bound to
    // the stored source, a document text, is kept. Where no control is bound
    // to the stored source and the handler stores nothing, the ledger
    // reaches no parse argument.
    const STORE: &str = "set source = value.source;";
    let retyped = source.replace(
        "class=\"source\" bind:value={source}>",
        "class=\"source\" bind:value={exported}>",
    );
    let unloaded = source.replace(STORE, "");
    let neither = retyped.replace(STORE, "");
    assert!(retyped != source && unloaded != source && neither != retyped);
    for (text, expected) in [
        (
            &retyped,
            [Some(DependencyKind::Control), Some(DependencyKind::Value)],
        ),
        (
            &unloaded,
            [Some(DependencyKind::Value), Some(DependencyKind::Control)],
        ),
    ] {
        let p = parser::parse(text).unwrap();
        check::check_profile(&p, &policy, Profile::Uix1).unwrap();
        let report = flow_contract::violated(&p, &policy, Profile::Uix1, &contract);
        assert_eq!(["r1", "r2"].map(|rule| dependency(&report, rule)), expected);
        assert_eq!(
            ["r1", "r2"].map(|rule| flow_contract::status(&report, rule)),
            expected.map(|kind| if kind.is_some() {
                RuleStatus::Violated
            } else {
                RuleStatus::Passed
            })
        );
    }
    let p = parser::parse(&neither).unwrap();
    check::check_profile(&p, &policy, Profile::Uix1).unwrap();
    let report = flow_contract::passed(&p, &policy, Profile::Uix1, &contract);
    assert_eq!(
        ["r1", "r2"].map(|rule| flow_contract::status(&report, rule)),
        [RuleStatus::Passed, RuleStatus::Passed]
    );
}

#[test]
fn wire_provider_admits_opaque_content_leaves_with_special_frames() {
    let p = parser::parse(SOURCE).unwrap();
    let mut policy: check::Policy =
        serde_json::from_str(include_str!("../examples/uix-document-values-policy.json")).unwrap();
    policy.providers.insert("load".into(), serde_json::from_value(serde_json::json!({
        "transport":"wire","path":"/api/document_load",
        "configuration":{"schema_version":1,"operation_id":"document_load","method":"GET",
        "parameters":[{"field":"large","location":"query","name":"large"}],"request_bytes":8192,"response_bytes":7*1024*1024}
    })).unwrap());
    check::check_profile(&p, &policy, Profile::Uix1).unwrap();
}

/// The dependency kind reported for one rule; `None` unless it was violated.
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
