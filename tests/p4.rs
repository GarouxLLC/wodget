#[path = "support/flow_contract.rs"]
mod flow_contract;
use serde_json::json;
use wodget::{
    check::Policy, compile, flow_contract::vocabulary::DependencyKind, forms, parser,
    web::profile::Profile,
};
const SOURCE: &str = include_str!("../examples/p4-company.wodget");
fn policy() -> Policy {
    serde_json::from_str(include_str!("../examples/p4-company-policy.json")).unwrap()
}
#[test]
fn forms_accept_canonical_values_without_losing_newer_or_reverted_edits() {
    let initial = forms::initial(json!({"name":"old","count":"1"}), 1);
    let sent = forms::edit(&initial, "name", json!("submitted"));
    let ticket = forms::capture(&sent);
    let newer = forms::edit(&sent, "name", json!("old"));
    let accepted = forms::accept(&newer, &ticket, json!({"name":"SUBMITTED","count":"2"}));
    assert_eq!(accepted["draft"], json!({"name":"old","count":"2"}));
    assert_eq!(accepted["dirty"], true);
    assert_eq!(accepted["baseline"]["name"], "SUBMITTED");
    assert_eq!(
        forms::accept(&accepted, &ticket, json!({"name":"late","count":"3"})),
        accepted
    );
    let replacement = forms::reset(&newer, json!({"name":"other record","count":"5"}));
    assert_eq!(
        forms::accept(&replacement, &ticket, json!({"name":"late","count":"3"})),
        replacement
    );
    let other = forms::initial(json!({"name":"other form","count":"0"}), 2);
    assert_eq!(
        forms::accept(&other, &ticket, json!({"name":"late","count":"3"})),
        other
    );
    let initial = forms::initial(json!({"pair":{"a":"old","b":"B"}}), 1);
    let ticket = forms::capture(&initial);
    let edited = forms::edit(&initial, "pair", json!({"a":"new","b":"B"}));
    assert_eq!(
        forms::accept(&edited, &ticket, json!({"pair":{"b":"B","a":"new"}}))["dirty"],
        false
    );
}
#[test]
fn forms_are_typed() {
    compile(SOURCE, &policy()).unwrap();
    for (old, new) in [
        (
            "set details.draft.name=value;",
            "set details.baseline.name=value;",
        ),
        ("form_touch(f,\"name\")", "form_touch(f,\"missing\")"),
        (
            "field_issue(d,\"name\",\"required\"",
            "field_issue(d,\"missing\",\"required\"",
        ),
        (
            "form_accept(f,ticket,to_draft(canonical,zero))",
            "form_accept(f,ticket,canonical)",
        ),
        (
            "bind:value={inline.draft.name}",
            "bind:value={inline.baseline.name}",
        ),
        (
            "record NameDraft {name:text;}",
            "record NameDraft {name:text;} record NestedOwner {owner:form<NameDraft>;}",
        ),
        (
            "record NameDraft {name:text;}",
            "record NameDraft {name:text;} union HiddenOwner {Owned(form<NameDraft>);}",
        ),
        (
            "form inline:NameDraft={name:\"\"};",
            "state inline:list<form<NameDraft>>=[];",
        ),
    ] {
        assert!(
            compile(&SOURCE.replace(old, new), &policy()).is_err(),
            "{new}"
        );
    }
}

#[test]
fn what_is_typed_into_a_form_field_reaches_the_update_argument_through_its_snapshot() {
    let policy = policy();
    let source = SOURCE.replace(
        "<input class=\"inline-name\" bind:value={inline.draft.name}",
        "<input class=\"inline-name\" input=\"inline_name\" bind:value={inline.draft.name}",
    );
    assert_ne!(source, SOURCE);
    compile(&source, &policy).unwrap();
    let contract = flow_contract::contract(
        vec![
            flow_contract::input("inline_name", "actor:editor/inline_name"),
            flow_contract::argument("update", "update_company", json!([])),
        ],
        &[("the_name_is_not_saved", "inline_name", "update")],
    );
    let report = flow_contract::violated(
        &parser::parse(&source).unwrap(),
        &policy,
        Profile::Legacy,
        &contract,
    );
    assert_eq!(report.rules[0].dependency, Some(DependencyKind::Value));
    // Counter-case: the same named site, bound to a state nothing reads in
    // place of the form field.
    let unread = SOURCE
        .replace(
            "<input class=\"inline-name\" bind:value={inline.draft.name}",
            "<input class=\"inline-name\" input=\"inline_name\" bind:value={note}",
        )
        .replace(
            "form inline:NameDraft={name:\"\"};",
            "form inline:NameDraft={name:\"\"};state note:text=\"\";",
        );
    assert!(unread.contains("bind:value={note}") && unread.contains("state note:text"));
    compile(&unread, &policy).unwrap();
    flow_contract::passed(
        &parser::parse(&unread).unwrap(),
        &policy,
        Profile::Legacy,
        &contract,
    );
}

#[test]
fn form_types_and_validators_link_through_modules() {
    let sources=std::collections::BTreeMap::from([
      ("app.ifc".into(),r#"app "Forms" {layout workspace;import {Draft,validate} from "./forms.ifc";actor main {form editor:Draft={name:""};derive issues:list<issue<Draft>>=validate(editor.draft);view {<p>{length(issues)}</p>}}}"#.into()),
      ("forms.ifc".into(),r#"module {export record Draft {name:text;} export fn validate(d:Draft)->list<issue<Draft>>=if d.name=="" then [field_issue(d,"name","required","Name required")] else []; }"#.into()),
    ]);
    let linked = wodget::modules::link("app.ifc", &sources).unwrap();
    let policy:Policy=serde_json::from_value(json!({"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}})).unwrap();
    linked.compile(&policy, false).unwrap();
}
