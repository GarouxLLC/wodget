#[path = "support/flow_contract.rs"]
mod flow_contract;
use serde_json::{Value, json};
use std::path::Path;
use wodget::{
    check::{self, Policy},
    providers::board_fixture::Store,
    source_files,
};
fn policy() -> Policy {
    serde_json::from_str(include_str!("../examples/crm-board/policy.json")).unwrap()
}
#[test]
fn p8_stage_board_checks_grants_and_has_no_ordering_contract() {
    let linked = source_files::load(Path::new("examples/crm-board/app.wodget"), None).unwrap();
    let p = policy();
    let checked = check::check(&linked.program, &p).unwrap();
    let out = wodget::web::emit(&checked);
    let ir: Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
    assert_eq!(ir["schema_version"], 38);
    assert!(
        linked.program.actors[0].resources[0]
            .options
            .cursor
            .as_ref()
            .unwrap()
            .revision
            .is_none()
    );
    assert_eq!(p.operations.len(), 3);
    let mut denied = policy();
    denied
        .actors
        .get_mut("board")
        .unwrap()
        .uses
        .retain(|n| n != "move");
    assert_eq!(
        check::check(&linked.program, &denied).err().unwrap().code,
        "CAP_DENIED"
    );
    let mut bad = linked.program.clone();
    bad.actors[0].resources[0]
        .options
        .cursor
        .as_mut()
        .unwrap()
        .revision = Some("items".into());
    assert!(check::check(&bad, &p).is_err());
}
#[test]
fn p8_a_listed_card_reaches_the_move_argument() {
    use wodget::{flow_contract::vocabulary::DependencyKind, web::profile::Profile};
    let linked = source_files::load(Path::new("examples/crm-board/app.wodget"), None).unwrap();
    let report = flow_contract::violated(
        &linked.program,
        &policy(),
        Profile::Legacy,
        &flow_contract::contract(
            vec![
                flow_contract::result("listed", "page", json!([])),
                flow_contract::argument("moved", "move", json!([])),
            ],
            &[("a_listed_card_is_not_moved", "listed", "moved")],
        ),
    );
    assert_eq!(report.rules[0].dependency, Some(DependencyKind::Value));
    // Counter-case on the same unedited program and the same sink: a different
    // source, the result of `label`, is not reported as reaching the `move`
    // argument. This tells the two sources apart; it is not the same source
    // with its use removed.
    flow_contract::passed(
        &linked.program,
        &policy(),
        Profile::Legacy,
        &flow_contract::contract(
            vec![
                flow_contract::result("labelled", "label", json!([])),
                flow_contract::argument("moved", "move", json!([])),
            ],
            &[("a_label_is_not_moved", "labelled", "moved")],
        ),
    );
}
fn query(stage: &str) -> Value {
    json!({"stage":stage,"name":null,"cursor":null,"page_size":2,"sort":"name_asc"})
}
fn page(s: &mut Store, stage: &str) -> Value {
    s.call("/demo-api/p8_page", query(stage)).unwrap()
}
fn mv(s: &mut Store, id: &Value, to: &str) -> Value {
    s.call("/demo-api/p8_move", json!({"id":id,"changes":{"stage":to}}))
        .unwrap()
}
#[test]
fn p8_stage_patch_preserves_fields_and_later_writes_can_win() {
    let mut s = Store::default();
    let card = page(&mut s, "new")["items"][0].clone();
    let id = &card["id"];
    assert_eq!(mv(&mut s, id, "screening")["tag"], "Saved");
    let mut expected = card.clone();
    expected["stage"] = json!("screening");
    assert_eq!(
        s.call("/demo-api/p8_get", json!({"id":id})).unwrap(),
        expected
    );
    assert_eq!(mv(&mut s, id, "meeting")["tag"], "Saved");
    assert_eq!(
        s.call("/demo-api/p8_get", json!({"id":id})).unwrap()["stage"],
        "meeting"
    );
    assert_eq!(
        s.call(
            "/demo-api/p8_move",
            json!({"id":id,"changes":{"stage":"invalid"}})
        ),
        Err(400)
    );
    assert_eq!(
        s.call("/demo-api/p8_get", json!({"id":id})).unwrap()["stage"],
        "meeting"
    );
    s.call("/demo-api/p8_delete", json!({"id":id})).unwrap();
    assert_eq!(mv(&mut s, id, "lost")["tag"], "Missing");
}
#[test]
fn p8_list_uses_existing_sort_and_ordinary_cursors() {
    let mut s = Store::default();
    let first = page(&mut s, "new");
    assert_eq!(first["has_more"], true);
    let mut q = query("new");
    q["cursor"] = first["next_cursor"].clone();
    let next = s.call("/demo-api/p8_page", q).unwrap();
    assert_eq!(next["items"].as_array().unwrap().len(), 1);
    let id = &first["items"][0]["id"];
    mv(&mut s, id, "screening");
    let fresh = page(&mut s, "new");
    assert!(
        fresh["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| &r["id"] != id)
    );
    assert_eq!(page(&mut s, "screening")["items"][0]["id"], *id);
    assert_eq!(s.call("/demo-api/p8_place", json!({"id":id})), Err(404));
    assert_eq!(
        s.call(
            "/demo-api/p8_move",
            json!({"id":id,"changes":{"stage":"new"},"revision":"1"})
        ),
        Err(400)
    );
}
