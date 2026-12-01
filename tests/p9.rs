use serde_json::{Value, json};
use std::path::Path;
use wodget::{
    check::{self, Policy},
    source_files,
};
fn policy() -> Value {
    serde_json::from_str(include_str!("../examples/crm/policy.json")).unwrap()
}
#[test]
fn personalization_fixture_rejects_foreign_profiles_and_protected_fields() {
    let mut store = wodget::providers::crm_app_fixture::Store::default();
    let own = "00000000-0000-4000-8000-000000000001";
    let other = "00000000-0000-4000-8000-000000000002";
    let update = "/demo-api/p9_update_member";
    assert_eq!(
        store
            .call(update, json!({"id":other,"changes":{"name":"Stolen"}}))
            .unwrap()["tag"],
        "Denied"
    );
    for changes in [
        json!({"principal":"user:local:other"}),
        json!({"name":"   "}),
        json!({"email":null}),
        json!({"email":"x".repeat(321)}),
    ] {
        assert_eq!(
            store.call(update, json!({"id":own,"changes":changes})),
            Err(400)
        );
    }
    assert_eq!(
        store
            .call(
                update,
                json!({"id":own,"changes":{"name":"Taylor","email":"taylor@example.test"}})
            )
            .unwrap()["tag"],
        "Saved"
    );
    let rows = store
        .call(
            "/demo-api/p7_list_members",
            json!({"cursor":null,"page_size":10,"sort":"name_asc","id_in":null}),
        )
        .unwrap();
    let me = rows["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == own)
        .unwrap();
    assert_eq!(me["name"], "Taylor");
    assert_eq!(me["principal"], "user:local:synthetic-user");
    assert_ne!(
        rows["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == other)
            .unwrap()["name"],
        "Stolen"
    );
}
#[test]
fn p9_policy_admits_and_session_modes_require_explicit_policy() {
    let p = source_files::load(Path::new("examples/crm/app.wodget"), None)
        .unwrap()
        .program;
    let policy: Policy =
        serde_json::from_str(&std::fs::read_to_string("examples/crm/policy.json").unwrap())
            .unwrap();
    check::check(&p, &policy).unwrap();
    let mut value = self::policy();
    value["providers"]["session_info"]["configuration"] =
        json!({"mode":"unsupported","principal":"invented"});
    assert_eq!(
        check::check(&p, &serde_json::from_value(value).unwrap())
            .err()
            .unwrap()
            .code,
        "HOST_SCHEMA"
    );
}
#[test]
fn p9_delete_ack_and_array_filter_use_shared_store() {
    let mut store = wodget::providers::crm_app_fixture::Store::default();
    let id = "00000000-0000-4000-8000-000000000101";
    let query = json!({"id_in":[id],"cursor":null,"page_size":10,"sort":"name_asc"});
    assert_eq!(
        store
            .call("/demo-api/p7_list_companies", query.clone())
            .unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        store
            .call("/demo-api/p9_delete_company", json!({"id":id}))
            .unwrap(),
        json!({"tag":"Deleted","value":null})
    );
    assert_eq!(
        store.call("/demo-api/p7_list_companies", query).unwrap()["items"],
        json!([])
    );
}
#[test]
fn p9_a_disclosure_setting_or_an_operation_classification_is_rejected_by_name() {
    // The setting is rejected when the policy is read, before any program is
    // checked against it.
    for (name, setting) in [
        ("navigate", "private_to_url"),
        ("guard", "private_to_url"),
        ("write_view", "private_to_storage"),
    ] {
        let mut policy = policy();
        policy["providers"][name]["configuration"]["disclosure"] = json!(setting);
        let error = Policy::from_value(policy).err().unwrap();
        assert_eq!(error.code, "LABEL_REMOVED", "{name}");
        assert!(
            error.message.contains(&format!(
                "the `disclosure` member of the configuration of policy providers entry `{name}`"
            )),
            "{error}"
        );
    }
    let mut policy = policy();
    policy["operations"]["replace_location"]["accepts"] = json!("public");
    assert_eq!(
        Policy::from_value(policy).err().unwrap().code,
        "LABEL_REMOVED"
    );
}
#[test]
fn p9_instants_preserve_fractional_precision_and_order() {
    use wodget::values::Scalar;
    let instant = Scalar::Instant;
    assert_eq!(
        instant
            .normalize("2026-01-02T05:04:05.123456+02:00")
            .as_deref(),
        Some("2026-01-02T03:04:05.123456Z")
    );
    assert_eq!(
        instant.compare("2026-01-02T00:00:00Z", "2026-01-02T00:00:00.000001Z"),
        Some(std::cmp::Ordering::Less)
    );
    assert_eq!(
        instant.compare("2026-01-02T00:00:00.001000Z", "2026-01-02T00:00:00.001Z"),
        Some(std::cmp::Ordering::Equal)
    );
}
