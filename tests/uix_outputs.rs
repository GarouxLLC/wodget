#[path = "support/uix.rs"]
#[allow(dead_code)]
mod fixture;
#[path = "support/uix_flow_rules.rs"]
mod flow_rules;
use wodget::{
    Diagnostic,
    artifacts::Artifacts,
    check,
    flow_contract::vocabulary::DependencyKind,
    parser,
    web::{self, profile::Profile},
};

fn compile(source: &str) -> Result<Artifacts, Diagnostic> {
    let program = parser::parse(source)?;
    Ok(web::emit(&check::check_profile(
        &program,
        &fixture::policy(),
        Profile::Uix1,
    )?))
}
fn app(component: &str, call: &str) -> String {
    format!(
        r#"app "Outputs"{{layout workspace;{component} actor main{{state value:number=0;action receive(v:number){{set value=v;}}view{{{call}<p>{{value}}</p>}}}}}}"#
    )
}
#[test]
fn optional_outputs_and_emission_are_typed_profile_gated_and_versioned() {
    let source = include_str!("../examples/uix-outputs.wodget");
    let out = compile(source).unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&out.files["ir.json"]).unwrap()["schema_version"],
        38
    );
    let features: web::profile::Features =
        serde_json::from_str(&out.files["features.json"]).unwrap();
    features.validate().unwrap();
    assert_eq!(
        features.required_features,
        vec!["UIX-01.core", "UIX-05.outputs", "UIX-14.v1"]
    );
    assert_eq!(
        check::check_profile(
            &parser::parse(source).unwrap(),
            &fixture::policy(),
            web::profile::Profile::Legacy,
        )
        .err()
        .unwrap()
        .code,
        "UIX_PROFILE"
    );
    let formatted = wodget::language::formatter::format(source).unwrap();
    compile(&formatted).unwrap();
    let component = r#"component Field{event changed?:option<number>;action send(){emit changed(1);}view{<button on:click={send()}>Send</button>}}"#;
    compile(&app(component, "<Field></Field>")).unwrap();
    compile(&app(
        component,
        "<Field on:changed={receive(value_or(event,0))}></Field>",
    ))
    .unwrap();
    compile(&app(
        &component.replace("on:click={send()}", "on:click={changed(1)}"),
        "<Field></Field>",
    ))
    .unwrap();
    for bad in [
        component.replace("changed?:", "changed:"),
        component.replace("emit changed(1)", "emit missing(1)"),
        component.replace("emit changed(1)", "emit changed(true)"),
    ] {
        assert!(compile(&app(&bad, "<Field></Field>")).is_err(), "{bad}");
    }
    assert!(
        compile(&app(
            &component.replace("emit changed(1)", "emit changed(true)"),
            "<p>unused</p>"
        ))
        .is_err()
    );
    assert!(compile(&app("", "<p>none</p>").replace("set value=v;", "emit receive(v);")).is_err());
}

#[test]
fn source_ast_cannot_forge_internal_output_bindings() {
    use wodget::ast::{Expr, ExprKind, Span, Statement, Type, Value};
    let mut program = parser::parse(&app("", "<p>test</p>")).unwrap();
    let value = Expr {
        type_arguments: Vec::new(),
        origins: vec![],
        kind: ExprKind::Literal(Value::Number(1.0)),
        span: Span::default(),
    };
    program.actors[0].actions[0].body = vec![Statement::Deliver {
        span: Default::default(),
        target: Some("receive".into()),
        ty: Type::Number,
        argument: value.clone(),
        arguments: vec![value],
    }];
    assert_eq!(
        check::check_profile(&program, &fixture::policy(), Profile::Uix1)
            .err()
            .unwrap()
            .code,
        "UIX_OUTPUT"
    );
}

#[test]
fn a_named_input_violates_a_rule_through_a_queued_emission() {
    let policy = flow_rules::publish_policy("number");
    let contract = flow_rules::site_to_argument("actor:main/amount", "publish");
    let source = |body: &str, button: &str, handler: &str| {
        format!(
            r#"app "Flow"{{layout workspace;data out{{value:number=0;}}capability publish writes out.value;component Child{{prop secret:number;event changed:number;action send(){{{body}}}view{{{button}}}}}actor main{{uses publish;state secret:number=1;action send(v:number){{{handler}}}view{{<input type="number" aria-label="Amount" input="amount" bind:value={{secret}}><Child secret={{secret}} on:changed={{send(event)}}></Child>}}}}}}"#
        )
    };
    let send = "<button on:click={send()}>Send</button>";
    for (body, button, handler, kind) in [
        (
            "emit changed(secret);",
            send,
            "invoke publish(v);",
            DependencyKind::Value,
        ),
        (
            "for item in [secret] limit 1 {emit changed(item);}",
            send,
            "invoke publish(v);",
            DependencyKind::Value,
        ),
        (
            "if(secret > 0){emit changed(1);}",
            send,
            "invoke publish(1);",
            DependencyKind::Control,
        ),
        (
            "for item in filter([1,2],n=>n<secret) limit 2 {emit changed(1);}",
            send,
            "invoke publish(1);",
            DependencyKind::Control,
        ),
        (
            "emit changed(1);",
            "<button disabled={secret > 0} on:click={send()}>Send</button>",
            "invoke publish(1);",
            DependencyKind::Control,
        ),
    ] {
        flow_rules::violates(
            &source(body, button, handler),
            &policy,
            Profile::Uix1,
            &contract,
            kind,
        );
    }
    // A constant payload, a payload the handler does not send, and a loop over
    // a list of one element: no dependency is reported. The label analysis
    // rejected the second and third shapes as `FLOW_DENIED`. This records the
    // reports; it does not say the shapes have no flow.
    for (body, handler) in [
        ("emit changed(1);", "invoke publish(v);"),
        ("emit changed(secret);", "invoke publish(1);"),
        (
            "for item in [secret] limit 1 {emit changed(1);}",
            "invoke publish(1);",
        ),
    ] {
        flow_rules::passes(
            &source(body, send, handler),
            &policy,
            Profile::Uix1,
            &contract,
        );
    }
}

// A queued emission is dropped when a later statement of its action stores a
// rejected value, when a later render fails, or when a handler argument is
// rejected. The label analysis rejected all three shapes as `FLOW_DENIED`.
// The analysis follows none of the three (limits 25 and 26 of
// docs/flow-contract-analysis.md), so the rule is reported as passed for each
// shape. This records the reports; it does not say the shapes have no flow.
#[test]
fn a_queued_emission_before_a_rejected_value_or_a_render_fault_is_reported_as_passed() {
    let policy = flow_rules::publish_policy("number");
    let contract = flow_rules::site_to_argument("actor:main/gate", "publish");
    for (tail, view) in [
        ("if(secret){set n=1/0;}", "<p>safe</p>"),
        (
            "",
            "<meter min={0} max={if secret then 0 else 10} value={1}></meter>",
        ),
        (
            "",
            "<button on:click={ignore(1 / if secret then 0 else 1)}>Capture</button>",
        ),
    ] {
        let source=r#"app "Commit controls"{layout workspace;data out{value:number=0;}capability publish writes out.value;component Child{prop secret:bool;event changed:number;state n:number=0;action send(){emit changed(1);@TAIL@}view{<button on:click={send()}>Send</button>}}actor main{uses publish;state secret:bool=true;action ignore(v:number){} action send(v:number){invoke publish(v);}view{<input type="checkbox" aria-label="Gate" input="gate" bind:checked={secret}><Child secret={secret} on:changed={send(event)}></Child>@VIEW@}}}"#.replace("@TAIL@",tail).replace("@VIEW@",view);
        let source = if tail.is_empty() {
            source
                .replace("prop secret:bool;", "")
                .replace(" secret={secret}", "")
        } else {
            source
        };
        flow_rules::passes(&source, &policy, Profile::Uix1, &contract);
    }
}

#[test]
fn repeated_output_bindings_are_budgeted_before_specialization_copying() {
    let source = |instances| {
        format!(
            r#"app "Budget"{{layout workspace;component Child{{event changed:number;action send(){{{}}}view{{<button on:click={{send()}}>Send</button>}}}}actor main{{action receive(v:text){{}}view{{{}}}}}}}"#,
            "emit changed(1);".repeat(100),
            format!(
                r#"<Child on:changed={{receive("{}")}}></Child>"#,
                "x".repeat(4000)
            )
            .repeat(instances)
        )
    };
    // The former 50,000-unit rejection is now useful admitted headroom.
    compile(&source(20)).unwrap();
    // A larger repeated binding still exhausts the bounded pre-copy allowance.
    assert_eq!(compile(&source(100)).err().unwrap().code, "UIX_OUTPUT");
}

#[test]
fn module_outputs_forward_to_local_handlers_and_missing_optional_outputs() {
    use std::collections::BTreeMap;
    let library = r#"module {export component Inner{event changed:number;action send(){emit changed(1);}view{<button on:click={send()}>Send</button>}} export component Outer{event changed?:number;state n:number=0;action forward(v:number){set n=v;emit changed(v);}view{<Inner on:changed={forward(event)}></Inner><p>{n}</p>}}}"#;
    let app = r#"app "Forwarding"{import {Outer} from "./lib.ifc";layout workspace;actor main{view{<Outer></Outer>}}}"#;
    for library in [
        library.to_owned(),
        library
            .replace("<button ", "<span ")
            .replace("</button>", "</span>"),
    ] {
        let files = BTreeMap::from([("app.ifc".into(), app.into()), ("lib.ifc".into(), library)]);
        wodget::modules::link("app.ifc", &files)
            .unwrap()
            .check_profile(&fixture::policy(), Profile::Uix1)
            .unwrap();
    }
}
