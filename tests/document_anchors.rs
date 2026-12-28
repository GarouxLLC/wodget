use wodget::{
    check::{self, Policy},
    parser,
    web::{self, profile::Profile},
};

fn policy() -> Policy {
    serde_json::from_value(serde_json::json!({"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}})).unwrap()
}
fn source(declarations: &str, body: &str) -> String {
    format!(
        r#"app "Anchors" {{ layout workspace; actor main {{ ref at:element_ref<focusable>; state open:bool=true; {declarations} action close(){{set open=false;}} view {{<button ref={{at}}>Target</button>{body}}} }} }}"#
    )
}
fn code(src: &str) -> String {
    let p = parser::parse(src).unwrap();
    check::check_profile(&p, &policy(), Profile::Uix1)
        .err()
        .unwrap()
        .code
}
#[test]
fn element_anchor_selects_feature_and_ir() {
    let p=parser::parse(&source("",r#"<aside anchor={at} popover={open} on:cancel={close()} on:anchorlost={close()}><button>Inside</button></aside>"#)).unwrap();
    let policy = policy();
    let c = check::check_profile(&p, &policy, Profile::Uix1).unwrap();
    let out = web::emit(&c);
    let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    assert_eq!(ir["schema_version"], 50);
    assert!(out.files["app.js"].contains("function anchorPreflight"));
    assert!(out.files["app.js"].contains("UIX-02.refs.anchors"));
}
#[test]
fn anchor_type_does_not_enter_data_or_computation() {
    for declaration in [
        "state a:anchor=null;",
        "derive a:anchor=at;",
        "action use(a:anchor){}",
    ] {
        assert_eq!(code(&source(declaration, "")), "TYPE", "{declaration}");
    }
    for declaration in [
        "record Box {value:anchor;}",
        "record Box {value:list<anchor>;}",
        "fn same(a:anchor)->anchor=a;",
    ] {
        let s = source("", "").replace("actor main", &format!("{declaration} actor main"));
        assert_eq!(code(&s), "TYPE", "{declaration}");
    }
    assert_eq!(
        code(&source("", r#"<div>{text(range_anchor(at,"x"))}</div>"#)),
        "TYPE"
    );
}
#[test]
fn anchors_require_controlled_popover_and_registered_reader() {
    assert_eq!(
        code(&source("", r#"<aside anchor={at}></aside>"#)),
        "DOM_POPOVER"
    );
    assert_eq!(
        code(&source("", r#"<aside on:anchorlost={close()}></aside>"#)),
        "DOM_POPOVER"
    );
    assert_eq!(
        code(&source(
            "",
            r#"<aside anchor={key_anchor(at,"x")} popover={open}></aside>"#
        )),
        "TYPE"
    );
    assert_eq!(
        code(&source(
            "ref reader:element_ref<reader>;",
            r#"<div ref={reader}></div>"#
        )),
        "REFERENCE_TYPE"
    );
}
#[test]
fn programs_without_anchors_do_not_emit_anchor_runtime() {
    let p = parser::parse(&source("", "<p>Plain</p>")).unwrap();
    let policy = policy();
    let out = web::emit(&check::check_profile(&p, &policy, Profile::Uix1).unwrap());
    assert!(!out.files["app.js"].contains("anchorBrands"));
    assert!(!out.files["app.js"].contains("UIX-02.refs.anchors"));
}

#[test]
fn document_anchor_example_compiles() {
    let files = [
        (
            "examples/document-interaction.wodget".into(),
            include_str!("../examples/document-interaction.wodget").into(),
        ),
        (
            "libraries/ui/anchored-popover.wodget".into(),
            include_str!("../libraries/ui/anchored-popover.wodget").into(),
        ),
    ]
    .into_iter()
    .collect();
    let linked = wodget::modules::link("examples/document-interaction.wodget", &files).unwrap();
    let policy =
        serde_json::from_str(include_str!("../examples/document-interaction-policy.json")).unwrap();
    let c = linked.check_profile(&policy, Profile::Uix1).unwrap();
    web::emit(&c);
}

#[test]
fn editor_anchor_expressions_are_type_checked_locally() {
    for expression in [
        "selection_anchor(at)",
        "selection_anchor()",
        "selection_anchor(at, at)",
    ] {
        assert_eq!(
            code(&source(
                "",
                &format!("<aside anchor={{{expression}}} popover={{open}}></aside>")
            )),
            "TYPE"
        );
    }
    let src = include_str!("../examples/uix-document-editor.wodget");
    let policy: Policy =
        serde_json::from_str(include_str!("../examples/uix-document-editor-policy.json")).unwrap();
    let p = parser::parse(src).unwrap();
    let (inputs, approval) = wodget::providers::neutral::doc_markdown::admission_for_policy(
        &policy,
        "0000000000000000000000000000000000000000000000000000000000000000",
    )
    .unwrap();
    let checked = wodget::providers::neutral::admission::check(
        &p,
        &policy,
        Profile::Uix1,
        &inputs,
        &approval,
    )
    .unwrap();
    let output = web::emit(checked.checked());
    assert!(output.files["features.json"].contains("UIX-07.editor"));
}

#[test]
fn forwarding_conditional_and_formatter_preserve_anchor_type() {
    let src=source("ref other:element_ref<element>;",r#"<div ref={other}></div><Relay at={if open then at else other} open={open}><fill name="content"><button>Action</button></fill></Relay>"#)
        .replace("actor main",r#"component Relay {prop at:anchor;prop open:bool;slot content;view{<aside anchor={at} popover={open}><slot name="content"></slot></aside>}} actor main"#);
    let formatted = wodget::language::formatter::format(&src).unwrap();
    assert_eq!(
        wodget::language::formatter::format(&formatted).unwrap(),
        formatted
    );
    let p = parser::parse(&formatted).unwrap();
    check::check_profile(&p, &policy(), Profile::Uix1).unwrap();
    let src=source("",r#"<Relay at={at}><fill name="content" let:target="target"><aside anchor={target} popover={open}>Popover</aside></fill></Relay>"#)
        .replace("actor main",r#"component Relay {prop at:anchor;slot content(target:anchor);view{<slot name="content" target={at}></slot>}} actor main"#);
    let p = parser::parse(&src).unwrap();
    check::check_profile(&p, &policy(), Profile::Uix1).unwrap();
}

#[test]
fn obvious_anchor_cycles_fail_before_emission() {
    let src = source(
        "ref own:element_ref<element>;",
        r#"<aside anchor={own} popover={open}><div ref={own}>Cycle</div></aside>"#,
    );
    assert_eq!(code(&src), "TYPE");
    let src = source(
        "ref one:element_ref<element>;ref two:element_ref<element>;",
        r#"<aside ref={one} anchor={two} popover={open}></aside><aside ref={two} anchor={one} popover={open}></aside>"#,
    );
    assert_eq!(code(&src), "TYPE");
}

#[path = "support/flow_contract.rs"]
mod flow_contract;
#[test]
fn anchor_mount_and_popup_keyboard_eligibility_are_control_dependencies() {
    use serde_json::json;
    for (controlled, view) in [
        (
            true,
            r#"<aside anchor={at} popover={open} on:anchorlost={send()}><button disabled={secret}>Inside</button></aside>"#,
        ),
        (
            true,
            r#"<aside anchor={at} popover={open}>{#if secret}<button>Inside</button>{/if}</aside>"#,
        ),
        (
            false,
            r#"<aside anchor={at} popover={open}><p>{secret}</p><button>Inside</button></aside>"#,
        ),
    ] {
        let src=source("state secret:bool=false;",view)
            .replace("actor main", "capability post mutation(text)->text;actor main")
            .replace("ref at:", "uses post;action send(){let result=await post(\"constant\");}ref at:")
            .replace("<button ref=", "<input type=\"checkbox\" input=\"secret\" bind:checked={secret}><button on:click={send()} ref=");
        let p = parser::parse(&src).unwrap();
        let mut policy = serde_json::to_value(policy()).unwrap();
        policy["actors"]["main"]["uses"] = json!(["post"]);
        policy["operations"] =
            json!({"post":{"kind":"mutation","input":"text","output":"text","binding":"post"}});
        policy["providers"] = json!({"post":{"transport":"json","path":"/demo-api/post"}});
        let policy = serde_json::from_value(policy).unwrap();
        let contract = flow_contract::contract(
            vec![
                flow_contract::input("s", "actor:main/secret"),
                flow_contract::argument("p", "post", json!([])),
            ],
            &[("anchor", "s", "p")],
        );
        if controlled {
            flow_contract::violated(&p, &policy, Profile::Uix1, &contract);
        } else {
            flow_contract::passed(&p, &policy, Profile::Uix1, &contract);
        }
    }
}

#[test]
fn anchor_rejection_fixtures_and_wrong_host_diagnostics() {
    for source in [
        include_str!("../fixtures/document-anchors/state.ifc"),
        include_str!("../fixtures/document-anchors/derive.ifc"),
        include_str!("../fixtures/document-anchors/function.ifc"),
        include_str!("../fixtures/document-anchors/action.ifc"),
        include_str!("../fixtures/document-anchors/record.ifc"),
        include_str!("../fixtures/document-anchors/list.ifc"),
        include_str!("../fixtures/document-anchors/wrong-host.ifc"),
    ] {
        assert_eq!(code(source), "TYPE");
    }
    let p = parser::parse(include_str!("../fixtures/document-anchors/wrong-host.ifc")).unwrap();
    let policy = policy();
    let diagnostic = check::check_profile(&p, &policy, Profile::Uix1)
        .err()
        .unwrap();
    assert!(diagnostic.message.contains("editor hosts support"));
}
