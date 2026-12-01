use serde_json::json;
use wodget::{
    check, css, parser,
    web::{self, profile::Profile},
};

fn compile(
    style: &str,
    profile: Profile,
) -> Result<wodget::artifacts::Artifacts, wodget::Diagnostic> {
    let source = format!(
        r#"app "Graphics" {{layout workspace;style{{{style}}}
    actor main{{view{{<svg viewBox="0 0 100 100"><text class="score" x="10" y="20">42</text></svg><div class="field">Play</div>}}}}}}"#
    );
    let program = parser::parse(&source)?;
    let policy = serde_json::from_value(json!({"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}})).unwrap();
    Ok(web::emit(&check::check_profile(
        &program, &policy, profile,
    )?))
}

#[test]
fn admitted_graphics_keep_native_css_and_opt_in_features() {
    let styles = [
        ".field{touch-action:manipulation;transform-origin:center;transform-box:fill-box;outline:none;}",
        ".score{fill:#fff;stroke:currentColor;stroke-width:1.5;}",
        ".field{background:linear-gradient(to bottom right,#fff 0%,rgba(0,0,0,.5) 50%,#000 100%);}",
        ".field{background-image:linear-gradient(-.25turn,red,blue);}",
        ".field{transform:scaleX(-1) scaleY(0.5);}",
        "@keyframes flap{from{transform:scaleY(.5);}to{transform:scaleY(1);}}.field{animation:flap 1s infinite;}",
        ".field{transform-origin:top right 2px;transform-box:view-box;}",
    ];
    for profile in [Profile::Legacy, Profile::Uix1] {
        for style in styles {
            if profile == Profile::Legacy && style.starts_with("@keyframes") {
                assert_eq!(
                    compile(style, profile).err().unwrap().code,
                    "UIX_STYLE_PROFILE"
                );
                continue;
            }
            let out = compile(style, profile).unwrap_or_else(|e| panic!("{style}: {e}"));
            assert!(out.files["features.json"].contains("UIX-14.graphics"));
            let features: web::profile::Features =
                serde_json::from_str(&out.files["features.json"]).unwrap();
            features.validate().unwrap();
            assert!(out.files["app.js"].contains("'UIX-14.graphics'"));
            assert!(!out.files["app.css"].contains("url("));
        }
    }
    let out = compile(".field{outline:none;transform:scale(1,.5);}", Profile::Uix1).unwrap();
    assert!(!out.files["features.json"].contains("UIX-14.graphics"));
}

#[test]
fn closed_graphics_grammars_reject_resources_injection_and_invalid_values() {
    for (property, value) in [
        ("stroke-width", "1.px"),
        ("transform-origin", "1.px"),
        ("background", "linear-gradient(red 1.%,blue)"),
        ("fill", "color-mix(in srgb,var(--ink),red)"),
        (
            "background",
            "linear-gradient(color-mix(in srgb,var(--ink),red),blue)",
        ),
        ("fill", "rgb(10%% 0% 0%)"),
        ("stroke", "hsl(10degdeg 50% 50%)"),
        ("fill", "rgb(1. 0 0)"),
        ("fill", "url(https://example.test/a.svg#paint)"),
        ("stroke", "url(#paint)"),
        (
            "background",
            "linear-gradient(red,url(https://example.test))",
        ),
        ("background-image", "image-set(url(x) 1x)"),
        ("background", "linear-gradient(to left right,red,blue)"),
        ("background", "linear-gradient(to top,red)"),
        ("background", "linear-gradient(in oklab,red,blue)"),
        ("background", "linear-gradient(red 1fr,blue)"),
        ("background", "linear-gradient(red,50%,blue)"),
        ("background", "linear-gradient(red var(--x),blue)"),
        ("transform", "scaleY(1,2)"),
        ("transform", "scaleY(1.)"),
        ("transform", "scaleX(10001)"),
        ("transform", "scaleY(NaN)"),
        ("transform", "scaleY(var(--x))"),
        ("transform-origin", "left right"),
        ("transform-origin", "center center 10%"),
        ("transform-origin", "var(--x)"),
        ("transform-box", "paint-box"),
        ("fill", "var(--x)"),
        ("stroke-width", "-1"),
        ("stroke-width", "1fr"),
        ("touch-action", "none"),
        ("touch-action", "pan-x"),
        ("touch-action", "inherit"),
        ("touch-action", "var(--x)"),
        ("background-image", "linear-gradient(red,blue);color:red"),
    ] {
        assert!(
            css::property(property, value).is_err(),
            "{property}: {value}"
        );
    }
    let stops = vec!["red"; 65].join(",");
    assert!(css::property("background", &format!("linear-gradient({stops})")).is_err());
    for value in ["none", "0", "2px", "4%", "1.5"] {
        if value != "none" {
            css::property("stroke-width", value).unwrap();
        }
    }
    for value in [
        "center",
        "left top",
        "top left",
        "center left",
        "25% -2px",
        "left bottom 0",
    ] {
        css::property("transform-origin", value).unwrap();
    }
}

#[test]
fn touch_rules_keep_uix_host_and_state_selector_guards() {
    for selector in [".field:hover", ".field:focus-within"] {
        assert_eq!(
            compile(
                &format!("{selector}{{touch-action:manipulation;}}"),
                Profile::Uix1
            )
            .err()
            .unwrap()
            .code,
            "UIX_STYLE_STATE"
        );
    }
    assert_eq!(
        compile("main > div{touch-action:manipulation;}", Profile::Uix1)
            .err()
            .unwrap()
            .code,
        "UIX_STYLE_HOST_SELECTOR"
    );
    // Existing paint/state combinations are unaffected by the touch-policy gate.
    compile(".field:hover{fill:white;stroke-width:2;}", Profile::Uix1).unwrap();
}

#[test]
fn formatting_round_trips_graphics_styles() {
    let source = r#"app "Graphics"{layout workspace;style{.field{touch-action:manipulation;background:linear-gradient(90deg,red 0%,blue 100%);transform-origin:center;transform-box:fill-box;fill:#fff;stroke:#000;stroke-width:2;transform:scaleY(.5);}}actor main{view{<p class="field">Text</p>}}}"#;
    let formatted = wodget::language::formatter::format(source).unwrap();
    assert_eq!(
        wodget::language::formatter::format(&formatted).unwrap(),
        formatted
    );
}

#[test]
fn quoted_function_spellings_do_not_opt_old_programs_into_graphics() {
    for text in ["scaleY(", "scaleX(", "linear-gradient(", "prefix-scaleY("] {
        let out = compile(
            &format!(".field::before{{content:\"{text}\";}}"),
            Profile::Uix1,
        )
        .unwrap();
        assert!(!out.files["features.json"].contains("UIX-14.graphics"));
        assert!(!out.files["app.js"].contains("'UIX-14.graphics'"));
    }
    // Compatibility: do not retroactively tighten the older property grammar.
    css::property("color", "rgb(10%% 0% 0%)").unwrap();
    css::property("width", "1.px").unwrap();
}

#[test]
fn literal_gradient_shape_cannot_fall_through_variable_admission() {
    for profile in [Profile::Legacy, Profile::Uix1] {
        for value in [
            "linear-gradient(red,blue),var(--layer)",
            "var(--layer),linear-gradient(red,blue)",
            "linear-gradient(red,blue) var(--size)",
            "var(--layer,linear-gradient(red,blue))",
        ] {
            let source = format!(
                ".field{{--layer:linear-gradient(black,white);--size:10px;background:{value};}}"
            );
            assert_eq!(
                compile(&source, profile).err().unwrap().code,
                "STYLE_VALUE",
                "{value}"
            );
        }
        // Existing variable-only backgrounds retain computed-value semantics.
        for source in [
            ".field{--ink:red;background:var(--ink);}",
            ".field{--ink:red;background:var(--ink,blue);}",
            ".field{--layer:linear-gradient(red,blue);background:var(--layer);}",
            ".field{--layer:linear-gradient(red,blue);background:var(--layer),var(--layer);}",
        ] {
            compile(source, profile).unwrap_or_else(|error| panic!("{source}: {error}"));
        }
        compile(".field{background:linear-gradient(red,blue);}", profile).unwrap();
    }
}

#[test]
fn touch_rule_browser_state_rejection_preserves_hover_paint() {
    for selector in [
        ".field:hover",
        ".field:focus",
        ".field:focus-visible",
        ".field:focus-within",
        ".field:active",
        ".field:checked",
        ".field:not(:hover)",
        ".field,.field:hover",
    ] {
        let css = format!("{selector}{{touch-action:manipulation;}}");
        for source in [css.clone(), format!("@media (min-width:1px){{{css}}}")] {
            for profile in [Profile::Legacy, Profile::Uix1] {
                assert_eq!(
                    compile(&source, profile).err().unwrap().code,
                    "UIX_STYLE_STATE",
                    "{source}"
                );
            }
        }
    }
    for source in [
        ".field{touch-action:manipulation;}",
        ".field:not(.quiet){touch-action:auto;}",
        ".field:hover{color:red;}",
        ".field:hover{display:none;}",
        ".field:focus-within{pointer-events:none;}",
        ".field{touch-action:auto;}.score:hover{display:none;}",
    ] {
        for profile in [Profile::Legacy, Profile::Uix1] {
            compile(source, profile).unwrap_or_else(|error| panic!("{source}: {error}"));
        }
    }
}
