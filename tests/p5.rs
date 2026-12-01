#[path = "support/flow_contract.rs"]
mod flow_contract;
use serde_json::json;
use wodget::{
    check::Policy,
    compile,
    flow_contract::{RuleStatus, analysis::Report, vocabulary::DependencyKind},
    parser, resources,
    web::profile::Profile,
};
const SOURCE: &str = include_str!("../examples/p5-company.wodget");
fn policy() -> Policy {
    serde_json::from_str(include_str!("../examples/p5-company-policy.json")).unwrap()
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
fn query_contracts_and_snapshot_exhaustiveness_are_checked() {
    compile(SOURCE, &policy()).unwrap();
    for (old, new) in [
        ("key:id;next:next", "key:missing;next:next"),
        ("max_instances:6", "max_instances:100"),
        ("max_pages:3", "max_pages:0"),
        ("bind read=companies_page", "bind wrong=companies_page"),
        (
            "requires read:query(Query)->Page",
            "requires read:query(Key)->Page",
        ),
        ("Cancelled=>\"Cancelled\";", ""),
        ("append companies;", "append notes;"),
        ("append board(stage);", "append board;"),
        (
            "input.search==search && input.stage==\"\"",
            "input.unknown==search",
        ),
        ("input.search==search && input.stage==\"\"", "input.search"),
    ] {
        assert_ne!(SOURCE.replace(old, new), SOURCE);
        assert!(
            compile(&SOURCE.replace(old, new), &policy()).is_err(),
            "{new}"
        );
    }
}
#[test]
fn cursor_merge_is_atomic_stable_and_bounded() {
    let before = vec![
        json!({"id":"a","label":"old"}),
        json!({"id":"b","label":"B"}),
    ];
    let page = vec![
        json!({"id":"a","label":"new"}),
        json!({"id":"c","label":"C"}),
    ];
    let after = resources::append_rows(&before, &page, "id", 3, 1000).unwrap();
    assert_eq!(after[0]["label"], "new");
    assert_eq!(after[1], before[1]);
    assert_eq!(after[2]["id"], "c");
    assert_eq!(
        resources::append_rows(&before, &[page[0].clone(), page[0].clone()], "id", 3, 1000),
        Err("PROTOCOL_ERROR")
    );
    assert_eq!(
        resources::append_rows(&before, &page, "id", 2, 1000),
        Err("RESOURCE_BUDGET")
    );
    assert_eq!(
        resources::append_rows(&before, &page, "id", 3, 1),
        Err("RESOURCE_BUDGET")
    );
    assert_eq!(before[0]["label"], "old");
}
#[test]
fn what_is_typed_reaches_the_queries_through_keys_and_an_invalidation_predicate() {
    let policy = policy();
    let source = SOURCE
        .replace(
            "placeholder=\"Search companies\" bind:value={search}",
            "placeholder=\"Search companies\" input=\"search\" bind:value={search}",
        )
        .replace(
            "<select aria-label=\"Sort companies\" bind:value={sorting}>",
            "<select aria-label=\"Sort companies\" input=\"sorting\" bind:value={sorting}>",
        );
    assert!(source.contains("input=\"search\"") && source.contains("input=\"sorting\""));
    compile(&source, &policy).unwrap();
    let contract = flow_contract::contract(
        vec![
            flow_contract::input("search", "actor:crm/search"),
            flow_contract::input("sorting", "actor:crm/sorting"),
            flow_contract::argument("companies", "companies_page", json!([])),
            flow_contract::argument("notes", "notes_page", json!([])),
            flow_contract::argument("row", "company_read", json!([])),
        ],
        &[
            ("search_is_not_a_company_key", "search", "companies"),
            ("sorting_is_not_a_company_key", "sorting", "companies"),
            ("search_does_not_reach_notes", "search", "notes"),
            ("search_does_not_reach_a_row", "search", "row"),
        ],
    );
    let found = report(&source, &policy, &contract);
    // Both controls are members of the key the companies query is sent with.
    assert_eq!(verdict(&found, "search_is_not_a_company_key"), VALUE);
    assert_eq!(verdict(&found, "sorting_is_not_a_company_key"), VALUE);
    // The notes query is keyed by the selected company, not the search text,
    // but the search text is read by the predicate that decides which
    // queries of its definition are invalidated.
    assert_eq!(verdict(&found, "search_does_not_reach_notes"), CONTROL);
    // A query of another definition is out of that predicate's reach.
    assert_eq!(verdict(&found, "search_does_not_reach_a_row"), PASSED);
    // Without the invalidation the search text does not reach the notes.
    let unreconciled = source.replace(
        "invalidate PageQuery where (input,result)=>input.search==search && input.stage==\"\";",
        "set refresh_key=refresh_key+1;",
    );
    assert_ne!(unreconciled, source);
    compile(&unreconciled, &policy).unwrap();
    let found = report(&unreconciled, &policy, &contract);
    assert_eq!(verdict(&found, "search_does_not_reach_notes"), PASSED);
    assert_eq!(verdict(&found, "search_is_not_a_company_key"), VALUE);
    let mut no_grant = self::policy();
    no_grant
        .actors
        .get_mut("crm")
        .unwrap()
        .uses
        .retain(|n| n != "companies_page");
    assert_eq!(compile(SOURCE, &no_grant).err().unwrap().code, "CAP_DENIED");
}
#[test]
fn exported_queries_bind_at_the_actor_and_keep_module_identity() {
    let sources=std::collections::BTreeMap::from([
        ("app.ifc".into(),r#"app "module query" {import {Echo as Renamed} from "./query.ifc";layout grid;capability echo query(text)->text;actor a {uses echo;resource x:text=use Renamed("hi"){bind read=echo;cache {entries:2;max_bytes:1000;stale_ms:1000;}};action again(){invalidate Renamed where (input,result)=>input=="hi";}view {<button on:click={again()}>Refresh</button><p>{value_or(x.data,"")}</p>}}}"#.into()),
        ("query.ifc".into(),r#"module {export querydef Echo(input:text)->text {requires read:query(text)->text;request read(input);}}"#.into())]);
    let p:Policy=serde_json::from_value(json!({"schema_version":3,"data":{},"capabilities":{},"actors":{"a":{"reads":[],"uses":["echo"]}},"operations":{"echo":{"kind":"query","input":"text","output":"text","binding":"echo"}},"providers":{"echo":{"transport":"json","path":"/demo-api/echo"}}})).unwrap();
    let linked = wodget::modules::link("app.ifc", &sources).unwrap();
    let out = linked.compile(&p, false).unwrap();
    assert!(out.files["app.js"].contains("invalidateQuery"));
    assert_eq!(linked.program.queries.len(), 1);
}

#[test]
fn family_key_schema_fits_its_entry_representation() {
    let source = r#"app "key bound" {layout grid;type BigKey=text {max_utf8_bytes:8192;};record Input {key:BigKey;}capability read query(Input)->text;actor a {uses read;state inputs:list<Input>=[{key:"small"}];resource family xs:text=read(inputs){family {key:key;max_instances:1;}};view {<p>{xs.pending}</p>}}}"#;
    let mut p:Policy=serde_json::from_value(json!({"schema_version":3,"data":{},"capabilities":{},"scalars":{"BigKey":{"kind":"text","max_utf8_bytes":8192}},"records":{"Input":{"key":{"record":"BigKey"}}},"actors":{"a":{"reads":[],"uses":["read"]}},"operations":{"read":{"kind":"query","input":{"record":"Input"},"output":"text","binding":"read"}},"providers":{"read":{"transport":"json","path":"/demo-api/read"}}})).unwrap();
    let error = compile(source, &p).err().unwrap();
    assert_eq!(error.code, "QUERY", "{error}");
    p.scalars.insert(
        "BigKey".into(),
        wodget::values::Scalar::Text {
            max_utf8_bytes: 4096,
            max_utf16_units: None,
        },
    );
    compile(&source.replace("8192", "4096"), &p).unwrap();
}
