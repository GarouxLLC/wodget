use serde_json::{Value, json};
use wodget::{check::Policy, compile, fixture::Fixture};

fn call(f: &mut Fixture, name: &str, value: Value) -> Result<Value, u16> {
    f.call(
        &format!("/demo-api/{name}"),
        &serde_json::to_vec(&value).unwrap(),
    )
}
fn filter() -> Value {
    json!({"search":"","company_id":null,"point_of_contact_id":null,"owner_id":null,"amount_min":null,"amount_max":null,"date_min":null,"date_max":null})
}
fn stage(name: &str) -> Value {
    json!({"tag":name,"value":null})
}

#[test]
fn ordered_placement_checks_revision_and_anchor_before_mutating() {
    let mut f = Fixture::default();
    let query = json!({"filter":filter(),"limits":{"new":25,"screening":25,"meeting":25,"proposal":25,"customer":25,"lost":25}});
    let move_card = json!({"id":"opportunity-01","expected":stage("New"),"to":stage("Screening"),"before":"opportunity-32","order_revision":1});
    let applied = call(&mut f, "move_opportunity", move_card.clone()).unwrap();
    assert_eq!(applied["value"]["revision"], 2);
    let board = call(&mut f, "opportunity_board", query.clone()).unwrap();
    let ids = |b: &Value| {
        b["columns"][1]["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["id"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        ids(&board),
        ["opportunity-31", "opportunity-01", "opportunity-32"]
    );
    assert_eq!(
        call(&mut f, "move_opportunity", move_card.clone()).unwrap()["tag"],
        "Conflict"
    );
    for anchor in ["opportunity-01", "missing", "opportunity-02"] {
        let mut invalid = move_card.clone();
        invalid["expected"] = stage("Screening");
        invalid["order_revision"] = json!(2);
        invalid["before"] = json!(anchor);
        assert_eq!(
            call(&mut f, "move_opportunity", invalid).unwrap()["tag"],
            "Conflict"
        );
        assert_eq!(
            call(&mut f, "opportunity_board", query.clone()).unwrap(),
            board
        );
    }
    let mut reorder = move_card;
    reorder["expected"] = stage("Screening");
    reorder["before"] = json!("opportunity-31");
    reorder["order_revision"] = json!(2);
    assert_eq!(
        call(&mut f, "move_opportunity", reorder.clone()).unwrap()["tag"],
        "Applied"
    );
    assert_eq!(
        ids(&call(&mut f, "opportunity_board", query.clone()).unwrap()),
        ["opportunity-01", "opportunity-31", "opportunity-32"]
    );
    reorder["before"] = Value::Null;
    reorder["order_revision"] = json!(3);
    call(&mut f, "move_opportunity", reorder).unwrap();
    assert_eq!(
        ids(&call(&mut f, "opportunity_board", query).unwrap()),
        ["opportunity-31", "opportunity-32", "opportunity-01"]
    );
}

#[test]
fn opportunity_board_keeps_exact_money_and_bounded_independent_columns() {
    let mut f = Fixture::default();
    let mut query = json!({"filter":filter(),"limits":{"new":25,"screening":25,"meeting":25,"proposal":25,"customer":25,"lost":25}});
    let board = call(&mut f, "opportunity_board", query.clone()).unwrap();
    assert_eq!(board["columns"].as_array().unwrap().len(), 6);
    let new = &board["columns"][0];
    assert_eq!(new["total"], 30);
    assert_eq!(new["items"].as_array().unwrap().len(), 25);
    assert_eq!(new["more"], true);
    // Sum all 30 rows, including an amount whose cents cannot survive a JS Number.
    let expected: i128 = (0..30)
        .filter(|i| *i == 29 || i % 7 != 1)
        .map(|i| {
            if i == 29 {
                900719925474099199
            } else {
                (i + 1) * 125000 + 1
            }
        })
        .sum();
    assert_eq!(
        new["amount"],
        format!("{}.{:02}", expected / 100, expected % 100)
    );
    query["limits"]["new"] = json!(50);
    let expanded = call(&mut f, "opportunity_board", query.clone()).unwrap();
    assert_eq!(
        expanded["columns"][0]["items"].as_array().unwrap().len(),
        30
    );
    assert_eq!(expanded["columns"][1], board["columns"][1]);
    query["limits"]["new"] = json!(151);
    assert_eq!(call(&mut f, "opportunity_board", query), Err(422));
    let mut q = json!({"filter":filter(),"stage":null,"sort":"name","offset":0});
    let first = call(&mut f, "list_opportunities", q.clone()).unwrap();
    assert_eq!(first["total"], 40);
    assert_eq!(first["next"], 25);
    q["offset"] = json!(25);
    assert_eq!(
        call(&mut f, "list_opportunities", q.clone()).unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        15
    );
    q["offset"] = json!(0);
    q["filter"]["amount_min"] = json!("9007199254740991.98");
    let exact = call(&mut f, "list_opportunities", q.clone()).unwrap();
    assert_eq!(exact["total"], 1);
    assert_eq!(exact["items"][0]["amount"], "9007199254740991.99");
    q["filter"]["amount_max"] = json!("9007199254740991.98");
    assert_eq!(call(&mut f, "list_opportunities", q).unwrap()["total"], 0);
}

#[test]
fn opportunity_edits_moves_and_restore_reject_stale_writes() {
    let mut f = Fixture::default();
    let id = json!({"id":"opportunity-01"});
    let old = call(&mut f, "get_opportunity", id.clone()).unwrap();
    let timeline = call(&mut f, "opportunity_timeline", id.clone()).unwrap();
    let movement = json!({"id":"opportunity-01","expected":stage("New"),"to":stage("Proposal"),"before":null,"order_revision":1});
    let moved = call(&mut f, "move_opportunity", movement.clone()).unwrap();
    assert_eq!(moved["tag"], "Applied");
    assert_eq!(moved["value"]["row"]["version"], 2);
    assert_eq!(
        call(&mut f, "move_opportunity", movement).unwrap()["tag"],
        "Conflict"
    );
    assert_eq!(call(&mut f, "update_opportunity", old), Err(409));
    let mut edited = moved["value"]["row"].clone();
    edited["amount"] = json!("-0.01");
    edited["owner_id"] = Value::Null;
    let saved = call(&mut f, "update_opportunity", edited.clone()).unwrap();
    assert_eq!(saved["version"], 3);
    assert_eq!(saved["amount"], "-0.01");
    assert_eq!(
        call(&mut f, "delete_opportunity", id.clone()).unwrap()["tag"],
        "Applied"
    );
    assert_eq!(call(&mut f, "get_opportunity", id.clone()), Err(404));
    assert_eq!(call(&mut f, "update_opportunity", saved.clone()), Err(404));
    assert_eq!(
        call(&mut f, "restore_opportunity", id.clone()).unwrap()["tag"],
        "Applied"
    );
    let restored = call(&mut f, "get_opportunity", id.clone()).unwrap();
    assert_eq!(restored["version"], 5);
    assert_eq!(restored["amount"], "-0.01");
    assert_eq!(restored["owner_id"], Value::Null);
    assert_eq!(call(&mut f, "opportunity_timeline", id), Ok(timeline));
    assert_eq!(call(&mut f, "update_opportunity", saved), Err(409));
}

#[test]
fn opportunity_input_validates_decimal_calendar_and_references() {
    let mut f = Fixture::default();
    let input = json!({"name":"Synthetic deal","amount":"9007199254740991.99","close_date":"2028-02-29","stage":stage("Meeting"),"company_id":"company-01","point_of_contact_id":"person-01","owner_id":"member-01"});
    let created = call(&mut f, "create_opportunity", input.clone()).unwrap();
    assert_eq!(created["amount"], input["amount"]);
    for (field, value) in [
        ("amount", "1e3"),
        ("amount", "01.00"),
        ("amount", "1.001"),
        ("amount", "10000000000000000.00"),
        ("close_date", "2027-02-29"),
        ("close_date", "2026-04-31"),
        ("company_id", "missing"),
        ("point_of_contact_id", "missing"),
        ("owner_id", "missing"),
        ("name", " "),
    ] {
        let mut bad = input.clone();
        bad[field] = json!(value);
        assert_eq!(
            call(&mut f, "create_opportunity", bad),
            Err(422),
            "{field}: {value}"
        );
    }
    let mut extra = input.clone();
    extra["unexpected"] = json!(true);
    assert_eq!(call(&mut f, "create_opportunity", extra), Err(400));
    for (kind, id) in [
        ("company", "company-01"),
        ("person", "person-01"),
        ("member", "member-01"),
    ] {
        let pinned = call(
            &mut f,
            &format!("{kind}_choices"),
            json!({"search":"no matches","selected":id}),
        )
        .unwrap();
        assert_eq!(pinned["items"].as_array().unwrap().len(), 1);
        assert_eq!(pinned["items"][0]["id"], id);
        let labels = call(
            &mut f,
            &format!("{kind}_labels"),
            json!({"ids":[id,id,"missing"]}),
        )
        .unwrap();
        assert_eq!(labels["items"].as_array().unwrap().len(), 1);
    }
}

#[test]
fn opportunity_authority_separates_table_board_creation_editing_and_undo() {
    let p: Policy = serde_json::from_str(include_str!("../examples/crm-policy.json")).unwrap();
    let source = include_str!("../examples/crm.wodget");
    compile(source, &p).unwrap();
    for (actor, operation) in [
        ("opportunities", "list_opportunities"),
        ("pipeline", "move_opportunity"),
        ("opportunity_creator", "create_opportunity"),
        ("opportunity_editor", "update_opportunity"),
        ("notifier", "restore_opportunity"),
    ] {
        let mut denied: Policy =
            serde_json::from_str(include_str!("../examples/crm-policy.json")).unwrap();
        denied
            .actors
            .get_mut(actor)
            .unwrap()
            .uses
            .retain(|name| name != operation);
        assert_eq!(compile(source, &denied).err().unwrap().code, "CAP_DENIED");
    }
    for forbidden in [
        "create_opportunity",
        "update_opportunity",
        "delete_opportunity",
        "restore_opportunity",
        "move_opportunity",
    ] {
        assert!(
            !p.actors["opportunities"]
                .uses
                .iter()
                .any(|n| n == forbidden)
        );
    }
}
