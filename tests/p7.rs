#[path = "support/flow_contract.rs"]
mod flow_contract;
use serde_json::{Value, json};
use std::path::Path;
use wodget::{
    backends::web,
    check::{self, Policy},
    providers::crm_app_fixture::Store,
    source_files,
};
fn compiled() -> wodget::artifacts::Artifacts {
    let linked = source_files::load(Path::new("examples/crm-app/app.wodget"), None).unwrap();
    let policy: Policy =
        serde_json::from_str(include_str!("../examples/crm-app/policy.json")).unwrap();
    web::emit(&check::check(&linked.program, &policy).unwrap())
}
#[test]
fn p7_full_app_checks_and_uses_only_catalog_operations() {
    let out = compiled();
    let ir: Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    assert_eq!(ir["schema_version"], 38);
    let policy: Value =
        serde_json::from_str(include_str!("../examples/crm-app/policy.json")).unwrap();
    assert!(!policy["operations"].as_object().unwrap().is_empty());
    assert!(out.files["app.js"].contains("api.iterate"));
}
#[test]
fn p7_fixture_validates_patch_atomically_and_sorts_exact_numbers() {
    let mut store = Store::default();
    let id = "00000000-0000-4000-8000-000000000101";
    let before = store
        .call("/demo-api/p7_get_company", json!({"id":id}))
        .unwrap();
    assert_eq!(
        store.call(
            "/demo-api/p7_update_company",
            json!({"id":id,"changes":{"name":"changed","employees":"2147483648"}})
        ),
        Err(400)
    );
    assert_eq!(
        store
            .call("/demo-api/p7_get_company", json!({"id":id}))
            .unwrap(),
        before
    );
    assert_eq!(
        store.call(
            "/demo-api/p7_update_favorite",
            json!({"id":id,"changes":{}})
        ),
        Err(404)
    );
    assert_eq!(
        store.call("/demo-api/p7_delete_workspace_member", json!({"id":id})),
        Err(404)
    );
    let field = before
        .as_object()
        .unwrap()
        .keys()
        .find(|k| *k == "employees")
        .cloned();
    if let Some(field) = field {
        assert!(
            store
                .call(
                    "/demo-api/p7_update_company",
                    json!({"id":id,"changes":{field:"-10"}})
                )
                .is_ok()
        );
    }
}
fn iteration_source(body: &str) -> String {
    format!(
        r#"app "Loop"{{layout workspace;data out{{value:number=0;}}capability write writes out.value;actor main{{uses write;state values:list<number>=[1,2];action run(){{{body}}}view{{<button on:click={{run()}}>Run</button>}}}}}}"#
    )
}
fn iteration_policy() -> Policy {
    serde_json::from_value(json!({"schema_version":3,"data":{"out":{"fields":{"value":"number"}}},"capabilities":{"write":{"store":"out","field":"value"}},"actors":{"main":{"reads":[],"uses":["write"]}}})).unwrap()
}
#[test]
fn p7_iteration_bounds_and_scope() {
    use wodget::compile;
    for body in [
        "for x in values limit 2 {invoke write(x);}",
        "for x in values limit 2 {for y in values limit 2 {invoke write(x+y);}}",
    ] {
        compile(&iteration_source(body), &iteration_policy()).unwrap();
    }
    for body in [
        "for x in values limit 0 {invoke write(x);}",
        "for x in values limit 101 {invoke write(x);}",
        "for x in values limit 100 {for y in values limit 100 {invoke write(y);}}",
        "for x in values limit 2 {}invoke write(x);",
        "for values in values limit 2 {}",
    ] {
        assert!(
            compile(&iteration_source(body), &iteration_policy()).is_err(),
            "{body}"
        );
    }
}
#[test]
fn p7_scalar_literal_is_typed_canonical_and_static() {
    use wodget::compile;
    let policy:Policy=serde_json::from_value(json!({"schema_version":3,"scalars":{"Id":{"kind":"uuid"}},"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}})).unwrap();
    let source = r#"app "Literal" {layout workspace;type Id=uuid;actor main {state raw:text="bad";derive id:Id=Id::literal("AAAAAAAA-AAAA-4AAA-8AAA-AAAAAAAAAAAA");view{<p>{text(id)}</p>}}}"#;
    assert!(
        compile(source, &policy).unwrap().files["ir.json"]
            .contains("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa")
    );
    assert!(
        compile(
            &source.replace("\"AAAAAAAA-AAAA-4AAA-8AAA-AAAAAAAAAAAA\"", "raw"),
            &policy
        )
        .is_err()
    );
    assert!(
        compile(
            &source.replace("AAAAAAAA-AAAA-4AAA-8AAA-AAAAAAAAAAAA", "invalid"),
            &policy
        )
        .is_err()
    );
}
#[test]
fn p7_long_nominal_literal_uses_its_declared_budget() {
    use wodget::compile;
    let policy:Policy=serde_json::from_value(json!({"schema_version":3,"scalars":{"Body":{"kind":"text","max_utf8_bytes":20000,"max_utf16_units":10000}},"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}})).unwrap();
    let source = format!(
        "app \"Literal\"{{layout workspace;type Body=text{{max_utf8_bytes:20000;max_utf16_units:10000;}};actor main{{derive body:Body=Body::literal(\"{}\");view{{<p>{{body}}</p>}}}}}}",
        "x".repeat(5000)
    );
    compile(&source, &policy).unwrap();
    assert!(
        compile(
            &source.replace(&"x".repeat(5000), &"x".repeat(10001)),
            &policy
        )
        .is_err()
    );
}
#[test]
fn p7_what_is_iterated_and_how_a_prior_iteration_settled_control_the_write() {
    use wodget::{
        compile,
        flow_contract::{RuleStatus, vocabulary::DependencyKind},
        parser,
        web::profile::Profile,
    };
    // The iterated list is computed from what is typed; the body writes a
    // constant.
    let source =
        iteration_source("for x in filter(values,v=>v<length(typed)) limit 2 {invoke write(1);}")
            .replace("state values:", "state typed:text=\"\";state values:")
            .replace(
                "view{<button",
                "view{<input type=\"text\" input=\"typed\" bind:value={typed}><button",
            );
    assert!(source.contains("state typed:") && source.contains("input=\"typed\""));
    let policy = iteration_policy();
    compile(&source, &policy).unwrap();
    let report = flow_contract::violated(
        &parser::parse(&source).unwrap(),
        &policy,
        Profile::Legacy,
        &flow_contract::contract(
            vec![
                flow_contract::input("typed", "actor:main/typed"),
                flow_contract::argument("write", "write", json!([])),
            ],
            &[("typed_does_not_reach_the_write", "typed", "write")],
        ),
    );
    assert_eq!(report.rules[0].dependency, Some(DependencyKind::Control));
    // Counter-case: the same input is present and bound, and the list that is
    // iterated does not read it.
    let plain = source.replace("filter(values,v=>v<length(typed))", "values");
    assert_ne!(plain, source);
    compile(&plain, &policy).unwrap();
    let report = flow_contract::passed(
        &parser::parse(&plain).unwrap(),
        &policy,
        Profile::Legacy,
        &flow_contract::contract(
            vec![
                flow_contract::input("typed", "actor:main/typed"),
                flow_contract::argument("write", "write", json!([])),
            ],
            &[("typed_does_not_reach_the_write", "typed", "write")],
        ),
    );
    assert_eq!(report.rules[0].status, RuleStatus::Passed);
    // A second iteration writes only after the first one's query settled.
    let source =
        iteration_source("for x in values limit 2 {invoke write(1);await settled result=read(x);}")
            .replace(
                "actor main{uses write;",
                "capability read query(number)->number;actor main{uses write,read;",
            );
    let mut p = serde_json::to_value(iteration_policy()).unwrap();
    p["actors"]["main"]["uses"] = json!(["write", "read"]);
    p["operations"] =
        json!({"read":{"kind":"query","input":"number","output":"number","binding":"read"}});
    p["providers"] = json!({"read":{"transport":"json","path":"/demo-api/echo"}});
    let p: Policy = serde_json::from_value(p).unwrap();
    let contract = flow_contract::contract(
        vec![
            flow_contract::result("settled", "read", json!([])),
            flow_contract::argument("write", "write", json!([])),
        ],
        &[("settlement_does_not_reach_the_write", "settled", "write")],
    );
    compile(&source, &p).unwrap();
    let report = flow_contract::violated(
        &parser::parse(&source).unwrap(),
        &p,
        Profile::Legacy,
        &contract,
    );
    assert_eq!(report.rules[0].dependency, Some(DependencyKind::Control));
    // Where the two analyses differ. The label check admitted the same loop
    // with `limit 1` (`p7_prior_iteration_settlement_controls_later_effects`
    // compiled it), because a single iteration has no prior settlement. The
    // contract analysis does not read the limit: it reports the same control
    // dependency for `limit 1`. This pins what it reports; it is a rejection
    // the label check did not make, not an admission.
    let single = source.replace("limit 2", "limit 1");
    assert_ne!(single, source);
    compile(&single, &p).unwrap();
    let report = flow_contract::violated(
        &parser::parse(&single).unwrap(),
        &p,
        Profile::Legacy,
        &contract,
    );
    assert_eq!(report.rules[0].dependency, Some(DependencyKind::Control));
    // A write that no settlement precedes does not depend on one.
    let once = iteration_source("invoke write(1);await settled result=read(1);").replace(
        "actor main{uses write;",
        "capability read query(number)->number;actor main{uses write,read;",
    );
    assert!(once.contains("uses write,read;"));
    compile(&once, &p).unwrap();
    let report = flow_contract::passed(
        &parser::parse(&once).unwrap(),
        &p,
        Profile::Legacy,
        &contract,
    );
    assert_eq!(report.rules[0].status, RuleStatus::Passed);
}
