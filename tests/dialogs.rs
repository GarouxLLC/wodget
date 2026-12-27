#[path = "support/flow_contract.rs"]
mod flow_contract;
use serde_json::json;
use wodget::{
    check::Policy,
    compile,
    flow_contract::{analysis::Report, vocabulary::DependencyKind},
    parser,
    web::profile::Profile,
};

fn dependency(report: &Report, rule: &str) -> Option<DependencyKind> {
    report
        .rules
        .iter()
        .find(|item| item.id == rule)
        .unwrap_or_else(|| panic!("no rule {rule}"))
        .dependency
}

fn policy() -> Policy {
    serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap()
}

#[test]
fn dialog_admission_requires_controlled_boolean_and_named_accessible_surface() {
    let source = r#"app "Dialog" {layout workspace; style {.modal::backdrop {background:rgba(0,0,0,0.25);} } actor main {state open:bool=false;action cancel(reason:text){set open=false;}view{<dialog class="modal" open={open} aria-label="Edit" closedby="any" on:cancel={cancel(event.reason)}><button>Done</button></dialog>}}}"#;
    compile(source, &policy()).unwrap();
    for (from, to, code) in [
        ("open={open}", "open={1}", "UIX_ATTRIBUTE_TYPE"),
        ("open={open}", "", "DOM_DIALOG"),
        ("aria-label=\"Edit\"", "", "DOM_DIALOG"),
        (
            "closedby=\"any\"",
            "closedby=\"sometimes\"",
            "DOM_ATTRIBUTE",
        ),
        ("closedby=\"any\"", "tabindex=\"bad\"", "DOM_ATTRIBUTE"),
        ("event.reason", "event.target", "UNKNOWN_FIELD"),
        (
            "<button>Done",
            "<button on:cancel={cancel(event.reason)}>Done",
            "DOM_EVENT",
        ),
    ] {
        let error = compile(&source.replace(from, to), &policy()).err().unwrap();
        assert_eq!(error.code, code, "{from}: {error}");
    }
    for selector in [
        ".modal::backdrop p",
        "dialog::before",
        ".modal::backdrop::backdrop",
    ] {
        assert!(compile(&source.replace(".modal::backdrop", selector), &policy()).is_err());
    }
    // Legacy compatibility: unscoped dialog::backdrop, TYPE on open={1}, and tabindex rejection.
    let legacy_source = r#"app "Dialog" {layout workspace; style {dialog::backdrop {background:rgba(0,0,0,0.25);} } actor main {state open:bool=false;action cancel(reason:text){set open=false;}view{<dialog open={open} aria-label="Edit" closedby="any" on:cancel={cancel(event.reason)}><button>Done</button></dialog>}}}"#;
    wodget::check::check_profile(
        &parser::parse(legacy_source).unwrap(),
        &policy(),
        Profile::Legacy,
    )
    .unwrap();
    for (from, to, code) in [
        ("open={open}", "open={1}", "TYPE"),
        ("closedby=\"any\"", "tabindex=\"0\"", "DOM_ATTRIBUTE"),
    ] {
        let err = wodget::check::check_profile(
            &parser::parse(&legacy_source.replace(from, to)).unwrap(),
            &policy(),
            Profile::Legacy,
        )
        .err()
        .unwrap();
        assert_eq!(err.code, code, "legacy {from}: {err}");
    }
}

#[test]
fn company_creation_fixture_validates_then_allocates_stable_records_and_timeline() {
    use serde_json::json;
    use wodget::fixture::Fixture;
    let mut f = Fixture::default();
    let draft = json!({"name":"New synthetic company","domain":"new.example","employees":12,"city":"Boston","icp":true});
    for bad in [
        json!({"name":" "}),
        json!({"employees":-1}),
        json!({"employees":1.5}),
        json!({"employees":1000001}),
        json!({"id":"forged"}),
    ] {
        let mut input = draft.clone();
        input
            .as_object_mut()
            .unwrap()
            .extend(bad.as_object().unwrap().clone());
        assert!(
            f.call(
                "/demo-api/create_company",
                &serde_json::to_vec(&input).unwrap()
            )
            .is_err()
        );
    }
    let first = f
        .call(
            "/demo-api/create_company",
            &serde_json::to_vec(&draft).unwrap(),
        )
        .unwrap();
    assert_eq!(first["id"], "company-13");
    assert_eq!(first["version"], 1);
    let id = serde_json::to_vec(&json!({"id": first["id"]})).unwrap();
    assert_eq!(f.call("/demo-api/get_company", &id).unwrap(), first);
    let timeline = f.call("/demo-api/company_timeline", &id).unwrap();
    assert_eq!(timeline["events"].as_array().unwrap().len(), 1);
    assert_eq!(timeline["events"][0]["event"]["tag"], "Created");
    let second = f
        .call(
            "/demo-api/create_company",
            &serde_json::to_vec(&draft).unwrap(),
        )
        .unwrap();
    assert_eq!(second["id"], "company-14");
}

#[test]
fn company_creation_is_compartmentalized() {
    let source = include_str!("../examples/crm.wodget");
    let mut policy: Policy =
        serde_json::from_str(include_str!("../examples/crm-policy.json")).unwrap();
    compile(source, &policy).unwrap();
    policy
        .actors
        .get_mut("company_creator")
        .unwrap()
        .uses
        .retain(|name| name != "create_company");
    assert_eq!(compile(source, &policy).err().unwrap().code, "CAP_DENIED");
}

const GATE: &str = r#"<input type="checkbox" input="gate" bind:checked={secret}>"#;

fn gate_contract() -> String {
    flow_contract::contract(
        vec![
            flow_contract::input("gate", "actor:main/gate"),
            flow_contract::argument("published", "publish", json!([])),
        ],
        &[("gate_does_not_control_publishing", "gate", "published")],
    )
}

#[test]
fn what_opens_a_dialog_controls_what_its_dismissal_publishes() {
    let source = format!(
        r#"app "Gated dismiss" {{layout workspace; data out{{value:text="";}}capability publish writes out.value;actor main{{uses publish;state secret:bool=true;action cancel(reason:text){{invoke publish(reason);}}view{{{GATE}<dialog open={{secret}} aria-label="Gated" on:cancel={{cancel(event.reason)}}></dialog>}}}}}}"#
    );
    let policy: Policy = serde_json::from_str(r#"{"schema_version":3,"data":{"out":{"fields":{"value":"text"}}},"capabilities":{"publish":{"store":"out","field":"value"}},"actors":{"main":{"reads":[],"uses":["publish"]}}}"#).unwrap();
    compile(&source, &policy).unwrap();
    let report = flow_contract::violated(
        &parser::parse(&source).unwrap(),
        &policy,
        Profile::Legacy,
        &gate_contract(),
    );
    // The analysis reports the dismissal reason as carrying what the dialog
    // was given, so the published argument depends on the gate by value.
    assert_eq!(
        dependency(&report, "gate_does_not_control_publishing"),
        Some(DependencyKind::Value)
    );
    // Counter-case: the checkbox stays named and bound, and the dialog is
    // opened by a constant.
    let constant = source.replace("open={secret}", "open={true}");
    assert_ne!(constant, source);
    compile(&constant, &policy).unwrap();
    flow_contract::passed(
        &parser::parse(&constant).unwrap(),
        &policy,
        Profile::Legacy,
        &gate_contract(),
    );
}

#[test]
fn dialog_open_controls_constant_handlers_descendants_and_nested_dialogs() {
    let policy: Policy=serde_json::from_str(r#"{"schema_version":3,"data":{"out":{"fields":{"value":"number"}}},"capabilities":{"publish":{"store":"out","field":"value"}},"actors":{"main":{"reads":[],"uses":["publish"]}}}"#).unwrap();
    for view in [
        r#"<dialog open={secret} aria-label="Gated" on:cancel={send()}></dialog>"#,
        r#"<dialog open={secret} aria-label="Gated"><button on:click={send()}>Send</button></dialog>"#,
        r#"<dialog open={secret} aria-label="Outer"><dialog open={true} aria-label="Inner" on:cancel={send()}></dialog></dialog>"#,
        r#"<dialog open={true} aria-label="Outer"><dialog open={secret} aria-label="Inner"><button on:click={send()}>Send</button></dialog></dialog>"#,
        r#"<dialog open={secret} aria-label="Gated"><Control on:send={send()}></Control></dialog>"#,
    ] {
        for secret in ["true", "false"] {
            let source = format!(
                r#"app "Dialog flow" {{layout workspace;data out{{value:number=0;}}capability publish writes out.value;
component Control {{event send:bool;view{{<button on:click={{send(true)}}>Send</button>}}}}
actor main{{uses publish;state secret:bool={secret};action send(){{invoke publish(1);}}view{{{GATE}{view}}}}}}}"#
            );
            compile(&source, &policy).unwrap();
            let report = flow_contract::violated(
                &parser::parse(&source).unwrap(),
                &policy,
                Profile::Legacy,
                &gate_contract(),
            );
            assert_eq!(
                dependency(&report, "gate_does_not_control_publishing"),
                Some(DependencyKind::Control),
                "{view}"
            );
            // Counter-case: the checkbox stays named and bound, and every
            // dialog is opened by a constant.
            let constant = source.replace("open={secret}", "open={true}");
            assert_ne!(constant, source);
            compile(&constant, &policy).unwrap();
            flow_contract::passed(
                &parser::parse(&constant).unwrap(),
                &policy,
                Profile::Legacy,
                &gate_contract(),
            );
        }
    }
}
