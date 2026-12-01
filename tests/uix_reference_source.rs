//! Source admission and feature negotiation for actor-local references.
#[path = "support/uix.rs"]
#[allow(dead_code)]
mod fixture;
#[path = "support/flow_contract.rs"]
mod flow_contract;
#[path = "support/uix_references.rs"]
mod sample;
use std::collections::BTreeMap;
use wodget::{
    ast::{ExprKind, Type},
    check,
    language::formatter,
    modules, parser, types,
    values::references::Kind,
    web::profile::Profile,
};

fn source(body: &str) -> String {
    format!(
        "app \"References\" {{ layout workspace; actor main {{ {body} view {{<p>Local</p>}} }} }}"
    )
}
fn check_error(source: &str) -> String {
    check_error_with(source, &fixture::policy())
}

fn check_error_with(source: &str, policy: &check::Policy) -> String {
    check::check_profile(&parser::parse(source).unwrap(), policy, Profile::Uix1)
        .err()
        .unwrap()
        .code
}

fn admitted(source: &str) {
    let p = parser::parse(source).unwrap();
    let policy = fixture::policy();
    let checked = check::check_profile(&p, &policy, Profile::Uix1).unwrap();
    negotiated(&checked);
    assert_eq!(
        check::check_profile(&p, &policy, Profile::Legacy)
            .err()
            .unwrap()
            .code,
        "UIX_PROFILE"
    );
}

fn negotiated(checked: &check::Checked<'_>) {
    let output = wodget::web::emit(checked);
    let ir: serde_json::Value = serde_json::from_str(&output.files["ir.json"]).unwrap();
    assert_eq!(ir["schema_version"], 38);
    let features: wodget::web::profile::Features =
        serde_json::from_str(&output.files["features.json"]).unwrap();
    assert!(
        features
            .required_features
            .iter()
            .any(|f| f == "UIX-02.refs")
    );
    features.validate().unwrap();
}

#[test]
fn reference_syntax_is_explicit_and_formatting_preserves_kinds_keys_and_exports() {
    let source = r#"app "Refs" { layout workspace;
      component Field {
        prop selected:option<element_ref<option>> = null;
        ref entry:element_ref<text_input>;
        refs options:element_ref<option> keyed text;
        export ref entry;
        event changed?:element_ref<element>;
        slot item(target:element_ref<element>);
        action choose() { emit changed(options["😀"]); }
        state text:text="";
        action edit(value:text){set text=value;}
        view { <input ref={entry} value={text} on:input={edit(event.value)}><div ref={options["😀"]} role="option"></div> }
      }
      actor main {
        ref field:element_ref<text_input>;
        view {<Field ref:entry={field}></Field>}
      }
    }"#;
    let parsed = parser::parse(source).unwrap();
    assert_eq!(parsed.actors[0].references[0].kind, Kind::TextInput);
    let component = &parsed.components[0];
    assert_eq!(component.references[1].key, Some(Type::Text));
    assert!(component.exported_references.contains("entry"));
    assert_eq!(
        component.props[0].ty,
        Type::Option(Box::new(Type::ElementRef(Kind::Option)))
    );
    let formatted = formatter::format(source).unwrap();
    assert_eq!(formatter::format(&formatted).unwrap(), formatted);
    assert!(formatted.contains("element_ref<text_input>"));
    admitted(&formatted);
}

#[test]
fn invalid_reference_declaration_forms_are_rejected_during_parsing() {
    for bad in [
        "ref x:text;",
        "ref x:element_ref<unknown>;",
        "ref x:element_ref<text_input> = null;",
        "refs x:element_ref<option>;",
        "ref x:element_ref<option> keyed text;",
        "ref x:option<element_ref<element>>;",
        "ref x:element_ref<option|grid_cell>;",
    ] {
        assert!(parser::parse(&source(bad)).is_err(), "{bad}");
    }
    assert!(parser::parse(r#"app "Refs" { component Field {ref x:element_ref<element>; export ref x; export ref x; view {<p>Local</p>}} actor main {view {<Field></Field>}} }"#).is_err());
}

#[test]
fn declaration_collisions_exports_and_registry_key_types_are_checked() {
    for declarations in [
        "ref x:element_ref<element>; ref x:element_ref<element>;",
        "state x:text=\"\"; ref x:element_ref<element>;",
        "derive x:text=\"\"; ref x:element_ref<element>;",
        "action x(){} ref x:element_ref<element>;",
    ] {
        assert_eq!(check_error(&source(declarations)), "REFERENCE_NAME");
    }
    for key in ["bool", "list<text>", "option<text>"] {
        assert_eq!(
            check_error(&source(&format!(
                "refs options:element_ref<option> keyed {key};"
            ))),
            "REFERENCE_KEY"
        );
    }
    let component = |body: &str| {
        format!(
            r#"app "Refs"{{component Field{{{body}view{{<p>Local</p>}}}} actor main{{view{{<Field></Field>}}}}}}"#
        )
    };
    assert_eq!(
        check_error(&component("prop x:text; ref x:element_ref<element>;")),
        "REFERENCE_NAME"
    );
    assert_eq!(
        check_error(&component("export ref missing;")),
        "REFERENCE_EXPORT"
    );
    assert_eq!(
        check_error(&component(
            "refs x:element_ref<option> keyed text; export ref x;"
        )),
        "REFERENCE_EXPORT"
    );
}

#[test]
fn module_linking_preserves_local_reference_names_and_resolves_nominal_keys() {
    let files = BTreeMap::from([
        ("app.ifc".into(), r#"app "Refs" { layout workspace; import { Field } from "./ui.ifc"; actor main {ref parent:element_ref<text_input>;view {<Field ref:entry={parent}></Field>}} }"#.into()),
        ("ui.ifc".into(), r#"module {
          import { Key as RowKey } from "./types.ifc";
          export component Field {
            ref entry:element_ref<text_input>;
            refs rows:element_ref<option> keyed RowKey;
            export ref entry;
            state text:text="";
            action edit(value:text){set text=value;}
            view {<input ref={entry} value={text} on:input={edit(event.value)}>}
          }
        }"#.into()),
        ("types.ifc".into(), r#"module {export type Key = uuid;}"#.into()),
    ]);
    let linked = modules::link("app.ifc", &files).unwrap();
    let component = &linked.program.components[0];
    assert_eq!(component.references[0].name, "entry");
    assert_eq!(
        component.references[1].key,
        Some(Type::Record("M$types.ifc::Key".into()))
    );
    assert!(component.exported_references.contains("entry"));
    assert_eq!(component.references[0].span.line, 4);
    assert_eq!(component.references[0].span.file, Some(2));
    let mut policy = fixture::policy();
    policy.schema_version = 3;
    policy.scalars = linked.program.scalars.clone();
    let checked = linked.check_profile(&policy, Profile::Uix1).unwrap();
    negotiated(&checked);
}

#[test]
fn keyed_lookup_has_explicit_ast_and_bounded_postfix_depth() {
    let parsed = parser::parse(&source("derive selected:text = registry[row.id];")).unwrap();
    assert!(
        matches!(&parsed.actors[0].derived[0].value.kind, ExprKind::Index(base, key)
        if matches!(&base.kind, ExprKind::Name(n) if n=="registry") && matches!(&key.kind, ExprKind::Field(_, n) if n=="id"))
    );
    let nested = format!("derive selected:text = registry{};", "[\"key\"]".repeat(17));
    assert!(parser::parse(&source(&nested)).is_err());
    assert_eq!(
        check_error(&source("derive first:number=[1][0];")),
        "REFERENCE_LOOKUP"
    );
}

#[test]
fn reference_descriptors_are_closed_and_optional_weakening_never_downcasts() {
    let input = Type::ElementRef(Kind::TextInput);
    let focus = Type::ElementRef(Kind::Focusable);
    assert!(types::assignable(&input, &focus));
    assert!(!types::assignable(&focus, &input));
    assert!(types::assignable(
        &Type::Option(Box::new(input.clone())),
        &Type::Option(Box::new(focus.clone()))
    ));
    assert!(!types::assignable(
        &Type::Option(Box::new(input.clone())),
        &focus
    ));
    assert_eq!(
        serde_json::to_string(&input).unwrap(),
        r#"{"elementref":"text_input"}"#
    );
    assert!(serde_json::from_str::<Type>(r#"{"elementref":"arbitrary_node"}"#).is_err());
    admitted(&source("state target:option<element_ref<element>>=null;"));
}

#[test]
fn nested_reference_types_cannot_enter_shared_query_resource_or_editable_wire_schemas() {
    let declarations = r#"record Local {target:option<element_ref<element>>;} record Envelope {items:list<Local>;}"#;
    // An operation an actor uses is refused as unapproved (`CAP_AUTHORITY`)
    // before its schema is examined, so the capability case is checked with
    // a policy that approves `read` and grants it. The approval does not
    // make the reference-bearing result acceptable.
    let approved: check::Policy = serde_json::from_value(serde_json::json!({
        "schema_version": 3, "data": {}, "capabilities": {},
        "records": {
            "Envelope": {"items": {"list": {"record": "Local"}}},
            "Local": {"target": {"option": {"elementref": "element"}}}
        },
        "operations": {"read": {"kind": "query", "input": "text", "output": {"record": "Envelope"}, "binding": "api"}},
        "providers": {"api": {"transport": "json", "path": "/api/read"}},
        "actors": {"main": {"reads": [], "uses": ["read"]}}
    }))
    .unwrap();
    for (body, policy) in [
        (
            r#"data shared {value:option<Envelope>=null;} actor main {view{<p>Local</p>}}"#,
            fixture::policy(),
        ),
        (
            r#"querydef Read(input:Envelope)->text {requires fetch:query(Envelope)->text;request fetch(input);} actor main {view{<p>Local</p>}}"#,
            fixture::policy(),
        ),
        (
            r#"querydef Read(input:text)->Envelope {requires fetch:query(text)->Envelope;request fetch(input);} actor main {view{<p>Local</p>}}"#,
            fixture::policy(),
        ),
        (
            r#"capability read query(text)->Envelope; actor main {uses read;resource result:Envelope=read("key");view{<p>Local</p>}}"#,
            approved,
        ),
        (
            r#"actor main {state edit:option<patch<Envelope>>=null;view{<p>Local</p>}}"#,
            fixture::policy(),
        ),
    ] {
        let source = format!("app \"Local schemas\" {{{declarations}{body}}}");
        assert_eq!(
            check_error_with(&source, &policy),
            "REFERENCE_LOCAL_ONLY",
            "{source}"
        );
    }
    let local = format!(
        "app \"Local schemas\" {{layout workspace;{declarations} actor main {{state target:option<Envelope>=null;view{{<p>Local</p>}}}}}}"
    );
    admitted(&local);
}

#[test]
fn empty_relationships_still_require_reference_feature_negotiation() {
    for attribute in [
        "aria-controls={[]}",
        "aria-labelledby={[]}",
        "aria-describedby={[]}",
        "aria-activedescendant={null}",
        "focus-fallback={null}",
    ] {
        admitted(&format!(
            "app \"Relationships\" {{layout workspace;actor main {{view {{<div {attribute}></div>}}}}}}"
        ));
    }
}

fn local_service_program() -> wodget::ast::Program {
    parser::parse(r#"app "Local service boundary" { layout workspace;
      type FocusStatus=enum {values:["focused","not_mounted","not_focusable","blocked_by_modal"];};
      type ErrorCode=enum {values:["denied","unsupported","invalid_input","stale_owner","stale_handle","limit_exceeded","busy","io_failure","activation_required","unknown_completion"];};
      type Retry=enum {values:["never","explicit","reconcile"];};
      type Message=text {max_utf8_bytes:512;};
      record Problem {code:ErrorCode;retry:Retry;message:Message;}
      record Input {target:element_ref<focusable>;prevent_scroll:bool;}
      union Reply {Ok(FocusStatus);Error(Problem);}
      record Nested {items:option<list<Input>>;}
      capability move_focus mutation(Input)->Reply;
      actor main {view {<p>Local</p>}}
    }"#).unwrap()
}

fn service_policy(p: &wodget::ast::Program, binding: wodget::providers::Binding) -> check::Policy {
    let mut policy = fixture::policy();
    policy.schema_version = 3;
    policy.scalars = p.scalars.clone();
    policy.records = p
        .records
        .iter()
        .map(|r| {
            (
                r.name.clone(),
                r.fields
                    .iter()
                    .map(|f| (f.name.clone(), f.ty.clone()))
                    .collect(),
            )
        })
        .collect();
    policy.unions = p
        .unions
        .iter()
        .map(|u| (u.name.clone(), u.variants.iter().cloned().collect()))
        .collect();
    let op = &p.operations[0];
    policy.operations.insert(
        op.name.clone(),
        check::OperationPolicy {
            invalidates: vec![],
            kind: op.kind,
            input: op.input.clone(),
            output: op.output.clone(),
            binding: "browser-local".into(),
        },
    );
    policy.providers.insert("browser-local".into(), binding);
    policy
}

fn focus_binding() -> wodget::providers::Binding {
    wodget::providers::Binding {
        transport: wodget::providers::Transport::Host,
        adapter: Some("focus".into()),
        path: String::new(),
        configuration: None,
    }
}

fn service_error(p: &wodget::ast::Program, policy: &check::Policy) -> String {
    check::check_profile(p, policy, Profile::Uix1)
        .err()
        .unwrap()
        .code
}

#[test]
fn reference_operation_inputs_require_a_registered_local_port_not_just_a_host_binding() {
    use wodget::{ast::OperationKind, providers::Transport};
    let p = local_service_program();
    let policy = service_policy(&p, focus_binding());
    let checked = check::check_profile(&p, &policy, Profile::Uix1).unwrap();
    negotiated(&checked);
    for input in [Type::Record("Input".into()), Type::Record("Nested".into())] {
        let mut p = p.clone();
        p.operations[0].input = input;
        for transport in [Transport::Json, Transport::Ndjson, Transport::Wire] {
            let mut binding = focus_binding();
            binding.transport = transport;
            assert_eq!(
                service_error(&p, &service_policy(&p, binding)),
                "REFERENCE_LOCAL_ONLY"
            );
        }
        for adapter in [
            "preference_write",
            "history_push",
            "external_open",
            "canvas_points",
            "unknown",
        ] {
            let mut binding = focus_binding();
            binding.adapter = Some(adapter.into());
            assert_eq!(
                service_error(&p, &service_policy(&p, binding)),
                "REFERENCE_LOCAL_ONLY",
                "{adapter}"
            );
        }
        for kind in [
            OperationKind::Query,
            OperationKind::Stream,
            OperationKind::View,
        ] {
            let mut p = p.clone();
            p.operations[0].kind = kind;
            assert_eq!(
                service_error(&p, &service_policy(&p, focus_binding())),
                "REFERENCE_LOCAL_ONLY"
            );
        }
        let mut binding = focus_binding();
        binding.path = "/wire".into();
        assert_eq!(
            service_error(&p, &service_policy(&p, binding)),
            "REFERENCE_LOCAL_ONLY"
        );
        let mut binding = focus_binding();
        binding.configuration = Some(serde_json::json!({"selector":"body"}));
        assert_eq!(
            service_error(&p, &service_policy(&p, binding)),
            "REFERENCE_LOCAL_ONLY"
        );
    }
}

#[test]
fn local_input_eligibility_does_not_allow_reference_results_or_forged_policy_signatures() {
    let p = local_service_program();
    for output in [
        Type::Record("Nested".into()),
        Type::Option(Box::new(Type::ElementRef(Kind::Element))),
    ] {
        let mut p = p.clone();
        p.operations[0].output = output;
        assert_eq!(
            service_error(&p, &service_policy(&p, focus_binding())),
            "REFERENCE_LOCAL_ONLY"
        );
    }
    let mut policy = service_policy(&p, focus_binding());
    policy.operations.get_mut("move_focus").unwrap().input = Type::Text;
    assert_eq!(service_error(&p, &policy), "CAP_AUTHORITY");
    let mut policy = service_policy(&p, focus_binding());
    policy
        .operations
        .get_mut("move_focus")
        .unwrap()
        .invalidates
        .push(wodget::ast::Invalidation {
            queries: vec!["unapproved".into()],
            when: None,
        });
    assert_eq!(service_error(&p, &policy), "CAP_AUTHORITY");
    let mut policy = service_policy(&p, focus_binding());
    policy.operations.clear();
    assert_eq!(service_error(&p, &policy), "CAP_AUTHORITY");
    let mut policy = service_policy(&p, focus_binding());
    policy.providers.clear();
    assert_eq!(service_error(&p, &policy), "PROVIDER_BINDING");
}

#[test]
fn interaction_tokens_cannot_carry_local_references() {
    for (source_type, target_type) in [("Nested", "text"), ("text", "Nested")] {
        let source = format!(
            r#"app "Interaction boundary" {{
          record Nested {{items:option<list<element_ref<element>>>;}}
          actor main {{interaction transfer {{source {source_type};target {target_type};placement container;drop dropped;}}
          action dropped(){{}} view {{<p>Local</p>}}}}
        }}"#
        );
        assert_eq!(check_error(&source), "REFERENCE_LOCAL_ONLY");
    }
}

#[test]
fn compiled_reference_sample_uses_negotiated_local_focus_and_composition() {
    let out = sample::compile();
    let features: wodget::web::profile::Features =
        serde_json::from_str(&out.files["features.json"]).unwrap();
    assert_eq!(
        features.required_features,
        [
            "UIX-01.core",
            "UIX-02.refs",
            "UIX-05.defaults",
            "UIX-05.outputs",
            "UIX-05.slots",
            "UIX-14.v1"
        ]
    );
    for source in sample::sources().values() {
        let formatted = formatter::format(source).unwrap();
        assert_eq!(formatter::format(&formatted).unwrap(), formatted);
    }
    let static_out = sample::compile_static();
    assert_eq!(
        out.files["features.json"],
        static_out.files["features.json"]
    );
    assert!(!static_out.files["index.html"].contains("unsafe-eval"));
}

/// F1 await into an operation, converted: the label veto on a registered focus
/// request made only for some values of actor state is stated as a contract
/// from the control that edits that state to the focus capability's argument.
#[test]
fn registered_focus_contract_forbids_a_typed_choice_deciding_the_focus_request() {
    use wodget::flow_contract::RuleStatus;
    const REQUEST: &str = "await move_focus(Input{target:target,prevent_scroll:true});";
    let program = |body: &str| {
        let mut p = local_service_program();
        p.actors = parser::parse(&format!(
            r#"app "Flow" {{actor main {{uses move_focus;
          ref target:element_ref<focusable>;
          state chosen:bool=true;
          action go(){{{body}}}
          view{{<input type="checkbox" input="choice_box" bind:checked={{chosen}}><button on:click={{go()}}>Go</button><p>Unattached reference</p>}}
        }}}}"#
        ))
        .unwrap()
        .actors;
        p
    };
    let p = program(&format!("if(chosen){{{REQUEST}}}"));
    let mut policy = service_policy(&p, focus_binding());
    policy
        .actors
        .get_mut("main")
        .unwrap()
        .uses
        .push("move_focus".into());
    negotiated(&check::check_profile(&p, &policy, Profile::Uix1).unwrap());
    let contract = flow_contract::contract(
        vec![
            flow_contract::input("choice", "actor:main/choice_box"),
            flow_contract::argument("focus", "move_focus", serde_json::json!([])),
        ],
        &[("r1", "choice", "focus")],
    );
    let report = flow_contract::violated(&p, &policy, Profile::Uix1, &contract);
    assert_eq!(flow_contract::status(&report, "r1"), RuleStatus::Violated);
    assert_eq!(
        report.rules[0].dependency,
        Some(wodget::flow_contract::vocabulary::DependencyKind::Control)
    );
    // Counter-case: the same rule on a program that differs only in that the
    // request is made whatever the choice is.
    let p = program(REQUEST);
    negotiated(&check::check_profile(&p, &policy, Profile::Uix1).unwrap());
    let report = flow_contract::passed(&p, &policy, Profile::Uix1, &contract);
    assert_eq!(flow_contract::status(&report, "r1"), RuleStatus::Passed);
}
