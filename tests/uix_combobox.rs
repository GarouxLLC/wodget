#[path = "support/uix_combobox.rs"]
mod fixture;
#[path = "support/uix_flow_rules.rs"]
mod flow_rules;
use wodget::{flow_contract::vocabulary::DependencyKind, web::profile::Profile};

fn observed(view: &str) -> String {
    format!(
        r#"app "Observe flow"{{layout workspace;data out{{value:number=0;}}capability publish writes out.value;actor main{{uses publish;state amount:number=1;action observed(){{invoke publish(1);}}view{{<input type="number" aria-label="Amount" input="amount" bind:value={{amount}}>{view}}}}}}}"#
    )
}
#[test]
fn ordinary_combobox_compiles_for_both_targets() {
    for static_mode in [false, true] {
        fixture::compile(fixture::SOURCE, static_mode).unwrap();
    }
}
#[test]
fn combobox_free_text_can_use_native_payload_without_query_echo() {
    for static_mode in [false, true] {
        fixture::compile(&fixture::refused_query_source(), static_mode).unwrap();
    }
}
#[test]
fn combobox_option_slots_cannot_erase_semantic_wrapper() {
    let source = fixture::SOURCE.replace("<small> synthetic</small>", "<button>Nested</button>");
    assert_eq!(
        fixture::compile(&source, false).err().unwrap().code,
        "UIX_CONTENT"
    );
}

#[test]
fn search_behavior_requires_exact_explicit_actor_authority() {
    let mut policy = fixture::search_policy();
    fixture::compile_policy(fixture::SEARCH_SOURCE, false, &policy).unwrap();
    policy
        .actors
        .get_mut("main")
        .unwrap()
        .uses
        .retain(|name| name != "search");
    assert_eq!(
        fixture::compile_policy(fixture::SEARCH_SOURCE, false, &policy)
            .err()
            .unwrap()
            .code,
        "CAP_DENIED"
    );
}

#[test]
fn observation_async_mutation_fixture_is_admitted_under_explicit_grants() {
    let source = fixture::SEARCH_SOURCE
        .replace(
            "capability search query",
            "capability slow mutation(text)->list<Row>;capability search query",
        )
        .replace("uses search,alarm;", "uses search,alarm,slow;")
        .replace(
            "state selected:",
            r#"action probe() lifetime actor{let rows=await slow("probe");}state selected:"#,
        )
        .replace(
            "<section class=\"paper\">",
            "<section class=\"paper\" on:observe={probe()}>",
        );
    fixture::compile_policy(&source, false, &fixture::slow_policy()).unwrap();
}

#[test]
fn observation_metadata_is_negotiated_and_cannot_cancel_native_defaults() {
    let source = r#"app "Observe"{layout workspace;actor main{action seen(){}view{<p on:observe={seen()}>Value</p>}}}"#;
    let out = fixture::compile(source, false).unwrap();
    let features: wodget::web::profile::Features =
        serde_json::from_str(&out.files["features.json"]).unwrap();
    features.validate().unwrap();
    assert!(
        features
            .required_features
            .contains(&"UIX-05.observe".into())
    );
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&out.files["ir.json"]).unwrap()["schema_version"],
        38
    );
    let mut legacy = features.clone();
    legacy.profile = Profile::Legacy;
    assert!(legacy.validate().is_err());
    let mut duplicate = features;
    duplicate.required_features.push("UIX-05.observe".into());
    duplicate.required_features.sort();
    assert!(duplicate.validate().is_err());
    assert_eq!(
        fixture::compile(
            &source.replace(
                "on:observe={seen()}",
                "on:observe={seen()} event:observe={prevent:true,stop:false}"
            ),
            false
        )
        .err()
        .unwrap()
        .code,
        "UIX_EVENT_POLICY"
    );
}

#[test]
fn a_named_input_that_decides_whether_an_observed_element_is_shown_violates_the_rule() {
    let policy = flow_rules::publish_policy("number");
    let contract = flow_rules::site_to_argument("actor:main/amount", "publish");
    flow_rules::violates(
        &observed(r#"{#if amount > 0}<p on:observe={observed()}>Constant callback</p>{/if}"#),
        &policy,
        Profile::Uix1,
        &contract,
        DependencyKind::Control,
    );
    flow_rules::passes(
        &observed(
            r#"<p on:observe={observed()}>Constant callback</p><meter min="0" max="1" value={1}></meter>"#,
        ),
        &policy,
        Profile::Uix1,
        &contract,
    );
}

// An observation beside a meter that shows the named input. Under labels the
// observation depended on everything the actor's render shows, because it is
// reported only for a render that was accepted. The analysis does not follow
// what decides a render fault (limit 26 of docs/flow-contract-analysis.md),
// so the rule is reported as passed. This records the report for that shape;
// it does not say the shape has no flow.
#[test]
fn an_observation_beside_a_meter_showing_a_named_input_is_reported_as_passed() {
    flow_rules::passes(
        &observed(
            r#"<p on:observe={observed()}>Constant callback</p><meter min="0" max="1" value={amount}></meter>"#,
        ),
        &flow_rules::publish_policy("number"),
        Profile::Uix1,
        &flow_rules::site_to_argument("actor:main/amount", "publish"),
    );
}
