#[path = "support/pn_relays.rs"]
mod fixture;
use serde_json::{Value, json};
use wodget::{
    boundary::{admission, relay},
    providers::neutral::{Error, admission as provider_admission},
};

/// N11, A7: a shared field needs an approved writer and an approved reader.
/// No flow graph or diagram is written (F32 reader half: removed).
#[test]
fn shared_locations_require_both_endpoints() {
    let (policy, approval) = fixture::shared();
    let out = fixture::compile(fixture::SHARED, &policy, &approval).unwrap();
    let requirements = fixture::required(&out);
    assert_eq!(requirements.len(), 1);
    relay::compatible(&requirements, &approval.relays).unwrap();
    for side in [true, false] {
        let mut missing = approval.clone();
        if side {
            missing.relays[0].writers.clear();
        } else {
            missing.relays[0].readers.clear();
        }
        assert_eq!(
            relay::compatible(&requirements, &missing.relays),
            Err(admission::Rejection::Port)
        );
        let rejected = fixture::compile(fixture::SHARED, &policy, &missing)
            .err()
            .unwrap();
        assert_eq!(rejected.code, "PN_ADMISSION");
        assert_eq!(rejected.message, "provider admission rejected: Port");
    }
    for absent in [
        "flow.json",
        "flow.svg",
        "flow-allowed.svg",
        "enforcement.json",
    ] {
        assert!(!out.files.contains_key(absent), "{absent}");
    }
    assert!(out.files.contains_key("flow-contract.evidence.json"));
}

/// N11: a preference grant pins the location, its schema and its readers.
#[test]
fn application_preferences_pin_location_schema_and_readers() {
    let (policy, approval) = fixture::preferences();
    let out = fixture::compile(fixture::PREFERENCES, &policy, &approval).unwrap();
    let requirements = fixture::required(&out);
    assert_eq!(requirements.len(), 1);
    relay::compatible(&requirements, &approval.relays).unwrap();
    let rejected = |approval: &admission::Policy| {
        assert_eq!(
            relay::compatible(&requirements, &approval.relays),
            Err(admission::Rejection::Port)
        );
        let error = fixture::compile(fixture::PREFERENCES, &policy, approval)
            .err()
            .unwrap();
        assert_eq!(error.code, "PN_ADMISSION");
        assert_eq!(error.message, "provider admission rejected: Port");
    };
    for side in [true, false] {
        let mut missing = approval.clone();
        if side {
            missing.relays[0].writers.clear();
        } else {
            missing.relays[0].readers.clear();
        }
        rejected(&missing);
    }
    let mut wrong = approval.clone();
    let relay::Location::ApplicationPreference { version, .. } = &mut wrong.relays[0].location
    else {
        panic!()
    };
    *version = 2;
    rejected(&wrong);
}

/// N11: every member of a relay grant other than the removed label is
/// compared. A grant that differs from the requirement in one location member
/// or one endpoint member does not approve it.
#[test]
fn relay_grants_are_compared_on_each_location_and_endpoint_member() {
    let (policy, approval) = fixture::preferences();
    let out = fixture::compile(fixture::PREFERENCES, &policy, &approval).unwrap();
    let requirements = fixture::required(&out);
    let grants = serde_json::to_value(&approval.relays).unwrap();
    let check = |grants: &Value| {
        relay::compatible(
            &requirements,
            &serde_json::from_value::<Vec<relay::Grant>>(grants.clone()).unwrap(),
        )
    };
    assert_eq!(check(&grants), Ok(()));
    for (member, value) in [
        ("namespace", json!("other")),
        ("session", json!("other")),
        ("key", json!("other")),
        ("version", json!(2)),
        ("output", json!({"record":"Empty"})),
        ("schema_digest", json!("b".repeat(64))),
    ] {
        let mut changed = grants.clone();
        assert_ne!(changed[0]["location"][member], value, "{member}");
        changed[0]["location"][member] = value;
        assert_eq!(
            check(&changed),
            Err(admission::Rejection::Port),
            "location {member}"
        );
    }
    for side in ["writers", "readers"] {
        for (member, value) in [
            ("actor", json!("other")),
            ("name", json!("other")),
            (
                "port",
                json!(if side == "writers" {
                    "preference_read"
                } else {
                    "preference_write"
                }),
            ),
            ("port", json!("shared_read")),
        ] {
            let mut changed = grants.clone();
            changed[0][side][0]["endpoint"][member] = value;
            assert_eq!(
                check(&changed),
                Err(admission::Rejection::Port),
                "{side} {member}"
            );
        }
    }
    let (policy, approval) = fixture::shared();
    let out = fixture::compile(fixture::SHARED, &policy, &approval).unwrap();
    let requirements = fixture::required(&out);
    for member in ["store", "field"] {
        let mut changed = approval.relays.clone();
        let relay::Location::SharedField { store, field } = &mut changed[0].location else {
            panic!()
        };
        *(if member == "store" { store } else { field }) = "other".into();
        assert_eq!(
            relay::compatible(&requirements, &changed),
            Err(admission::Rejection::Port),
            "location {member}"
        );
    }
}

/// N10, N11: `classification` is not a member of a `pn2` relay grant, relay
/// endpoint or relay requirement. A document that carries it is rejected.
#[test]
fn pn2_relay_documents_reject_the_removed_classification_member() {
    let (policy, approval) = fixture::shared();
    let out = fixture::compile(fixture::SHARED, &policy, &approval).unwrap();
    let grants = serde_json::to_value(&approval).unwrap();
    assert!(provider_admission::parse_policy(&grants.to_string()).is_ok());
    let requirements: Value =
        serde_json::from_str(&out.files["capabilities.requirements.json"]).unwrap();
    assert!(provider_admission::parse_requirements(&requirements.to_string()).is_ok());
    for label in ["public", "private"] {
        for place in 0..3 {
            let mut labelled = grants.clone();
            let mut required = requirements.clone();
            match place {
                0 => {
                    labelled["relays"][0]["classification"] = json!(label);
                    required["relays"][0]["classification"] = json!(label);
                }
                1 => {
                    labelled["relays"][0]["writers"][0]["classification"] = json!(label);
                    required["relays"][0]["writers"][0]["classification"] = json!(label);
                }
                _ => {
                    labelled["relays"][0]["readers"][0]["classification"] = json!(label);
                    required["relays"][0]["readers"][0]["classification"] = json!(label);
                }
            }
            assert_eq!(
                provider_admission::parse_policy(&labelled.to_string()).err(),
                Some(Error::Schema),
                "grant {place} {label}"
            );
            assert_eq!(
                provider_admission::parse_requirements(&required.to_string()).err(),
                Some(Error::Schema),
                "requirement {place} {label}"
            );
        }
    }
}

#[test]
fn relay_kind_duplicates_and_late_permissions_are_closed() {
    let (policy, mut approval) = fixture::shared();
    let out = fixture::compile(fixture::SHARED, &policy, &approval).unwrap();
    let req = fixture::required(&out);
    approval.relays[0].late_receipt = true;
    assert_eq!(
        relay::compatible(&req, &approval.relays),
        Err(admission::Rejection::Port)
    );
    approval.relays[0].late_receipt = false;
    let duplicate = approval.relays[0].readers[0].clone();
    approval.relays[0].readers.push(duplicate);
    assert_eq!(
        relay::compatible(&req, &approval.relays),
        Err(admission::Rejection::Duplicate)
    );
    approval.relays[0].readers.pop();
    approval.relays[0].readers[0].endpoint.name = "board.other".into();
    let mut mismatched = req.clone();
    mismatched[0].readers[0].endpoint.name = "board.other".into();
    assert_eq!(
        relay::compatible(&mismatched, &approval.relays),
        Err(admission::Rejection::Port)
    );
    approval.relays[0].readers[0].endpoint.name = "board.message".into();
    approval.relays[0].readers[0].endpoint.port = relay::Port::PreferenceRead;
    assert_eq!(
        relay::compatible(&req, &approval.relays),
        Err(admission::Rejection::Port)
    );
}

/// S19 (F33, F34: both label halves removed): a preference configuration has
/// no `disclosure` member. One that is written is rejected by name, for each
/// of the three label-era settings.
#[test]
fn preference_configuration_rejects_the_removed_disclosure_member() {
    let (policy, approval) = fixture::preferences();
    fixture::compile(fixture::PREFERENCES, &policy, &approval).unwrap();
    for binding in ["write", "read"] {
        for setting in ["public_only", "private_to_storage", "private_to_url"] {
            let (mut policy, _) = fixture::preferences();
            policy
                .providers
                .get_mut(binding)
                .unwrap()
                .configuration
                .as_mut()
                .unwrap()["disclosure"] = setting.into();
            let error = fixture::compile(fixture::PREFERENCES, &policy, &approval)
                .err()
                .unwrap();
            assert_eq!(error.code, "LABEL_REMOVED", "{binding} {setting}");
            assert!(error.message.contains("`disclosure`"), "{}", error.message);
        }
    }
}

#[test]
fn preference_schema_pin_is_stable_when_unrelated_types_are_added() {
    let (mut policy, approval) = fixture::preferences();
    let before = fixture::compile(fixture::PREFERENCES, &policy, &approval).unwrap();
    let source = fixture::PREFERENCES.replace(
        "layout workspace;",
        "layout workspace;record Unrelated {extra:text;}",
    );
    policy.records.insert(
        "Unrelated".into(),
        std::collections::BTreeMap::from([("extra".into(), wodget::ast::Type::Text)]),
    );
    let after = fixture::compile(&source, &policy, &approval).unwrap();
    assert_eq!(
        fixture::required(&before)[0].location,
        fixture::required(&after)[0].location
    );
}

#[test]
fn actor_named_application_has_a_distinct_preference_location() {
    let (source, policy, approval) = fixture::scope_collision();
    let out = fixture::compile(&source, &policy, &approval).unwrap();
    let required = fixture::required(&out);
    assert_eq!(required.len(), 1);
    assert!(required[0].writers.is_empty());
    assert_eq!(required[0].readers.len(), 1);
    assert_eq!(
        required[0].readers[0].endpoint,
        relay::Endpoint {
            actor: "reader".into(),
            port: relay::Port::PreferenceRead,
            name: "read".into(),
        }
    );
}
