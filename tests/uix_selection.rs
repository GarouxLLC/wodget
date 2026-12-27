#[path = "support/uix_selection.rs"]
mod fixture;
#[path = "support/uix_flow_rules.rs"]
mod flow_rules;

#[test]
fn selection_controller_specializes_two_key_types_without_authority() {
    for static_mode in [false, true] {
        let out = fixture::compile(fixture::SOURCE, static_mode).unwrap();
        assert!(out.files["features.json"].contains("UIX-05.generics"));
        let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
        assert_eq!(ir["actors"][0]["uses"], serde_json::json!([]));
    }
}

#[test]
fn prefix_predicates_are_typed_and_module_formatting_roundtrips() {
    for name in ["take_while", "drop_while"] {
        let source = format!(
            "app \"Prefix\" {{layout workspace; actor main {{view{{<p>{{length({name}([1,2,3], n=>n<3))}}</p>}}}}}}"
        );
        fixture::compile(&source, false).unwrap();
        assert!(fixture::compile(&source.replace("n<3", "n+3"), false).is_err());
        assert!(fixture::compile(&source.replace("[1,2,3]", "1"), false).is_err());
        assert!(
            fixture::compile(
                &source.replace(&format!("{name}("), &format!("{name}::<number>(")),
                false
            )
            .is_err()
        );
    }
    let formatted = wodget::language::formatter::format(fixture::SOURCE).unwrap();
    fixture::compile(&formatted, false).unwrap();
    // The formatter writes LF. The library is stored with LF and may be
    // checked out with CRLF (`core.autocrlf`), so it is compared as stored.
    let library = include_str!("../libraries/ui/selection.wodget").replace("\r\n", "\n");
    assert_eq!(
        library,
        wodget::language::formatter::format(&library).unwrap()
    );
}

#[test]
fn a_named_input_violates_a_rule_through_a_prefix_predicate() {
    use wodget::{flow_contract::vocabulary::DependencyKind, web::profile::Profile};
    let policy = flow_rules::publish_policy("number");
    let contract = flow_rules::site_to_argument("actor:main/gate", "publish");
    for operation in ["take_while", "drop_while"] {
        let source = |predicate: &str| {
            format!(
                r#"app "Flow"{{layout workspace;data out{{value:number=0;}} capability publish writes out.value;actor main{{uses publish;state secret:bool=true;action send(){{invoke publish(length({operation}([1,2],n=>{predicate})));}}view{{<input type="checkbox" aria-label="Gate" input="gate" bind:checked={{secret}}><button on:click={{send()}}>Send</button>}}}}}}"#
            )
        };
        for profile in [Profile::Legacy, Profile::Uix1] {
            flow_rules::violates(
                &source("secret"),
                &policy,
                profile,
                &contract,
                DependencyKind::Control,
            );
            flow_rules::passes(&source("n<2"), &policy, profile, &contract);
        }
    }
}
