#[path = "support/flow_contract.rs"]
mod flow_contract;
use serde_json::json;
use std::collections::BTreeMap;
use wodget::{
    check::Policy,
    compile,
    flow_contract::{RuleStatus, analysis::Report, vocabulary::DependencyKind},
    modules, parser,
    web::profile::Profile,
};
const SOURCE: &str = include_str!("../examples/p6-workspace.wodget");
fn policy() -> Policy {
    serde_json::from_str(include_str!("../examples/p6-workspace-policy.json")).unwrap()
}
/// The report of a compilation against `contract`, whether it was checked or
/// failed with `FLOW_CONTRACT_VIOLATION`.
fn report(source: &str, policy: &Policy, contract: &str) -> Report {
    match flow_contract::run(
        &parser::parse(source).unwrap(),
        policy,
        Profile::Legacy,
        contract,
    ) {
        Ok(report) => report,
        Err(failure) => {
            assert_eq!(
                failure.diagnostic.code, "FLOW_CONTRACT_VIOLATION",
                "{}",
                failure.diagnostic
            );
            *failure.report.expect("a violation carries the report")
        }
    }
}
fn verdict(report: &Report, rule: &str) -> (RuleStatus, Option<DependencyKind>) {
    let rule = report
        .rules
        .iter()
        .find(|item| item.id == rule)
        .unwrap_or_else(|| panic!("no rule {rule}"));
    (rule.status, rule.dependency)
}
const VALUE: (RuleStatus, Option<DependencyKind>) =
    (RuleStatus::Violated, Some(DependencyKind::Value));
const CONTROL: (RuleStatus, Option<DependencyKind>) =
    (RuleStatus::Violated, Some(DependencyKind::Control));
const PASSED: (RuleStatus, Option<DependencyKind>) = (RuleStatus::Passed, None);
#[test]
fn p6_behavior_specialization_retains_authority_and_unexposed_members() {
    let out = compile(SOURCE, &policy()).unwrap();
    let ast = &out.files["ast.json"];
    assert!(ast.contains("$behavior$primary$entry"));
    assert!(ast.contains("$behavior$secondary$entry"));
    compile(
        &SOURCE.replace(
            "expose change;",
            "action reset(){set message=\"\";} expose change;",
        ),
        &policy(),
    )
    .unwrap();
    for (from, to) in [
        ("bind read=people", "bind read=create"),
        ("bind write=create", "bind wrong=create"),
        ("output rows=company_rows", "output search=company_rows"),
        ("action find=find_company", "action hidden=find_company"),
        ("set search=value;", "set search=company_term;"),
        (
            "output rows:list<Row>=value_or(page.data",
            "output rows:list<Row>=value_or(preference.data",
        ),
        ("Picker(2)", "Picker(\"three\")"),
        (
            "lifetime view {bind write=create",
            "lifetime view {bind write=people",
        ),
        ("behavior-scope=\"secondary\"", "behavior-scope=\"missing\""),
        (
            "action change(value:text)",
            "action change(value:text) lifetime actor",
        ),
        (
            "route:navigate={Route::People()}",
            "route:create={Route::People()}",
        ),
    ] {
        assert_ne!(SOURCE.replace(from, to), SOURCE, "{from}");
        assert!(
            compile(&SOURCE.replace(from, to), &policy()).is_err(),
            "accepted {to}"
        );
    }
    let mut denied = policy();
    denied
        .actors
        .get_mut("crm")
        .unwrap()
        .uses
        .retain(|n| n != "people");
    assert_eq!(compile(SOURCE, &denied).err().unwrap().code, "CAP_DENIED");
}
#[test]
fn p6_what_is_typed_reaches_the_guard_and_gates_navigation() {
    let policy = policy();
    let typed = SOURCE.replace(
        "<input class=\"primary-name\" aria-label=\"Company name\"",
        "<input class=\"primary-name\" input=\"primary_name\" aria-label=\"Company name\"",
    );
    assert_ne!(typed, SOURCE);
    let contract = flow_contract::contract(
        vec![
            flow_contract::input("name", "actor:crm/primary_name"),
            flow_contract::argument("guard", "guard", json!(["dirty"])),
            flow_contract::argument("navigate", "navigate", json!([])),
            flow_contract::effect("route", "route_publish"),
            flow_contract::argument("create", "create", json!([])),
        ],
        &[
            ("name_to_guard", "name", "guard"),
            ("name_to_navigate", "name", "navigate"),
            ("name_to_route", "name", "route"),
            ("name_to_create", "name", "create"),
        ],
    );
    let verdicts = |changes: &[(&str, &str)]| {
        let mut source = typed.clone();
        for (from, to) in changes {
            let next = source.replace(from, to);
            assert_ne!(next, source, "{from}");
            source = next;
        }
        compile(&source, &policy).unwrap();
        let found = report(&source, &policy, &contract);
        [
            "name_to_guard",
            "name_to_navigate",
            "name_to_route",
            "name_to_create",
        ]
        .map(|rule| verdict(&found, rule))
    };
    const DIRTY: &str = "value={Guard {dirty:primary_dirty || secondary_dirty";
    const LINK: &str = "<a class=\"people-link\" route:navigate={Route::People()}>People</a>";
    // As written, the name is what a company is created with, it decides
    // whether the draft the guard is told about is dirty, and the guard
    // decides whether a navigation is published.
    //
    // The label check admitted this unedited program under strict enforcement
    // (record section 6.2): the behavior's `change(value:text private)` set the
    // public `edited` flag to the constant `true`, so the guard's `dirty`
    // depended on what was typed only through whether the input event
    // occurred, and the label check did not count that occurrence as private.
    // The contract analysis counts the occurrence as part of what is typed at
    // the input site, so the guard argument, the `navigate` argument and
    // `route_publish` are reported violated by control. This pins that report.
    assert_eq!(verdicts(&[]), [CONTROL, CONTROL, CONTROL, VALUE]);
    // A guard told nothing about the draft carries nothing of the name.
    assert_eq!(
        verdicts(&[(DIRTY, "value={Guard {dirty:false")]),
        [PASSED, PASSED, PASSED, VALUE]
    );
    // The guard is given a member computed from the name.
    assert_eq!(
        verdicts(&[(DIRTY, "value={Guard {dirty:primary_name!=\"\"")]),
        [VALUE, CONTROL, CONTROL, VALUE]
    );
    // With the guard told nothing, the name decides whether the link that
    // navigates exists.
    assert_eq!(
        verdicts(&[
            (DIRTY, "value={Guard {dirty:false"),
            (
                LINK,
                "{#if primary_name!=\"\"}<a class=\"people-link\" route:navigate={Route::People()}>People</a>{/if}",
            ),
        ]),
        [PASSED, CONTROL, CONTROL, VALUE]
    );
    // A guard told only about the view-scoped second draft carries nothing of
    // the name, until the name decides whether that draft exists.
    assert_eq!(
        verdicts(&[(DIRTY, "value={Guard {dirty:secondary_dirty")]),
        [PASSED, PASSED, PASSED, VALUE]
    );
    assert_eq!(
        verdicts(&[
            (DIRTY, "value={Guard {dirty:secondary_dirty"),
            (
                "route_key(current)==\"companies\"",
                "primary_name==\"typed\""
            ),
        ]),
        [CONTROL, CONTROL, CONTROL, VALUE]
    );
}
#[test]
fn p6_exported_behavior_has_lexical_module_scope() {
    let source=BTreeMap::from([
 ("app.ifc".into(),"app \"Modules\" {import {Counter} from \"./counter.ifc\";layout grid;actor a {use left=Counter(1) lifetime actor {output value=left_value;action increment=increment_left;}use right=Counter(10) lifetime actor {output value=right_value;action increment=increment_right;}view {<button on:click={increment_left()}>{left_value}</button><button on:click={increment_right()}>{right_value}</button>}}}".into()),
 ("counter.ifc".into(),"module {export behavior Counter(step:number) {state count:number=0;output value:number=count;expose increment;action increment(){set count=count+step;}}}".into())]);
    let p:Policy=serde_json::from_value(serde_json::json!({"schema_version":3,"data":{},"capabilities":{},"actors":{"a":{"reads":[],"uses":[]}}})).unwrap();
    let linked = modules::link("app.ifc", &source).unwrap();
    linked.compile(&p, false).unwrap();
    let mut bad = source.clone();
    bad.insert(
        "counter.ifc".into(),
        source["counter.ifc"].replace("count+step", "count+secret"),
    );
    let error = match modules::link("app.ifc", &bad) {
        Err(e) => e,
        Ok(_) => panic!("hidden capture accepted"),
    };
    assert!(error.message.contains("secret"));
    assert_eq!(error.source.as_deref(), Some("counter.ifc"));
}
#[test]
fn p6_browser_service_configuration_is_closed() {
    for (name, key, value) in [
        ("write_preference", "max_bytes", serde_json::json!(0)),
        ("website", "hosts", serde_json::json!(["*.example.com"])),
        ("shortcut", "ambient", serde_json::json!(true)),
    ] {
        let mut p = policy();
        p.providers
            .get_mut(name)
            .unwrap()
            .configuration
            .as_mut()
            .unwrap()[key] = value;
        assert!(compile(SOURCE, &p).is_err(), "{name}");
    }
}
#[test]
fn p6_same_library_binds_under_two_independent_actor_grants() {
    let sources=BTreeMap::from([
        ("app.ifc".into(),r#"app "Two actors" {import {Fetch, Empty} from "./fetch.ifc";layout grid;capability read_a query(Empty)->text;capability read_b query(Empty)->text;
        actor a {uses read_a;use fetch=Fetch(1) lifetime actor {bind read=read_a;output value=value;}view {<p>{value}</p>}}
        actor b {uses read_b;use fetch=Fetch(2) lifetime actor {bind read=read_b;output value=value;}view {<p>{value}</p>}}}"#.into()),
        ("fetch.ifc".into(),r#"module {export record Empty {} export behavior Fetch(optional:option<number>) {requires read:query(Empty)->text;resource result:text=read(Empty {});output value:text=value_or(result.data,text(value_or(optional,0)));}}"#.into())
    ]);
    let p:Policy=serde_json::from_value(serde_json::json!({"schema_version":3,"data":{},"capabilities":{},"records":{"M$fetch.ifc::Empty":{}},"actors":{"a":{"reads":[],"uses":["read_a"]},"b":{"reads":[],"uses":["read_b"]}},"operations":{"read_a":{"kind":"query","input":{"record":"M$fetch.ifc::Empty"},"output":"text","binding":"a"},"read_b":{"kind":"query","input":{"record":"M$fetch.ifc::Empty"},"output":"text","binding":"b"}},"providers":{"a":{"transport":"json","path":"/demo-api/a"},"b":{"transport":"json","path":"/demo-api/b"}}})).unwrap();
    modules::link("app.ifc", &sources)
        .unwrap()
        .compile(&p, false)
        .unwrap();
    let mut bad = sources.clone();
    bad.insert(
        "app.ifc".into(),
        sources["app.ifc"].replace("bind read=read_a", "bind read=read_b"),
    );
    assert!(modules::link("app.ifc", &bad).is_err());
    let mut denied = p;
    denied.actors.get_mut("a").unwrap().uses.clear();
    assert!(
        modules::link("app.ifc", &sources)
            .unwrap()
            .compile(&denied, false)
            .is_err()
    );
}
#[test]
fn p6_behavior_cannot_invalidate_ambient_query_definitions() {
    let source=SOURCE.replace("behavior Picker", "querydef Pages(input:Query)->Page {requires fetch:query(Query)->Page;request fetch(input);} behavior Picker")
 .replace("actor crm {", "behavior Ambient(){expose disturb;action disturb(){invalidate Pages where (input,result)=>true;}} actor crm {use ambient=Ambient() lifetime actor {action disturb=disturb;} resource caller:Page=use Pages(Query {search:\"\",stage:\"\",sort:\"asc\",cursor:null,limit:2}){bind fetch=companies;};");
    let error = compile(&source, &policy())
        .err()
        .expect("ambient query invalidation accepted");
    assert_eq!(error.code, "BEHAVIOR");
}
