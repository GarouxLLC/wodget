use serde_json::{Value, json};
use wodget::{check::Policy, compile, fixture::Fixture};

#[test]
fn people_delete_restore_preserves_relationships_and_rejects_stale_edits() {
    let mut f = Fixture::default();
    let id = br#"{"id":"person-01"}"#;
    let before = f.call("/demo-api/get_person", id).unwrap();
    let timeline = f.call("/demo-api/person_timeline", id).unwrap();
    assert_eq!(
        f.call("/demo-api/delete_person", id).unwrap()["tag"],
        "Applied"
    );
    for path in ["get_person", "person_timeline"] {
        assert_eq!(f.call(&format!("/demo-api/{path}"), id), Err(404));
    }
    assert_eq!(
        f.call(
            "/demo-api/update_person",
            &serde_json::to_vec(&before).unwrap()
        ),
        Err(404)
    );
    let filtered = f
        .call(
            "/demo-api/list_people",
            br#"{"search":"","sort":"first_name","offset":0,"city":"","company_id":"company-01"}"#,
        )
        .unwrap();
    assert_eq!(filtered["total"], 2);
    assert_eq!(
        f.call("/demo-api/delete_person", id).unwrap()["tag"],
        "Conflict"
    );
    assert_eq!(
        f.call("/demo-api/restore_person", id).unwrap(),
        json!({"tag":"Applied","value":{"id":"person-01"}})
    );
    let after = f.call("/demo-api/get_person", id).unwrap();
    assert_eq!(after["version"], 3);
    assert_eq!(after["company_id"], before["company_id"]);
    assert_eq!(after["email"], before["email"]);
    assert_eq!(f.call("/demo-api/person_timeline", id).unwrap(), timeline);
    assert_eq!(
        f.call(
            "/demo-api/update_person",
            &serde_json::to_vec(&before).unwrap()
        ),
        Err(409)
    );
    assert_eq!(
        f.call("/demo-api/restore_person", id).unwrap()["tag"],
        "Conflict"
    );
    assert_eq!(
        f.call("/demo-api/delete_person", br#"{"id":"missing"}"#)
            .unwrap()["tag"],
        "Missing"
    );
}

#[test]
fn people_fixture_preserves_nullable_fields_relations_and_revisions() {
    let mut f = Fixture::default();
    let mut call = |name: &str, value: Value| {
        f.call(
            &format!("/demo-api/{name}"),
            &serde_json::to_vec(&value).unwrap(),
        )
    };
    let query = json!({"search":"","sort":"first_name","offset":0,"city":"","company_id":null});
    let page = call("list_people", query.clone()).unwrap();
    assert_eq!(page["total"], 8);
    assert_eq!(page["items"].as_array().unwrap().len(), 5);
    assert_eq!(page["next"], 5);
    let input = json!({"first_name":"Taylor","last_name":"River","email":null,"phone":null,"job_title":null,"city":null,"linkedin_url":null,"company_id":"company-01"});
    let created = call("create_person", input.clone()).unwrap();
    assert_eq!(created["email"], Value::Null);
    let mut changed = created.clone();
    changed["phone"] = json!("555-0100");
    let updated = call("update_person", changed.clone()).unwrap();
    assert_eq!(updated["version"], 2);
    assert_eq!(updated["phone"], "555-0100");
    assert_eq!(call("update_person", changed), Err(409));
    let mut bad = updated.clone();
    bad["extra"] = json!(true);
    assert_eq!(call("update_person", bad), Err(400));
    let mut bad = input;
    bad["company_id"] = json!("missing");
    assert_eq!(call("create_person", bad), Err(422));
    let mut filtered = query;
    filtered["company_id"] = json!("company-01");
    assert_eq!(call("list_people", filtered).unwrap()["total"], 4);
    let choices = call(
        "company_choices",
        json!({"search":"no match","selected":"company-01"}),
    )
    .unwrap();
    assert_eq!(choices["items"].as_array().unwrap().len(), 1);
    assert_eq!(choices["items"][0]["id"], "company-01");
    let labels = call(
        "company_labels",
        json!({"ids":["company-01","company-01","missing"]}),
    )
    .unwrap();
    assert_eq!(labels["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        call("person_timeline", json!({"id":created["id"]})).unwrap()["events"][0]["event"]["tag"],
        "Created"
    );
}

#[test]
fn ready_initializers_add_dependencies_and_reject_state_feedback_cycles() {
    let policy: Policy = serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":["lookup"]}},"operations":{"lookup":{"kind":"query","input":"text","output":"text","binding":"lookup"}},"providers":{"lookup":{"transport":"json","path":"/lookup"}}}"#).unwrap();
    let source = r#"app "Ready DAG" {layout workspace;capability lookup query(text)->text;
      actor main {uses lookup;state id:text="A";state draft:text="";
        resource child:text=lookup(draft);resource parent:text=lookup(id) ready load;
        action load(value:text){if(value!=""){set draft=value;}}
        view {<p>{value_or(child.data,"")}</p>}
      }}"#;
    let output = compile(source, &policy).unwrap();
    let ir: Value = serde_json::from_str(&output.files["ir.json"]).unwrap();
    assert_eq!(
        ir["actors"][0]["reactivity"]["resource_order"],
        json!(["parent", "child"])
    );
    assert_eq!(
        ir["actors"][0]["reactivity"]["data_parents"]["child"],
        json!(["parent"])
    );
    for cycle in [
        source.replace("lookup(id)", "lookup(draft)"),
        source.replace(
            "resource child:text=lookup(draft);",
            "resource child:text=lookup(draft) ready back;action back(value:text){set id=value;}",
        ),
    ] {
        assert_eq!(
            compile(&cycle, &policy).err().unwrap().code,
            "RESOURCE_CYCLE"
        );
    }
}
