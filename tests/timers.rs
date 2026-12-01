#[path = "support/flow_contract.rs"]
mod flow_contract;
#[path = "support/timers.rs"]
mod timer_fixture;
use wodget::{
    ast::Type, compile, flow_contract::vocabulary::DependencyKind, parser, web::profile::Profile,
};

#[test]
fn timer_contract_is_structural_closed_and_capability_checked() {
    let p = timer_fixture::policy();
    compile(timer_fixture::SOURCE, &p).unwrap();
    let mut p = timer_fixture::policy();
    p.providers.get_mut("alarm").unwrap().configuration =
        Some(serde_json::json!({"arbitrary":true}));
    assert_eq!(
        compile(timer_fixture::SOURCE, &p).err().unwrap().code,
        "HOST_SCHEMA"
    );
    let mut p = timer_fixture::policy();
    p.records
        .get_mut("Tick")
        .unwrap()
        .insert("token".into(), Type::Text);
    assert_eq!(
        compile(
            &timer_fixture::SOURCE.replace("record Tick {}", "record Tick {token:text;}"),
            &p
        )
        .err()
        .unwrap()
        .code,
        "HOST_SCHEMA"
    );
    let mut p = timer_fixture::policy();
    p.actors.get_mut("main").unwrap().uses.clear();
    assert_eq!(
        compile(timer_fixture::SOURCE, &p).err().unwrap().code,
        "CAP_DENIED"
    );
}

#[test]
fn what_is_typed_into_the_token_reaches_the_alarm_argument() {
    let p = timer_fixture::policy();
    let source = timer_fixture::SOURCE.replace(
        "view{<button class=\"show\"",
        "view{<input type=\"text\" input=\"token\" bind:value={token}><button class=\"show\"",
    );
    assert_ne!(source, timer_fixture::SOURCE);
    compile(&source, &p).unwrap();
    let contract = flow_contract::contract(
        vec![
            flow_contract::input("token", "actor:main/token"),
            flow_contract::argument("deadline", "alarm", serde_json::json!([])),
        ],
        &[("the_token_is_not_given_to_the_alarm", "token", "deadline")],
    );
    let report = flow_contract::violated(
        &parser::parse(&source).unwrap(),
        &p,
        Profile::Legacy,
        &contract,
    );
    assert_eq!(report.rules[0].dependency, Some(DependencyKind::Value));
    // Counter-case: the input stays named and bound to `token`, and the alarm
    // is given a literal token.
    let fixed = source.replace("token:token}", "token:\"fixed\"}");
    assert_ne!(fixed, source);
    compile(&fixed, &p).unwrap();
    flow_contract::passed(
        &parser::parse(&fixed).unwrap(),
        &p,
        Profile::Legacy,
        &contract,
    );
}

#[test]
fn soft_delete_restore_preserves_data_and_rejects_old_edits() {
    use serde_json::json;
    let mut f = wodget::fixture::Fixture::default();
    let id = br#"{"id":"company-01"}"#;
    let before = f.call("/demo-api/get_company", id).unwrap();
    let timeline = f.call("/demo-api/company_timeline", id).unwrap();
    assert_eq!(
        f.call("/demo-api/delete_company", id).unwrap()["tag"],
        "Applied"
    );
    assert_eq!(f.call("/demo-api/get_company", id), Err(404));
    assert_eq!(f.call("/demo-api/company_timeline", id), Err(404));
    assert_eq!(
        f.call(
            "/demo-api/update_company",
            &serde_json::to_vec(&before).unwrap()
        ),
        Err(404)
    );
    let page = f
        .call(
            "/demo-api/list_companies",
            br#"{"search":"","sort":"name","offset":0,"icp":false}"#,
        )
        .unwrap();
    assert_eq!(page["total"], 11);
    assert_eq!(
        f.call("/demo-api/delete_company", id).unwrap()["tag"],
        "Conflict"
    );
    assert_eq!(
        f.call("/demo-api/restore_company", id).unwrap(),
        json!({"tag":"Applied","value":{"id":"company-01"}})
    );
    let after = f.call("/demo-api/get_company", id).unwrap();
    assert_eq!(after["name"], before["name"]);
    assert_eq!(after["version"], 3);
    assert_eq!(f.call("/demo-api/company_timeline", id).unwrap(), timeline);
    assert_eq!(
        f.call(
            "/demo-api/update_company",
            &serde_json::to_vec(&before).unwrap()
        ),
        Err(409)
    );
    assert_eq!(
        f.call("/demo-api/restore_company", id).unwrap()["tag"],
        "Conflict"
    );
    assert_eq!(
        f.call("/demo-api/delete_company", br#"{"id":"unknown"}"#)
            .unwrap()["tag"],
        "Missing"
    );
}
