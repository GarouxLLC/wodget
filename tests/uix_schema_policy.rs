use std::collections::BTreeMap;
use wodget::{
    check,
    language::{modules, schema_policy},
    parser,
    web::profile::Profile,
};

fn policy() -> check::Policy {
    serde_json::from_value(serde_json::json!({"schema_version":3,"data":{},"capabilities":{},
        "actors":{"main":{"reads":[],"uses":["send"]}},
        "records":{"Packet<number>":{"value":"number"}},
        "operations":{"send":{"kind":"mutation","input":{"record":"Packet<number>"},"output":"number","binding":"local"}},
        "providers":{"local":{"transport":"json","path":"/demo-api/local"}}
    })).unwrap()
}

const SOURCE: &str = r#"app "Schema review"{layout workspace;
record Packet<T:Wire>{value:T;} capability send mutation(Packet<number>)->number;
actor main{uses send;action submit(){let reply=await send(Packet<number>{value:1});}view{<button on:click={submit()}>Send</button>}}}"#;

#[test]
fn source_nominal_schemas_normalize_without_generating_grants() {
    let source = parser::parse(SOURCE).unwrap();
    let report = schema_policy::inspect(&source).unwrap();
    assert_eq!(
        report.records["Packet<number>"]["value"],
        wodget::ast::Type::Number
    );
    assert!(report.aliases["Packet<number>"].starts_with("G$"));
    let json = serde_json::to_value(&report).unwrap();
    for forbidden in ["actors", "capabilities", "operations", "providers"] {
        assert!(json.get(forbidden).is_none());
    }
    let approved = policy();
    check::check_profile(&source, &approved, Profile::Uix1).unwrap();
    let mut denied = policy();
    denied.actors.get_mut("main").unwrap().uses.clear();
    assert!(check::check_profile(&source, &denied, Profile::Uix1).is_err());
    let mut denied = policy();
    denied
        .records
        .get_mut("Packet<number>")
        .unwrap()
        .insert("value".into(), wodget::ast::Type::Text);
    assert_eq!(
        check::check_profile(&source, &denied, Profile::Uix1)
            .err()
            .unwrap()
            .code,
        "SCHEMA_AUTHORITY"
    );
    let mut denied = policy();
    denied.records.clear();
    assert_eq!(
        check::check_profile(&source, &denied, Profile::Uix1)
            .err()
            .unwrap()
            .code,
        "SCHEMA_AUTHORITY"
    );
    let mut denied = policy();
    denied.providers.clear();
    assert!(check::check_profile(&source, &denied, Profile::Uix1).is_err());
}

#[test]
fn import_aliases_converge_and_same_shape_nominals_remain_distinct() {
    let sources = BTreeMap::from([
        (
            "app.ifc".into(),
            SOURCE
                .replace(
                    "record Packet<T:Wire>{value:T;}",
                    "import {Packet as Packet, Packet as Alias, Other} from \"./schemas.ifc\";",
                )
                .replace(
                    "capability send",
                    "record Holder{first:Alias<number>;second:Other<number>;}capability send",
                ),
        ),
        (
            "schemas.ifc".into(),
            "module{export record Packet<T:Wire>{value:T;}export record Other<T:Wire>{value:T;}}"
                .into(),
        ),
    ]);
    let linked = modules::link("app.ifc", &sources).unwrap();
    let report = schema_policy::inspect(&linked.program).unwrap();
    assert_eq!(report.specialization[0].instances, 2);
    assert!(!report.aliases.contains_key("Alias<number>"));
    assert_ne!(
        report.aliases["schemas.ifc::Packet<number>"],
        report.aliases["schemas.ifc::Other<number>"]
    );
    let qualified_policy = || {
        serde_json::from_str::<check::Policy>(
            &serde_json::to_string(&policy())
                .unwrap()
                .replace("Packet<number>", "schemas.ifc::Packet<number>"),
        )
        .unwrap()
    };
    let approved = qualified_policy();
    linked.check_profile(&approved, Profile::Uix1).unwrap();
    let mut wrong = qualified_policy();
    wrong.operations.get_mut("send").unwrap().input =
        wodget::ast::Type::Record("schemas.ifc::Other<number>".into());
    assert!(linked.check_profile(&wrong, Profile::Uix1).is_err());
    let mut duplicate = qualified_policy();
    duplicate.records.insert(
        report.aliases["schemas.ifc::Packet<number>"].clone(),
        duplicate.records["schemas.ifc::Packet<number>"].clone(),
    );
    assert!(
        linked.check_profile(&policy(), Profile::Uix1).is_err(),
        "unqualified import aliases cannot grant approval"
    );
    let mut moved = sources.clone();
    let module = moved.remove("schemas.ifc").unwrap();
    moved.insert("moved.ifc".into(), module);
    let app = moved.get_mut("app.ifc").unwrap();
    *app = app.replace("./schemas.ifc", "./moved.ifc");
    assert!(
        modules::link("app.ifc", &moved)
            .unwrap()
            .check_profile(&approved, Profile::Uix1)
            .is_err(),
        "relocation cannot silently retarget operator approval"
    );
    assert_eq!(
        linked
            .check_profile(&duplicate, Profile::Uix1)
            .err()
            .unwrap()
            .code,
        "SCHEMA_AUTHORITY"
    );
}

#[test]
fn nested_applications_and_structured_policy_types_are_exact() {
    let source = parser::parse(
        &SOURCE
            .replace("Packet<number>", "Packet<list<number>>")
            .replace("value:1", "value:[1]"),
    )
    .unwrap();
    let mut approved = policy();
    approved.records.clear();
    approved.records.insert(
        "Packet<list<number>>".into(),
        BTreeMap::from([(
            "value".into(),
            wodget::ast::Type::List(Box::new(wodget::ast::Type::Number)),
        )]),
    );
    approved.operations.get_mut("send").unwrap().input = serde_json::from_value(
        serde_json::json!({"application":{"name":"Packet","arguments":[{"list":"number"}]}}),
    )
    .unwrap();
    check::check_profile(&source, &approved, Profile::Uix1).unwrap();
    approved.operations.get_mut("send").unwrap().input = serde_json::from_value(
        serde_json::json!({"application":{"name":"Packet","arguments":[{"list":"text"}]}}),
    )
    .unwrap();
    assert!(check::check_profile(&source, &approved, Profile::Uix1).is_err());
}

#[test]
fn source_aliases_preserve_actor_local_host_signature_admission() {
    let sources = BTreeMap::from([
        ("app.wodget".into(), r#"app "Focus aliases"{import {FocusInput,FocusReply} from "./focus.wodget";layout workspace;
        capability focus_input mutation(FocusInput)->FocusReply;
        actor main{uses focus_input;ref target:element_ref<focusable>;action move(){let result=await focus_input(FocusInput{target:target,prevent_scroll:true});}view{<button ref={target} on:click={move()}>Focus</button>}}}"#.into()),
        ("focus.wodget".into(), include_str!("../libraries/ui/focus.wodget").into()),
    ]);
    let linked = modules::link("app.wodget", &sources).unwrap();
    let mut raw: serde_json::Value = serde_json::from_str(
        &include_str!("../examples/ui-tabs/policy.json").replace("M$libraries/ui/", ""),
    )
    .unwrap();
    raw["operations"]["focus_input"]["input"] =
        serde_json::json!({"record":"focus.wodget::FocusInput"});
    raw["operations"]["focus_input"]["output"] =
        serde_json::json!({"record":"focus.wodget::FocusReply"});
    let approved: check::Policy = serde_json::from_value(raw).unwrap();
    linked.check_profile(&approved, Profile::Uix1).unwrap();
}

#[test]
fn policy_normalization_rejects_deep_input_before_copying_it() {
    let source = parser::parse(SOURCE).unwrap();
    let mut denied = policy();
    let mut ty = wodget::ast::Type::Number;
    for _ in 0..65 {
        ty = wodget::ast::Type::List(Box::new(ty));
    }
    denied.operations.get_mut("send").unwrap().input = ty;
    let error = check::check_profile(&source, &denied, Profile::Uix1)
        .err()
        .unwrap();
    assert_eq!(error.code, "SCHEMA_AUTHORITY");
    assert!(error.message.contains("depth 64"));
}
