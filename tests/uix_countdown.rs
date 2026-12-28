#[path = "support/uix_countdown.rs"]
mod fixture;
#[path = "support/flow_contract.rs"]
mod flow_contract;
use serde_json::json;
use wodget::{
    ast::Type,
    check,
    flow_contract::{RuleStatus, vocabulary::DependencyKind},
    parser,
    web::profile::{Features, Profile},
};
#[test]
fn countdown_and_pointer_features_are_independently_negotiated() {
    for static_mode in [false, true] {
        let output = fixture::compile(fixture::SOURCE, static_mode).unwrap();
        let features: Features = serde_json::from_str(&output.files["features.json"]).unwrap();
        features.validate().unwrap();
        for f in ["UIX-02.pointer-boundary", "UIX-06.countdown"] {
            assert!(features.required_features.contains(&f.into()));
        }
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&output.files["ir.json"]).unwrap()["schema_version"],
            38
        );
        let mut invalid = features;
        invalid.profile = Profile::Legacy;
        assert!(invalid.validate().is_err());
    }
    let source = r#"app "Pointer"{layout workspace;actor main{action enter(){}view{<p on:pointerenter={enter()}>Pointer</p>}}}"#;
    let mut pointer_policy = fixture::policy();
    pointer_policy.operations.clear();
    pointer_policy.providers.clear();
    pointer_policy.actors.get_mut("main").unwrap().uses.clear();
    let output = fixture::compile_policy(source, false, &pointer_policy).unwrap();
    let features: Features = serde_json::from_str(&output.files["features.json"]).unwrap();
    assert!(
        features
            .required_features
            .contains(&"UIX-02.pointer-boundary".into())
    );
    assert!(
        !features
            .required_features
            .contains(&"UIX-06.countdown".into())
    );
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&output.files["ir.json"]).unwrap()["schema_version"],
        38
    );
    assert_eq!(
        wodget::check::check_profile(
            &wodget::parser::parse(source).unwrap(),
            &fixture::policy(),
            wodget::web::profile::Profile::Legacy,
        )
        .err()
        .unwrap()
        .code,
        "DOM_EVENT"
    );
}
#[test]
fn countdown_schema_and_authority_are_closed() {
    let mut policy = fixture::policy();
    policy.actors.get_mut("main").unwrap().uses.clear();
    assert_eq!(
        fixture::compile_policy(fixture::SOURCE, false, &policy)
            .err()
            .unwrap()
            .code,
        "CAP_DENIED"
    );
    let mut policy = fixture::policy();
    policy.providers.get_mut("alarm").unwrap().configuration =
        Some(serde_json::json!({"extra":true}));
    assert_eq!(
        fixture::compile_policy(fixture::SOURCE, false, &policy)
            .err()
            .unwrap()
            .code,
        "HOST_SCHEMA"
    );
    let mut policy = fixture::policy();
    policy
        .records
        .get_mut("Tick")
        .unwrap()
        .insert("extra".into(), Type::Bool);
    assert_eq!(
        fixture::compile_policy(
            &fixture::SOURCE.replace(
                "record Tick{token:text;}",
                "record Tick{token:text;extra:bool;}"
            ),
            false,
            &policy
        )
        .err()
        .unwrap()
        .code,
        "HOST_SCHEMA"
    );
    assert_eq!(
        wodget::check::check_profile(
            &wodget::parser::parse(
                &fixture::SOURCE
                    .replace(" on:pointerenter={enter()} on:pointerleave={leave()}", "")
            )
            .unwrap(),
            &fixture::policy(),
            wodget::web::profile::Profile::Legacy,
        )
        .err()
        .unwrap()
        .code,
        "UIX_PROFILE"
    );
}
/// F1 host delivery into an operation, converted: the label veto on the pause
/// flag and the token reaching the alarm is stated as a contract over named
/// input sites, one rule per argument field.
#[test]
fn countdown_contract_forbids_typed_pause_and_token_reaching_the_alarm() {
    let source = fixture::SOURCE.replace(
        "<button class=\"show\"",
        "<input type=\"text\" input=\"token_text\" bind:value={token}><input type=\"checkbox\" input=\"paused_box\" bind:checked={paused}><input type=\"text\" input=\"caption_text\" bind:value={caption}><button class=\"show\"",
    );
    assert_ne!(source, fixture::SOURCE);
    let program = parser::parse(&source).unwrap();
    let policy = fixture::policy();
    check::check_profile(&program, &policy, Profile::Uix1).unwrap();
    let report = flow_contract::violated(
        &program,
        &policy,
        Profile::Uix1,
        &flow_contract::contract(
            vec![
                flow_contract::input("token", "actor:main/token_text"),
                flow_contract::input("paused", "actor:main/paused_box"),
                flow_contract::input("caption", "actor:main/caption_text"),
                flow_contract::argument("alarm_token", "alarm", json!(["token"])),
                flow_contract::argument("alarm_paused", "alarm", json!(["paused"])),
                flow_contract::argument("alarm", "alarm", json!([])),
            ],
            &[
                ("r1", "token", "alarm_token"),
                ("r2", "paused", "alarm_paused"),
                ("r3", "token", "alarm_paused"),
                ("r4", "caption", "alarm"),
            ],
        ),
    );
    assert_eq!(
        ["r1", "r2", "r3", "r4"].map(|rule| flow_contract::status(&report, rule)),
        [
            RuleStatus::Violated,
            RuleStatus::Violated,
            RuleStatus::Passed,
            RuleStatus::Passed
        ]
    );
    assert_eq!(
        ["r1", "r2", "r3", "r4"].map(|rule| dependency(&report, rule)),
        [
            Some(DependencyKind::Value),
            Some(DependencyKind::Value),
            None,
            None
        ]
    );
}

#[test]
fn countdown_concurrency_fixtures_keep_explicit_actor_authority() {
    for concurrency in ["queue", "drop"] {
        let (source, policy) = fixture::concurrent(concurrency);
        for static_mode in [false, true] {
            fixture::compile_policy(&source, static_mode, &policy).unwrap();
        }
    }
}

/// The dependency kind reported for one rule; `None` unless it was violated.
fn dependency(
    report: &wodget::flow_contract::analysis::Report,
    rule: &str,
) -> Option<wodget::flow_contract::vocabulary::DependencyKind> {
    report
        .rules
        .iter()
        .find(|item| item.id == rule)
        .unwrap_or_else(|| panic!("no rule {rule}"))
        .dependency
}
