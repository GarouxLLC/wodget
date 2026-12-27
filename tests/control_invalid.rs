#[path = "support/fold_join.rs"]
mod compile;
#[path = "support/control_invalid.rs"]
mod fixture;

#[test]
fn typed_control_refusal_is_explicit_and_feature_gated() {
    for tag in ["input", "textarea"] {
        for bound in [false, true] {
            let source = fixture::source(tag, bound);
            let out = compile::output(&source);
            let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
            assert_eq!(ir["schema_version"], 48);
            assert!(out.files["app.js"].contains("function controlValueRejected("));
            assert!(out.files["app.js"].contains("issues:[{index:0,code:'value_rejected'}]"));
            let old = compile::output(&source.replace(" on:valuerejected={rejected(event)}", ""));
            let old_ir: serde_json::Value = serde_json::from_str(&old.files["ir.json"]).unwrap();
            // The fixture's ordinary join already selects the fold-era tier.
            assert_eq!(old_ir["schema_version"], 42);
            assert!(!old.files["app.js"].contains("controlValueRejected"));
        }
    }
}

#[test]
fn refusal_event_remains_native_profile_and_control_only() {
    use wodget::{check, parser, web::profile::Profile};
    let source = fixture::source("input", false);
    let parsed = parser::parse(&source).unwrap();
    assert!(check::check_profile(&parsed, &compile::policy(&source), Profile::Legacy).is_err());
    let source = source
        .replace("<input class=", "<select class=")
        .replace("value={draft}", "")
        .replace("<button class=\"send\"", "</select><button class=\"send\"");
    let parsed = parser::parse(&source).unwrap();
    assert!(check::check_profile(&parsed, &compile::policy(&source), Profile::Uix1).is_err());
}

#[test]
fn refusal_regression_fixtures_compile() {
    compile::output(fixture::SHORT_SOURCE);
    compile::output(fixture::REPLACEMENT_SOURCE);
    compile::output(&fixture::replacement_source(false));
    compile::output(&fixture::aggregate_source());
    for document in [false, true] {
        compile::output(&fixture::wide_source(document));
    }
}

#[test]
fn input_refusal_does_not_reuse_form_invalid_name() {
    for tag in ["input", "textarea"] {
        let source = fixture::source(tag, false).replace("on:valuerejected", "on:invalid");
        let p = wodget::parser::parse(&source).unwrap();
        let e = wodget::check::check_profile(
            &p,
            &compile::policy(&source),
            wodget::web::profile::Profile::Uix1,
        )
        .err()
        .unwrap();
        assert_eq!(e.code, "DOM_EVENT");
        assert!(e.message.contains("use on:valuerejected"));
        assert!(e.message.contains("forms"));
    }
}
#[test]
fn motion_and_refusal_have_independent_required_features() {
    for motion in [false, true] {
        for refusal in [false, true] {
            let mut source = fixture::source("input", false);
            if !refusal {
                source = source.replace(" on:valuerejected={rejected(event)}", "");
            }
            if motion {
                source=source.replace("layout workspace;","layout workspace;style{@keyframes fade{to{opacity:0;}}.entry:hover{animation:fade 1s;}}");
            }
            let out = compile::output(&source);
            let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
            let features: wodget::web::profile::Features =
                serde_json::from_str(&out.files["features.json"]).unwrap();
            features.validate().unwrap();
            assert_eq!(
                features
                    .required_features
                    .iter()
                    .any(|f| f == "UIX-14.motion"),
                motion
            );
            assert_eq!(
                features
                    .required_features
                    .iter()
                    .any(|f| f == "UIX-02.value-refusal"),
                refusal
            );
            assert_eq!(out.files["app.js"].contains("'UIX-14.motion'"), motion);
            assert_eq!(
                out.files["app.js"].contains("'UIX-02.value-refusal'"),
                refusal
            );
            assert_eq!(
                out.files["app.js"].contains("function controlValueRejected("),
                refusal
            );
            assert_eq!(
                ir["schema_version"],
                if motion || refusal { 48 } else { 42 }
            );
            let mut bad = features.clone();
            bad.required_features.push("UIX-14.unknown".into());
            bad.required_features.sort();
            assert!(bad.validate().is_err());
            let mut legacy = features;
            legacy.profile = wodget::web::profile::Profile::Legacy;
            assert!(legacy.validate().is_err());
        }
    }
}
