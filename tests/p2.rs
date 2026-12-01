#[path = "support/p2.rs"]
mod fixture;
#[path = "support/flow_contract.rs"]
mod flow_contract;
use serde_json::json;
use wodget::{
    ast::{Type, Value},
    compile,
    flow_contract::vocabulary::DependencyKind,
    parser,
    values::{patches, wire},
    web::profile::Profile,
};
fn patch_type() -> Type {
    Type::Patch(Box::new(Type::Record("CompanyEdit".into())))
}
#[test]
fn p2_presence_and_exact_wire_values() {
    let p = parser::parse(fixture::SOURCE).unwrap();
    for raw in [
        r#"{}"#,
        r#"{"name":"Updated"}"#,
        r#"{"domain_name":null}"#,
        r#"{"annual_recurring_revenue":"9999999999999999.99"}"#,
    ] {
        let value = wire::decode(&p, &patch_type(), raw).unwrap();
        assert_eq!(wire::encode(&p, &patch_type(), &value).unwrap(), raw);
    }
    for raw in [
        r#"{"id":"x"}"#,
        r#"{"name":null}"#,
        r#"{"domain_name":2}"#,
        r#"{"name":"a","name":"b"}"#,
        r#"{"annual_recurring_revenue":1.5}"#,
        r#"{"annual_recurring_revenue":"1e3"}"#,
    ] {
        assert!(wire::decode(&p, &patch_type(), raw).is_err(), "{raw}");
    }
    let before: Value = serde_json::from_value(
        json!({"name":"A","domain_name":"old","annual_recurring_revenue":"9999999999999999.99"}),
    )
    .unwrap();
    let after: Value = serde_json::from_value(
        json!({"name":"A","domain_name":null,"annual_recurring_revenue":"9999999999999999.99"}),
    )
    .unwrap();
    let delta = patches::changes(&p, &Type::Record("CompanyEdit".into()), &before, &after).unwrap();
    assert_eq!(
        wire::encode(&p, &patch_type(), &delta).unwrap(),
        r#"{"domain_name":null}"#
    );
    assert_eq!(
        serde_json::to_value(
            patches::changes(&p, &Type::Record("CompanyEdit".into()), &before, &before).unwrap()
        )
        .unwrap(),
        json!({})
    );
}
#[test]
fn p2_fixture_merges_disjoint_edits_and_returns_only_receipt() {
    let mut store = wodget::providers::wire_fixture::Store::default();
    let path = "/api/companies/00000000-0000-4000-8000-000000000001";
    let before: serde_json::Value = serde_json::from_str(&store.get(path, "").unwrap()).unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(
            &store.patch(path, br#"{"name":"Alice"}"#).unwrap()
        )
        .unwrap(),
        json!({"id":before["id"]})
    );
    store
        .patch(path, br#"{"domain_name":"bob.example"}"#)
        .unwrap();
    let current: serde_json::Value = serde_json::from_str(&store.get(path, "").unwrap()).unwrap();
    assert_eq!(current["name"], "Alice");
    assert_eq!(current["domain_name"], "bob.example");
    assert_eq!(
        current["annual_recurring_revenue"],
        before["annual_recurring_revenue"]
    );
    assert_eq!(current["created_by"], before["created_by"]);
    store.patch(path, br#"{"domain_name":null}"#).unwrap();
    assert_eq!(store.patch(path, b"{}"), Err(400));
    assert_eq!(store.patch(path, br#"{"id":"bad"}"#), Err(400));
}
#[test]
fn p2_checker_preserves_patch_types_and_exhaustive_outcomes() {
    let out = compile(fixture::SOURCE, &fixture::policy()).unwrap();
    assert!(out.files["ir.json"].contains("\"settled\": true"));
    assert!(out.files["app.js"].contains("api.settled"));
    for (from, to) in [
        ("changes(baseline,draft)", "patch CompanyEdit {name: null}"),
        (
            "changes(baseline,draft)",
            "patch CompanyEdit {id: company_id}",
        ),
        (
            "changes(baseline,draft)",
            "patch CompanyEdit {name: \"a\",name: \"b\"}",
        ),
        ("Cancelled=>{set message=\"Read cancelled.\";}", ""),
        (
            "Cancelled=>{set message=\"Read cancelled.\";}",
            "Cancelled(v)=>{set message=\"Read cancelled.\";}",
        ),
        ("patch<CompanyEdit>", "patch<Money>"),
    ] {
        assert!(fixture::SOURCE.contains(from));
        assert!(
            compile(&fixture::SOURCE.replace(from, to), &fixture::policy()).is_err(),
            "accepted {to}"
        );
    }
    let good = fixture::SOURCE.replace("changes(baseline,draft)", "patch CompanyEdit {}");
    compile(&good, &fixture::policy()).unwrap();
}
#[test]
fn p2_wire_plans_are_closed_and_effect_evidence_is_admitted() {
    for mutate in [0, 1, 2, 3, 4, 5, 6] {
        let mut p = fixture::policy();
        let c = p
            .providers
            .get_mut("update_company")
            .unwrap()
            .configuration
            .as_mut()
            .unwrap();
        match mutate {
            0 => c["body"]["field"] = json!("id"),
            1 => c["responses"][0]["effect"] = json!("not_applied"),
            2 => c["responses"][1]["status"] = json!(408),
            3 => c["responses"][0]["variant"] = json!("Missing"),
            4 => c["responses"][0]["body"] = json!("empty"),
            5 => c["unexpected"] = json!(true),
            _ => c["schema_version"] = json!(1),
        };
        let error = compile(fixture::SOURCE, &p).err().unwrap();
        assert_eq!(error.code, "WIRE_BINDING", "{error}");
    }
}
#[test]
fn p2_outcome_evidence_table_is_conservative() {
    use wodget::execution::outcome::{Disposition::*, classify};
    for mutation in [false, true] {
        for dispatched in [false, true] {
            for refused in [false, true] {
                for cancelled in [false, true] {
                    let actual = classify(mutation, dispatched, refused, cancelled);
                    if mutation && dispatched && !refused {
                        assert_eq!(actual, Unknown);
                    } else if cancelled && !refused {
                        assert_eq!(actual, Cancelled);
                    } else {
                        assert_eq!(actual, Failed);
                    }
                }
            }
        }
    }
}
#[test]
fn p2_nested_values_are_replaced_and_work_is_bounded() {
    let p=parser::parse(r#"app "nested" {layout workspace;record Child {a:number;b:number;}record Edit {child:Child;items:list<number>;}actor main {view {<p>Test</p>}}}"#).unwrap();
    let a: Value = serde_json::from_value(json!({"child":{"a":1,"b":2},"items":[1,2]})).unwrap();
    let b: Value = serde_json::from_value(json!({"child":{"a":3,"b":2},"items":[2,1]})).unwrap();
    let delta = patches::changes(&p, &Type::Record("Edit".into()), &a, &b).unwrap();
    assert_eq!(
        serde_json::to_value(delta).unwrap(),
        serde_json::to_value(&b).unwrap()
    );
    let mut huge = b;
    let Value::Object(fields) = &mut huge else {
        unreachable!()
    };
    fields.insert("items".into(), Value::List(vec![Value::Number(1.); 1001]));
    assert!(patches::changes(&p, &Type::Record("Edit".into()), &a, &huge).is_err());
}
#[test]
fn p2_modules_and_components_preserve_wrappers_and_match_scope() {
    let app = r#"app "modules" {layout workspace;import {Edit,Status,edited} from "./lib.ifc";actor main {state source:Edit={name:"A"};state result:outcome<patch<Edit>>={tag:"Returned",value:{name:"B"}};derive value:patch<Edit>=edited(source);view {<Status result={result}></Status><p>{patch_empty(value)}</p>}}}"#;
    let library = r#"module {export record Edit {name:text;}export fn edited(v:Edit)->patch<Edit>=patch Edit {name:v.name};export component Status {prop result:outcome<patch<Edit>>;state label:text="";action show(){match(result){Returned(p)=>{set label=if patch_empty(p) then "empty" else "patch";}Failed(problem)=>{set label=text(problem.code);}Unknown(receipt)=>{set label=receipt.id;}Cancelled=>{set label="cancelled";}}}view {<button on:click={show()}>{label}</button>}}}"#;
    let sources = std::collections::BTreeMap::from([
        ("app.ifc".into(), app.into()),
        ("lib.ifc".into(), library.into()),
    ]);
    let linked = wodget::modules::link("app.ifc", &sources).unwrap();
    let p=serde_json::from_value(json!({"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}})).unwrap();
    let out = linked.compile(&p, false).unwrap();
    assert!(out.files["app.js"].contains("patchEmpty"));
}
fn flow_source(action: &str) -> (String, wodget::check::Policy) {
    let source = format!(
        r#"app "flow" {{layout workspace;record Edit {{name:text;}}record Empty {{}}data board {{text:text="";}}capability publish writes board.text;capability remote mutation(Empty)->text;actor main {{uses publish,remote;state secret:bool=true;state original:Edit={{name:"A"}};state draft:Edit={{name:"B"}};action target {{invoke publish("sent");}}action run {{{action}}}view {{<input type="checkbox" input="gate" bind:checked={{secret}}><input type="text" input="name" bind:value={{draft.name}}><button on:click={{run()}}>Run</button>}}}}}}"#
    );
    let p=serde_json::from_value(json!({"schema_version":3,"data":{"board":{"fields":{"text":"text"}}},"capabilities":{"publish":{"store":"board","field":"text"}},"records":{"Empty":{}},"operations":{"remote":{"kind":"mutation","input":{"record":"Empty"},"output":"text","binding":"remote"}},"providers":{"remote":{"transport":"json","path":"/demo-api/remote"}},"actors":{"main":{"reads":[],"uses":["publish","remote"]}}})).unwrap();
    (source, p)
}
#[test]
fn p2_presence_outcomes_and_gated_waits_control_what_is_published() {
    // Each row: an action the rule rejects, the same action with the
    // dependency removed (the source stays declared and bound in the view), and
    // the source of the rule.
    for (action, counter, origin) in [
        // Whether a typed name differs from the original.
        (
            r#"if (!patch_empty(changes(original,draft))){invoke publish("changed");}"#,
            r#"invoke publish("changed");"#,
            flow_contract::input("origin", "actor:main/name"),
        ),
        // How a call settled. The counter-case publishes before the call.
        (
            r#"await settled result=remote(Empty {});match (result){Returned(value)=>{invoke publish("ok");}Failed(problem)=>{}Unknown(receipt)=>{}Cancelled=>{}}"#,
            r#"invoke publish("ok");await settled result=remote(Empty {});"#,
            flow_contract::result("origin", "remote", json!([])),
        ),
        // Whether a wait precedes the publication.
        (
            r#"if (secret){await settled result=remote(Empty {});}invoke publish("continued");"#,
            r#"await settled result=remote(Empty {});invoke publish("continued");"#,
            flow_contract::input("origin", "actor:main/gate"),
        ),
        // Whether the publishing action is cancelled.
        (
            r#"if (secret){cancel action target;}"#,
            r#"cancel action target;"#,
            flow_contract::input("origin", "actor:main/gate"),
        ),
    ] {
        let text = flow_contract::contract(
            vec![
                origin,
                flow_contract::argument("published", "publish", json!([])),
            ],
            &[("origin_does_not_control_publishing", "origin", "published")],
        );
        let (s, p) = flow_source(action);
        compile(&s, &p).unwrap();
        let report =
            flow_contract::violated(&parser::parse(&s).unwrap(), &p, Profile::Legacy, &text);
        assert_eq!(
            report.rules[0].dependency,
            Some(DependencyKind::Control),
            "{action}"
        );
        let (s, p) = flow_source(counter);
        compile(&s, &p).unwrap();
        flow_contract::passed(&parser::parse(&s).unwrap(), &p, Profile::Legacy, &text);
    }
}
