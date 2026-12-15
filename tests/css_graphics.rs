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

#[test]
fn svg_presentation_css_and_radial_gradient_admitted_and_bounded() {
    let valid_styles = [
        ".score{fill-opacity:0.5;stroke-opacity:1;stroke-dasharray:4 2;stroke-dashoffset:-2.5px;}",
        ".score{stroke-dasharray:none;stroke-dashoffset:0;stroke-linecap:round;stroke-linejoin:bevel;}",
        ".score{stroke-dasharray:1.5, 3, 0.5px, 2%;stroke-dashoffset:-4;}",
        ".score{vector-effect:non-scaling-stroke;paint-order:stroke;}",
        ".score{paint-order:stroke fill markers;dominant-baseline:central;text-anchor:middle;shape-rendering:crispEdges;}",
        ".score{paint-order:normal;vector-effect:none;dominant-baseline:text-before-edge;text-anchor:end;shape-rendering:geometricPrecision;}",
        ".field{background-image:radial-gradient(red,blue);}",
        ".field{background-image:radial-gradient(circle,#fff 0%,rgba(0,0,0,.5) 60%,#000 100%);}",
        ".field{background-image:radial-gradient(ellipse at top right,#fff 0% 20%,#000 100%);}",
        ".field{background-image:radial-gradient(at 30% 40%,red,blue);}",
        ".field{background:radial-gradient(circle at center,red,blue);}",
    ];
    for profile in [Profile::Legacy, Profile::Uix1] {
        for style in valid_styles {
            let out = compile(style, profile).unwrap_or_else(|e| panic!("{style}: {e}"));
            assert!(
                out.files["features.json"].contains("UIX-14.graphics"),
                "{style}"
            );
            assert!(!out.files["app.css"].contains("url("));
        }
    }

    // 32 dash items is accepted; 33 is rejected.
    let dashes_32 = vec!["2"; 32].join(" ");
    let dashes_33 = vec!["2"; 33].join(" ");
    css::property("stroke-dasharray", &dashes_32).unwrap();
    assert!(css::property("stroke-dasharray", &dashes_33).is_err());

    // 64 radial gradient stops is accepted; 65 is rejected.
    let stops_64 = vec!["red"; 64].join(",");
    let stops_65 = vec!["red"; 65].join(",");
    css::property("background-image", &format!("radial-gradient({stops_64})")).unwrap();
    assert!(css::property("background-image", &format!("radial-gradient({stops_65})")).is_err());

    for (property, value) in [
        ("fill-opacity", "-0.1"),
        ("fill-opacity", "1.1"),
        ("fill-opacity", "50%"),
        ("fill-opacity", "1."),
        ("fill-opacity", "var(--x)"),
        ("stroke-opacity", "-1"),
        ("stroke-opacity", "2"),
        ("stroke-dasharray", "-4 2"),
        ("stroke-dasharray", "4,,2"),
        ("stroke-dasharray", "4,"),
        ("stroke-dasharray", ",4"),
        ("stroke-dasharray", "1fr 2fr"),
        ("stroke-dasharray", "var(--x)"),
        ("stroke-dashoffset", "1."),
        ("stroke-dashoffset", "1fr"),
        ("stroke-dashoffset", "auto"),
        ("stroke-dashoffset", "var(--x)"),
        ("stroke-linecap", "miter"),
        ("stroke-linejoin", "butt"),
        ("vector-effect", "non-scaling-size"),
        ("paint-order", "stroke stroke"),
        ("paint-order", "normal stroke"),
        ("paint-order", "fill stroke markers fill"),
        ("paint-order", "other"),
        ("dominant-baseline", "baseline"),
        ("text-anchor", "left"),
        ("shape-rendering", "optimizeSpeed"),
        (
            "background-image",
            "radial-gradient(url(https://evil.example/a.png),blue)",
        ),
        ("background-image", "radial-gradient(red,url(#grad))"),
        ("background-image", "radial-gradient(circle,red)"),
        ("background-image", "radial-gradient(circle at,red,blue)"),
        (
            "background-image",
            "radial-gradient(circle at left right,red,blue)",
        ),
        (
            "background-image",
            "radial-gradient(circle at center center 10px,red,blue)",
        ),
        ("background-image", "radial-gradient(in oklab,red,blue)"),
        ("background-image", "radial-gradient(closest-side,red,blue)"),
        ("background", "radial-gradient(red var(--x),blue)"),
    ] {
        assert!(
            css::property(property, value).is_err(),
            "expected rejection for {property}: {value}"
        );
    }

    // Quoted radial-gradient text in content does not opt into UIX-14.graphics.
    let out = compile(
        ".field::before{content:\"radial-gradient(\";}",
        Profile::Uix1,
    )
    .unwrap();
    assert!(!out.files["features.json"].contains("UIX-14.graphics"));

    // Literal radial-gradient cannot fall through variable admission in background.
    for value in [
        "radial-gradient(red,blue),var(--layer)",
        "var(--layer,radial-gradient(red,blue))",
    ] {
        let source = format!(".field{{--layer:radial-gradient(black,white);background:{value};}}");
        assert_eq!(
            compile(&source, Profile::Uix1).err().unwrap().code,
            "STYLE_VALUE",
            "{value}"
        );
    }
}

#[test]
fn translate_z_percentage_bypasses_are_rejected_across_static_vars_and_fallbacks() {
    // Direct property-level rejections (including var() fallbacks, calc(), and unspaced tokens).
    for value in [
        "10px 20px var(--other, 5%)",
        "10px var(--other, 20px 5%)",
        "var(--other, 10px 20px 5%)",
        "var(--other, 10px 20px) 5%",
        "10px 20px var(--a, var(--b, 5%))",
        "var(--x) 20px calc(5% + 1px)",
        "10px 20px var(--other, calc(5% + 1px))",
        "var(--x)var(--y)var(--z)",
        "10%20% var(--x)",
        "10px 20px var(--x)%",
    ] {
        assert_eq!(
            css::property("translate", value).err().unwrap().code,
            "STYLE_VALUE",
            "expected property rejection for translate: {value}"
        );
    }

    // Stylesheet-level static-only custom-property and fallback expansion rejections
    // (must be rejected even with zero `@parameter` declarations in both profiles).
    for style in [
        ":root{--z:10px 20px 50%;}.field{translate:var(--z);}",
        ":root{--xy:10px 20px;}.field{translate:var(--xy) 5%;}",
        ":root{--a:10px;--b:20px;--c:5%;--ab:var(--a) var(--b);--abc:var(--ab) var(--c);}.field{translate:var(--abc);}",
        ":root{--other:10px;}.field{translate:10px 20px var(--other, 5%);}",
        ":root{--other:10px;}.field{translate:var(--other, 10px 20px) 5%;}",
        ":root{--other:10px;}.field{translate:10px var(--other, 20px 5%);}",
        ":root{--other:10px;}.field{translate:var(--other, 10px 20px 5%);}",
        ":root{--a:10px;--b:20px;}.field{translate:10px 20px var(--a, var(--b, 5%));}",
        ":root{--a:10px;}.alt{--a:10px 20px;}.field{translate:var(--a) 5%;}",
        ":root{--x:10px;--y:var(--x, 10px 20px);}.field{translate:var(--y) 5%;}",
        ":root{--p:5%;}.field{translate:10px 20px calc(var(--p) + 1px);}",
        ":root{--xy:10px 20px;}.field{translate:var(--xy) var(--xy);}",
    ] {
        for profile in [Profile::Legacy, Profile::Uix1] {
            let err = compile(style, profile)
                .err()
                .unwrap_or_else(|| panic!("expected rejection in {profile:?}: {style}"));
            assert_eq!(err.code, "STYLE_VALUE", "{style}");
        }
    }

    // Valid static and variable `translate` usages continue to compile cleanly.
    for style in [
        ":root{--tx:10px;--ty:20px;}.field{translate:var(--tx) var(--ty);}",
        ":root{--px:10px;--pct:50%;}.field{translate:var(--px) var(--pct);}",
        ":root{--tx:10px;--ty:50%;--tz:4px;}.field{translate:var(--tx) var(--ty) var(--tz);}",
        ":root{--xy:10px 50%;--tz:4px;}.field{translate:var(--xy) var(--tz);}",
        ":root{--tx:10px;--tz:4px;}.field{translate:var(--tx) var(--tx, 50%) var(--tz, 8px);}",
        ":root{--tx:10px;}.field{translate:10px 20px calc(var(--tx) + 4px);}",
        ":root{--n:2;}.field{translate:10px 20px calc(var(--n) * 4px);}",
    ] {
        for profile in [Profile::Legacy, Profile::Uix1] {
            compile(style, profile).unwrap_or_else(|e| {
                panic!("expected valid translate in {profile:?}: {style}: {e}")
            });
        }
    }
}
