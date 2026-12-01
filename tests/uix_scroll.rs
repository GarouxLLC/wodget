#[path = "support/uix_scroll.rs"]
mod fixture;
#[path = "support/uix_service_policy.rs"]
mod uix_service_policy;
use wodget::{check, parser, web::profile::Profile};

#[test]
fn scroll_schema_and_feature_are_closed() {
    let checked = fixture::checked(fixture::SOURCE).unwrap();
    let ir: serde_json::Value = serde_json::from_str(&checked.files["ir.json"]).unwrap();
    assert_eq!(ir["schema_version"], 38);
    let mut features: wodget::web::profile::Features =
        serde_json::from_str(&checked.files["features.json"]).unwrap();
    assert!(
        features
            .required_features
            .iter()
            .any(|f| f == "UIX-06.scroll")
    );
    features.validate().unwrap();
    features.required_features.push("UIX-06.scroll".into());
    assert!(features.validate().is_err());
    assert!(fixture::compile(fixture::SOURCE).files["app.js"].contains("function scrollRequest"));
    for (from, to, code) in [
        (
            "element_ref<element>;block:",
            "element_ref<focusable>;block:",
            "TYPE",
        ),
        ("\"smooth\"];", "\"smooth\",\"auto\"];", "HOST_SCHEMA"),
        (
            "mutation(ScrollInput)",
            "query(ScrollInput)",
            "REFERENCE_LOCAL_ONLY",
        ),
        ("max_utf8_bytes:512", "max_utf8_bytes:513", "HOST_SCHEMA"),
    ] {
        let error = fixture::checked(&fixture::SOURCE.replace(from, to))
            .err()
            .unwrap_or_else(|| panic!("{from} -> {to} compiled"));
        assert_eq!(error.code, code, "{from} -> {to}: {error}");
    }
    let p = parser::parse(fixture::SOURCE).unwrap();
    let policy = fixture::policy(&p);
    assert_eq!(
        check::check_profile(&p, &policy, Profile::Legacy)
            .err()
            .unwrap()
            .code,
        "UIX_PROFILE"
    );
}

/// F30 is retired (`removed-presentation-only`): scrolling is presentation.
/// The two programs the label gate rejected, one whose target is mounted under
/// actor state and one that renders actor state inside the scroll container,
/// compile.
#[test]
fn scroll_admits_state_dependent_geometry_inside_the_scroll_container() {
    fixture::compile(fixture::SOURCE);
    let source = fixture::SOURCE
        .replace(
            "state status:text",
            "state note:text=\"synthetic\";state status:text",
        )
        .replace("Before</div>", "{note}</div>");
    assert_ne!(source, fixture::SOURCE);
    let p = parser::parse(&source).unwrap();
    let policy = fixture::policy(&p);
    check::check_profile(&p, &policy, Profile::Uix1).unwrap();
}
