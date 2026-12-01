#[path = "support/uix_activation.rs"]
mod fixture;
#[path = "support/flow_contract.rs"]
mod flow_contract;
#[path = "support/uix_service_policy.rs"]
mod uix_service_policy;
use serde_json::json;
use wodget::{
    check,
    flow_contract::{RuleStatus, vocabulary::DependencyKind},
    modules, parser,
    web::{
        self,
        profile::{Features, Profile},
    },
};

#[test]
fn activation_descriptors_and_service_schemas_are_closed() {
    let out = fixture::compile(fixture::SOURCE).unwrap();
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    assert_eq!(ir["schema_version"], 38);
    let f: Features = serde_json::from_str(&out.files["features.json"]).unwrap();
    f.validate().unwrap();
    assert!(f.required_features.iter().any(|f| f == "UIX-06.activation"));
    for (from, to, code) in [
        (
            "activate:click={copy(CopyInput{text:content})}",
            "",
            "UIX_ACTIVATION",
        ),
        ("on:activation={copied(event)}", "", "UIX_ACTIVATION"),
        (
            "activate:click={copy(CopyInput{text:content})}",
            "activate:keydown={copy(CopyInput{text:content})}",
            "UIX_ACTIVATION",
        ),
        (
            "class=\"copy\"",
            "class=\"copy\" type=\"submit\"",
            "UIX_ACTIVATION",
        ),
        (
            "class=\"copy\"",
            "class=\"copy\" on:click={ordinary()}",
            "UIX_ACTIVATION",
        ),
        ("copy mutation", "copy query", "EFFECT"),
        ("max_utf8_bytes:400000", "max_utf8_bytes:400001", "PARSE"),
        (
            "record PrintInput{}",
            "record PrintInput{extra:bool;}",
            "TYPE",
        ),
        // N7: the adapter ABI is exact for both activation services.
        ("max_utf8_bytes:512", "max_utf8_bytes:513", "HOST_SCHEMA"),
        (
            "values:[\"requested\"]",
            "values:[\"requested\",\"queued\"]",
            "HOST_SCHEMA",
        ),
    ] {
        let error = fixture::compile(&fixture::SOURCE.replace(from, to))
            .err()
            .unwrap_or_else(|| panic!("{from} -> {to} compiled"));
        assert_eq!(error.code, code, "{from} -> {to}: {error}");
    }
    let p = parser::parse(fixture::SOURCE).unwrap();
    let policy = fixture::policy(&p);
    assert_eq!(
        check::check_profile(&p, &policy, Profile::Legacy)
            .err()
            .unwrap()
            .code,
        "UIX_ACTIVATION"
    );
}

#[test]
fn activation_modules_and_formatter_preserve_operation_calls() {
    let formatted = wodget::language::formatter::format(fixture::SOURCE).unwrap();
    fixture::compile(&formatted).unwrap();
    let sources = std::collections::BTreeMap::from([("app.ifc".into(), formatted)]);
    let linked = modules::link("app.ifc", &sources).unwrap();
    let p = parser::parse(fixture::SOURCE).unwrap();
    let policy = fixture::policy(&p);
    let checked = linked.check_profile(&policy, Profile::Uix1).unwrap();
    assert!(web::static_execution::emit(&checked, None).is_ok());
}

#[test]
fn neutral_platform_rejects_shared_document_print_without_a_packaging_wrapper() {
    use wodget::{
        boundary::admission::Policy,
        providers::neutral::admission::{self, Inputs},
        web::embed,
    };
    let mut p = parser::parse(fixture::SOURCE).unwrap();
    let approval: Policy =
        serde_json::from_str(r#"{"schema_version":2,"bindings":{},"actors":{}}"#).unwrap();
    let inputs = Inputs::parse(r#"{"schema_version":1,"contracts":{},"bindings":{}}"#).unwrap();
    {
        let policy = fixture::policy(&p);
        let checked = admission::check(&p, &policy, Profile::Uix1, &inputs, &approval).unwrap();
        // Generic standalone embedding permits print under its ownership premise.
        assert!(web::embed::emit(&checked).is_ok());
        assert_eq!(
            embed::emit_shared_document(&checked).err().unwrap().code,
            "SHARED_DOCUMENT_PROFILE"
        );
        assert_eq!(
            embed::emit_shared_document_with_materials(&checked, &Default::default())
                .err()
                .unwrap()
                .code,
            "SHARED_DOCUMENT_PROFILE"
        );
    }
    fixture::clipboard_only(&mut p);
    let policy = fixture::policy(&p);
    let checked = admission::check(&p, &policy, Profile::Uix1, &inputs, &approval).unwrap();
    assert!(embed::emit_shared_document(&checked).is_ok());
}

/// F27 print half and I11 are retired (`removed-presentation-only`, `removed`):
/// what a printed page shows is outside the contract. A value another actor
/// renders is not a control dependency of the print occurrence, so the rule
/// on the print capability's argument is reported as passed.
#[test]
fn page_print_beside_another_actors_typed_value_compiles_and_its_argument_rule_passes() {
    let source = fixture::SOURCE.replacen(
        "actor main",
        r#"actor note_owner{state note:text="synthetic note";view{<input type="text" input="note_text" bind:value={note}><p>{note}</p>}}actor main"#,
        1,
    );
    let p = parser::parse(&source).unwrap();
    let mut policy = fixture::policy(&p);
    policy.actors.insert(
        "note_owner".into(),
        check::ActorPolicy {
            reads: vec![],
            uses: vec![],
        },
    );
    check::check_profile(&p, &policy, Profile::Uix1).unwrap();
    let report = flow_contract::passed(
        &p,
        &policy,
        Profile::Uix1,
        &flow_contract::contract(
            vec![
                flow_contract::input("note", "actor:note_owner/note_text"),
                flow_contract::argument("print", "print", json!([])),
            ],
            &[("r1", "note", "print")],
        ),
    );
    assert_eq!(flow_contract::status(&report, "r1"), RuleStatus::Passed);
}

/// F27 clipboard half, converted: the label veto on text reaching the copy
/// activation is stated as a contract over a named input site.
#[test]
fn clipboard_contract_forbids_typed_text_reaching_the_copy_activation() {
    let source = fixture::SOURCE.replace(
        "<button class=\"print\"",
        "<input type=\"text\" input=\"clip_text\" bind:value={content}><button class=\"print\"",
    );
    assert_ne!(source, fixture::SOURCE);
    let p = parser::parse(&source).unwrap();
    let policy = fixture::policy(&p);
    check::check_profile(&p, &policy, Profile::Uix1).unwrap();
    let contract = flow_contract::contract(
        vec![
            flow_contract::input("typed", "actor:main/clip_text"),
            flow_contract::effect("clipboard", "clipboard_write"),
            flow_contract::argument("copy", "copy", json!(["text"])),
            flow_contract::argument("print", "print", json!([])),
        ],
        &[
            ("r1", "typed", "clipboard"),
            ("r2", "typed", "copy"),
            ("r3", "typed", "print"),
        ],
    );
    let report = flow_contract::violated(&p, &policy, Profile::Uix1, &contract);
    assert_eq!(
        ["r1", "r2", "r3"].map(|rule| flow_contract::status(&report, rule)),
        [
            RuleStatus::Violated,
            RuleStatus::Violated,
            RuleStatus::Passed
        ]
    );
    assert_eq!(
        ["r1", "r2", "r3"].map(|rule| dependency(&report, rule)),
        [
            Some(DependencyKind::Value),
            Some(DependencyKind::Value),
            None
        ]
    );
    // Counter-case: the same rules on a program that differs only in that the
    // named input edits the follow-up text instead of the copied content.
    let retyped = source.replace(
        "input=\"clip_text\" bind:value={content}",
        "input=\"clip_text\" bind:value={follow}",
    );
    assert_ne!(retyped, source);
    let p = parser::parse(&retyped).unwrap();
    check::check_profile(&p, &policy, Profile::Uix1).unwrap();
    let report = flow_contract::passed(&p, &policy, Profile::Uix1, &contract);
    assert_eq!(
        ["r1", "r2", "r3"].map(|rule| flow_contract::status(&report, rule)),
        [RuleStatus::Passed, RuleStatus::Passed, RuleStatus::Passed]
    );
}

#[test]
fn activation_requires_the_actor_grant() {
    let p = parser::parse(fixture::SOURCE).unwrap();
    let mut policy = fixture::policy(&p);
    policy
        .actors
        .get_mut("main")
        .unwrap()
        .uses
        .retain(|n| n != "copy");
    assert_eq!(
        check::check_profile(&p, &policy, Profile::Uix1)
            .err()
            .unwrap()
            .code,
        "CAP_DENIED"
    );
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
