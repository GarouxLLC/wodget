#[path = "support/flow_contract.rs"]
mod flow_contract;
#[path = "support/navigation.rs"]
mod navigation;
use navigation::{SOURCE, policy};
use serde_json::json;
use wodget::{
    compile,
    flow_contract::{analysis::Report, vocabulary::DependencyKind},
    parser,
    web::{navigation::Plan, profile::Profile},
};
fn dependency(report: &Report, rule: &str) -> Option<DependencyKind> {
    report
        .rules
        .iter()
        .find(|item| item.id == rule)
        .unwrap_or_else(|| panic!("no rule {rule}"))
        .dependency
}
#[test]
fn routes_decode_closed_payloads_and_have_deterministic_precedence() {
    let artifacts = compile(SOURCE, &policy()).unwrap();
    let plans: Vec<Plan> = serde_json::from_str(&artifacts.files["routes.json"]).unwrap();
    assert_eq!(plans.len(), 1);
    let plan = &plans[0];
    assert!(!plan.matches_path("/demo-api/anything"));
    for (url, value) in [
        ("/", json!({"tag":"Home","value":null})),
        ("/items/new", json!({"tag":"New","value":null})),
        (
            "/items/a%2Fb%20%25%E2%98%83",
            json!({"tag":"Item","value":{"id":"a/b %☃"}}),
        ),
        (
            "/search/all?q=x+y%26%3F&page=2&archived=false",
            json!({"tag":"Search","value":{"category":"all","q":"x y&?","page":2,"archived":false}}),
        ),
        (
            "/search/all",
            json!({"tag":"Search","value":{"category":"all","q":null,"page":null,"archived":null}}),
        ),
    ] {
        assert_eq!(plan.parse(url), Some(value), "{url}");
    }
    for url in [
        "//evil.example",
        "/items/..",
        "/items/%2e",
        "/items/%ff",
        "/items/%00",
        "/items/",
        "/search/all?q=a&q=b",
        "/search/all?unknown=x",
        "/search/all?page=NaN",
        "/search/all?page=1e400",
        "/search/all?archived=0",
        "/search/all?page=true",
        "/items/id#fragment",
        "/missing",
        "/../Cargo.toml",
    ] {
        assert_eq!(plan.parse(url), None, "{url}");
    }
    assert!(artifacts.files["index.html"].contains("connect-src 'none'"));
    assert!(artifacts.files["index.html"].contains("src=\"/app.js\""));
}
#[test]
fn route_admission_rejects_schema_ambiguity_and_unknown_configuration() {
    let cases = [
        json!({"routes":{"Home":{"path":"/"}}}),
        json!({"routes":{"Home":{"path":"/items/x"},"Item":{"path":"/items/:id"},"New":{"path":"/items/x"},"Search":{"path":"/search/:category","query":{"q":"q","page":"page","archived":"archived"}}}}),
        json!({"routes":{"Home":{"path":"/"},"Item":{"path":"/items/:unknown"},"New":{"path":"/items/new"},"Search":{"path":"/search/:category","query":{"q":"q","page":"page","archived":"archived"}}}}),
    ];
    for configuration in cases {
        let mut p = policy();
        p.providers.get_mut("go").unwrap().configuration = Some(configuration);
        assert_eq!(compile(SOURCE, &p).err().unwrap().code, "ROUTE_SCHEMA");
    }
    let mut p = policy();
    p.providers
        .get_mut("go")
        .unwrap()
        .configuration
        .as_mut()
        .unwrap()["unexpected"] = json!(true);
    assert_eq!(compile(SOURCE, &p).err().unwrap().code, "ROUTE_SCHEMA");
}
#[test]
fn what_is_typed_reaches_the_navigation_argument_and_the_published_route() {
    let policy = policy();
    let source = SOURCE
        .replace(
            "resource location:",
            "state secret:text=\"secret\"; resource location:",
        )
        .replace("id:\"a/b %☃\"", "id:secret")
        .replace(
            "view {<button",
            "view {<input type=\"text\" input=\"secret\" bind:value={secret}><button",
        );
    assert!(source.contains("id:secret") && source.contains("input=\"secret\""));
    compile(&source, &policy).unwrap();
    let contract = flow_contract::contract(
        vec![
            flow_contract::input("secret", "actor:main/secret"),
            flow_contract::argument("go", "go", json!([])),
            flow_contract::effect("published", "route_publish"),
        ],
        &[
            ("secret_is_not_navigated", "secret", "go"),
            ("secret_is_not_in_the_route", "secret", "published"),
        ],
    );
    let report = flow_contract::violated(
        &parser::parse(&source).unwrap(),
        &policy,
        Profile::Legacy,
        &contract,
    );
    assert_eq!(
        dependency(&report, "secret_is_not_navigated"),
        Some(DependencyKind::Value)
    );
    assert_eq!(
        dependency(&report, "secret_is_not_in_the_route"),
        Some(DependencyKind::Value)
    );
    // Counter-case: the state and its named input stay, and the route keeps
    // its literal id. Both rules pass, the `route_publish` one included.
    let literal = source.replace("id:secret", "id:\"a/b %\u{2603}\"");
    assert!(literal.contains("input=\"secret\"") && !literal.contains("id:secret"));
    compile(&literal, &policy).unwrap();
    let report = flow_contract::passed(
        &parser::parse(&literal).unwrap(),
        &policy,
        Profile::Legacy,
        &contract,
    );
    assert_eq!(dependency(&report, "secret_is_not_navigated"), None);
    assert_eq!(dependency(&report, "secret_is_not_in_the_route"), None);
}
