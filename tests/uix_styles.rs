use wodget::{
    check, css, parser,
    web::{self, profile::Profile},
};

fn compile(
    style: &str,
    profile: Profile,
) -> Result<wodget::artifacts::Artifacts, wodget::Diagnostic> {
    let program = parser::parse(&format!(
        r#"app "Styles"{{layout workspace;style{{{style}}}actor main{{view{{<p class="content">Text</p>}}}}}}"#
    ))?;
    let policy:check::Policy=serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap();
    Ok(web::emit(&check::check_profile(
        &program, &policy, profile,
    )?))
}

#[test]
fn uix_demo_chrome_uses_reserved_markers_and_declared_layout_names() {
    let source = r#"app "Chrome"{layout dashboard;style{.masthead ~ main button{pointer-events:none;}.dashboard .local{color:red;}}actor main{view{<p class="local">Text</p>}}}"#;
    let program = parser::parse(source).unwrap();
    let policy:check::Policy=serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap();
    for profile in [Profile::Legacy, Profile::Uix1] {
        let checked = check::check_profile(&program, &policy, profile).unwrap();
        let out = wodget::demo::emit(&checked);
        let html = &out.files["index.html"];
        assert_eq!(
            html.contains("class=\"masthead\""),
            profile == Profile::Legacy
        );
        assert_eq!(
            html.contains("class=\"lab-masthead\""),
            profile == Profile::Uix1
        );
        assert_eq!(
            html.contains("class=\"footer\""),
            profile == Profile::Legacy
        );
        assert_eq!(
            html.contains("class=\"lab-footer\""),
            profile == Profile::Uix1
        );
    }
    let program = parser::parse(&source.replace(".dashboard .local", ".dashboard:hover")).unwrap();
    assert_eq!(
        check::check_profile(&program, &policy, Profile::Uix1)
            .err()
            .unwrap()
            .code,
        "UIX_STYLE_HOST_SELECTOR"
    );
}

#[test]
fn selectors_cannot_enter_dynamic_host_structure() {
    for selector in [
        "main > div:focus-within ~ div button",
        ".workspace > div ~ div button",
        "*:focus-within",
        "main:hover",
        "div:focus-within",
        "[class]:hover",
        "[role=alert] ~ div button",
        "[id] ~ div",
        ":not(.author) ~ div",
        "div:not(.author) .target",
        ":root > .target",
        "* + .target",
        ".workspace:hover",
        "main.workspace",
        "[class='workspace other']",
        "[class=workspace] > .target",
        "body:focus-within .target",
        ".safe,main:focus-within",
        ".safe,div ~ .target",
    ] {
        let css = format!("{selector}{{color:red;}}");
        compile(&css, Profile::Legacy).unwrap();
        let error = compile(&css, Profile::Uix1).err().unwrap();
        assert_eq!(error.code, "UIX_STYLE_HOST_SELECTOR", "{selector}: {error}");
        assert!(error.range.is_some());
    }
    for selector in [
        ":root .target",
        "html body .target",
        ".workspace .target",
        "[class=workspace] .target",
        ".author > div:hover ~ div button",
        ".author:not(.other) ~ .target",
        "[class=author] + div button",
        "[data-selected=true] ~ .target",
        ".error ~ div button",
        "main",
        "*",
    ] {
        compile(&format!("{selector}{{color:red;}}"), Profile::Uix1).unwrap();
    }
}

#[test]
fn selector_lists_retain_legacy_admission_beyond_32_alternatives() {
    let selector = vec!["p"; 64].join(",");
    for profile in [Profile::Legacy, Profile::Uix1] {
        compile(&format!("{selector}{{color:red;}}"), profile).unwrap();
    }
}

#[test]
fn audited_color_mix_clamp_scrollbars_and_transitions() {
    for (property, valid, invalid) in [
        (
            "background",
            vec![
                "color-mix(in srgb,red,blue)",
                "color-mix(in srgb,red 20%,blue 30%)",
                "color-mix(in srgb,\tred\n20%,\rblue 30%)",
                "color-mix(in srgb,80% red,blue 80%)",
                "color-mix(in srgb,red 0%,blue)",
                "color-mix(in srgb,rgb(255 0 0 / .5) 50%,transparent)",
                "color-mix(in srgb,var(--ink, #6b4fbb) 14%,transparent)",
                "color-mix(in srgb,color-mix(in srgb,red,blue),white)",
            ],
            vec![
                "color-mix(in oklab,red,blue)",
                "color-mix(in srgb,red 0%,blue 0%)",
                "color-mix(in srgb,red 101%,blue)",
                "color-mix(in srgb,red -1%,blue)",
                "color-mix(in srgb,red,blue,green)",
                "color-mix(in srgb,red)",
                "color-mix(in srgb,red 20% 30%,blue)",
                "color-mix(in srgb,red 1,blue)",
                "color-mix(in srgb,var(--ink) 101%,blue)",
                "color-mix(in oklab,var(--ink),blue)",
                "color-mix(in srgb,red var(--weight),blue)",
                "color-mix(in srgb,var(--ink, url(x)),blue)",
            ],
        ),
        (
            "scrollbar-color",
            vec![
                "auto",
                "red transparent",
                "rgb(10 20 30) #fff",
                "color-mix(in srgb,red,blue) white",
                "var(--ink) transparent",
            ],
            vec![
                "red",
                "red blue green",
                "var(--ink) red blue",
                "var(--ink)",
                "thin",
                "url(x) red",
            ],
        ),
        (
            "-webkit-line-clamp",
            vec!["1", "2", "8", "none", "unset", "initial", "revert"],
            vec![
                "0",
                "9",
                "256",
                "-1",
                "+2",
                "1.5",
                "var(--lines)",
                "inherit",
            ],
        ),
        (
            "-webkit-box-orient",
            vec!["vertical"],
            vec!["horizontal", "var(--axis)", "inherit"],
        ),
        (
            "transition",
            vec![
                "background .15s,border-color .15s",
                "width .18s ease,margin-left .18s ease,padding .18s ease",
                "margin 2s linear -2s",
                "padding-left 100ms",
            ],
            vec![
                "all .2s",
                "background 2.01s",
                "margin-left 2001ms",
                "padding var(--duration)",
                "display .2s",
            ],
        ),
    ] {
        for value in valid {
            let css = format!(":root{{--ink:red;}}.content{{{property}:{value};}}");
            for profile in [Profile::Legacy, Profile::Uix1] {
                assert!(compile(&css, profile).is_ok(), "{property}:{value}");
            }
        }
        for value in invalid {
            assert!(
                css::parse(&format!(".content{{{property}:{value};}}"), 1, 1).is_err(),
                "{property}:{value}"
            );
        }
    }
    assert!(
        compile(
            ".content{border:1px solid color-mix(in srgb,red,blue);}",
            Profile::Uix1
        )
        .is_ok()
    );
    assert!(compile(".content{display:-webkit-box;-webkit-box-orient:vertical;-webkit-line-clamp:2;overflow:hidden;}", Profile::Uix1).is_ok());
    assert_eq!(
        compile(".content:empty{display:-webkit-box;}", Profile::Uix1)
            .err()
            .unwrap()
            .code,
        "UIX_STYLE_STATE"
    );
    assert!(css::parse(":root{--ink:color-mix(in oklab,var(--other),red);}", 1, 1).is_err());
    let mut nested = "red".to_string();
    for _ in 0..18 {
        nested = format!("color-mix(in srgb,{nested},blue)");
    }
    assert!(css::parse(&format!(".content{{color:{nested};}}"), 1, 1).is_err());
}

#[test]
fn transition_longhands_cannot_activate_native_all_across_selectors_or_media() {
    for css in [
        ".content{visibility:visible;transition-duration:1s;}.content.off{visibility:hidden;}",
        ".content{transition-delay:1s;}",
        ".content{transition-duration:0s;}",
        ".other{transition-property:opacity;}.content{transition-duration:1s;}",
        "@media print{.content{transition-property:opacity;}}.content{transition-duration:1s;}",
        ".content{transition-property:opacity;}@media screen{.content{transition-delay:1s;}}",
    ] {
        for profile in [Profile::Legacy, Profile::Uix1] {
            let error = compile(css, profile).err().unwrap();
            assert_eq!(error.code, "STYLE_TRANSITION_PROPERTY", "{css}");
            assert!(error.range.is_some());
        }
    }
    for css in [
        ".content{transition-property:opacity;transition-duration:1s;}",
        ".content{transition-delay:1s;transition-property:none;}",
        ".content{transition-duration:1s;transition:color .2s;}",
        ".content{transition-timing-function:linear;}",
        ".content{transition:opacity .2s;}@media print{.content{transition-property:none;transition-delay:0s;transition-duration:0s;}}",
    ] {
        for profile in [Profile::Legacy, Profile::Uix1] {
            assert!(compile(css, profile).is_ok(), "{css}");
        }
    }
}

#[test]
fn required_presentation_property_matrix() {
    for (property, valid, invalid) in [
        (
            "visibility",
            vec!["visible", "hidden", "collapse"],
            vec!["none", "concealed"],
        ),
        (
            "pointer-events",
            vec!["auto", "none"],
            vec!["all", "visiblePainted"],
        ),
        (
            "font-style",
            vec!["normal", "italic"],
            vec!["oblique", "italic 12deg"],
        ),
        (
            "vertical-align",
            vec![
                "baseline",
                "top",
                "middle",
                "bottom",
                "text-top",
                "text-bottom",
            ],
            vec!["super", "3px"],
        ),
        (
            "overflow-wrap",
            vec!["normal", "anywhere", "break-word"],
            vec!["break-all"],
        ),
        (
            "word-break",
            vec!["normal", "break-all", "keep-all"],
            vec!["anywhere"],
        ),
        (
            "list-style-type",
            vec!["none", "disc", "decimal", "upper-roman", "lower-alpha"],
            vec!["symbols(x)", "url(x)"],
        ),
        (
            "list-style-position",
            vec!["inside", "outside"],
            vec!["middle"],
        ),
        (
            "list-style",
            vec!["none", "decimal inside", "outside square"],
            vec!["none disc", "inside outside", "circle url(x)"],
        ),
        (
            "aspect-ratio",
            vec!["auto", "1", "16 / 9", "auto 4/3"],
            vec!["0", "1/0", "-1", "1/2/3", "10001"],
        ),
        (
            "object-fit",
            vec!["fill", "contain", "cover", "none", "scale-down"],
            vec!["stretch"],
        ),
        (
            "object-position",
            vec![
                "center",
                "top left",
                "50% 25%",
                "left 2px bottom 3px",
                "right bottom",
            ],
            vec!["left right", "top 2px", "left 2px top", "2px bottom 3px"],
        ),
        (
            "grid-template-areas",
            vec!["none", r#""a a" "b c""#, r#""a ." "a ..""#],
            vec![r#""a a" "a b""#, r#""a b" "a""#, r#""auto""#, r#""a" bad"#],
        ),
        (
            "grid-area",
            vec!["content", "sidebar", "auto"],
            vec!["none", "span", "1 / 2"],
        ),
        (
            "text-decoration-line",
            vec!["none", "underline overline", "line-through"],
            vec!["none underline", "underline underline", "blink"],
        ),
        (
            "text-decoration-style",
            vec!["solid", "double", "dotted", "dashed", "wavy"],
            vec!["raised"],
        ),
        (
            "text-decoration-color",
            vec!["red", "#1234", "rgb(10 20 30 / .5)"],
            vec!["url(x)", "rgb(1,,2)"],
        ),
        (
            "text-decoration-thickness",
            vec!["auto", "from-font", "2px", "5%"],
            vec!["-1px", "1fr"],
        ),
        (
            "text-underline-offset",
            vec!["auto", "3px", "-1px"],
            vec!["normal", "2fr"],
        ),
        (
            "text-decoration",
            vec![
                "underline wavy red 2px",
                "overline underline",
                "none",
                "red double",
            ],
            vec!["underline none", "solid dashed", "red blue"],
        ),
        (
            "transition",
            vec![
                "none",
                "opacity .2s ease",
                "transform 2s cubic-bezier(.1,-2,.8,3) -1s",
                "width 2000ms, color .1s steps(2,jump-none)",
            ],
            vec![
                "all .2s",
                "display .1s",
                "opacity 2.001s",
                "opacity -1s",
                "opacity 1s 1s 1s",
                "opacity 1s -2001ms",
                "opacity var(--time)",
            ],
        ),
        (
            "transition-property",
            vec!["none", "opacity,transform", "width,background-color"],
            vec![
                "all",
                "display",
                "visibility",
                "pointer-events",
                "opacity,none",
            ],
        ),
        (
            "transition-duration",
            vec!["0s", ".25s,2000ms"],
            vec!["0", "-1ms", "2001ms", "2.01s"],
        ),
        (
            "transition-delay",
            vec!["0s", "-2s,2000ms"],
            vec!["-2001ms", "2.1s"],
        ),
        (
            "transition-timing-function",
            vec!["linear,ease", "cubic-bezier(0,-2,1,2)", "steps(1,end)"],
            vec![
                "cubic-bezier(-.1,0,1,1)",
                "steps(0)",
                "steps(1,jump-none)",
                "steps(129)",
            ],
        ),
    ] {
        for value in valid {
            assert!(css::property(property, value).is_ok(), "{property}:{value}");
        }
        for value in invalid {
            assert!(
                css::property(property, value).is_err(),
                "{property}:{value}"
            );
        }
    }
    for value in [
        format!("\"{}\"", vec!["a"; 17].join(" ")),
        vec!["\"a\""; 17].join(" "),
    ] {
        assert!(css::property("grid-template-areas", &value).is_err());
    }
}

#[test]
fn audited_font_shorthand_and_print_units_keep_bounded_native_grammar() {
    for value in [
        "13px/1.45 system-ui, sans-serif",
        "11px / 1.6 ui-monospace, monospace",
        "italic 600 10pt/1.45 Georgia, serif",
        "bold italic 1rem normal-font",
        "normal normal 1em/normal 'Demo Font', serif",
        "0/0 serif",
        "inherit",
        "12px 'inherit'",
        "12px system-ui",
        "12px/18px serif",
    ] {
        assert!(css::property("font", value).is_ok(), "{value}");
    }
    for value in [
        "caption",
        "icon",
        "12px",
        "12px/1.5",
        "12px/ serif",
        "serif 12px",
        "italic italic 12px serif",
        "bold 600 12px serif",
        "normal normal normal 12px serif",
        "12px/1.2/2 serif",
        "-12px serif",
        "10001px serif",
        "12px/-1 serif",
        "12px inherit",
        "12px serif, inherit",
        "12px url(font.woff2)",
        "12px ,serif",
        "12px serif; color:red",
        "12px/10001 serif",
        "12px 123",
        "12px \"\"",
        "12px \"A\" \"B\"",
        "12px Inherit",
        "12px initial other",
    ] {
        assert!(css::property("font", value).is_err(), "{value}");
    }
    for family in ["\"A\" \"B\"", "serif, inherit", "Initial other", "default"] {
        assert!(css::property("font-family", family).is_err(), "{family}");
    }
    for unit in ["pt", "pc", "in", "cm", "mm", "q"] {
        assert!(css::property("width", &format!("2{unit}")).is_ok());
        assert!(css::property("font", &format!("10{unit}/1.5 serif")).is_ok());
        assert!(css::property("padding", &format!("-1{unit}")).is_err());
        assert!(css::property("width", &format!("10001{unit}")).is_err());
    }
    let style = ":root{--font:system-ui,sans-serif;}body{font:13px/1.45 var(--font);}button{font:inherit;}@media print{.content{font:10pt/1.45 Georgia,serif;padding:6pt;width:174mm;}}";
    let legacy = compile(style, Profile::Legacy).unwrap();
    let native = compile(style, Profile::Uix1).unwrap();
    assert_eq!(legacy.files["app.css"], native.files["app.css"]);
    assert!(native.files["app.css"].contains("font:13px/1.45 var(--font)"));
}

#[test]
fn audited_layout_and_print_property_matrix() {
    let grouped = ":root{--bar-h:40px;--button-h:28px;}.content{margin-top:calc((var(--bar-h) - var(--button-h)) / 2);}";
    assert!(compile(grouped, Profile::Uix1).is_ok());
    for value in [
        "calc((var(--x) + url(x)))",
        "calc((var(--x))",
        "calc(var(--x)))",
        "calc(())",
    ] {
        assert!(css::property("margin-top", value).is_err(), "{value}");
    }
    assert!(
        css::property(
            "margin-top",
            &format!("calc({}var(--x){})", "(".repeat(18), ")".repeat(18))
        )
        .is_err()
    );
    for (keys, valid, invalid) in [
        (
            vec!["padding-inline", "padding-block"],
            vec!["0", "4px 6mm"],
            vec!["-1px", "auto", "1px 2px 3px"],
        ),
        (
            vec![
                "padding-inline-start",
                "padding-inline-end",
                "padding-block-start",
                "padding-block-end",
            ],
            vec!["0", "4px"],
            vec!["-1px", "auto", "1px 2px"],
        ),
        (
            vec![
                "margin-inline",
                "margin-block",
                "inset-inline",
                "inset-block",
            ],
            vec!["auto", "-4px 6px"],
            vec!["1px 2px 3px", "-10001px", "none"],
        ),
        (
            vec![
                "margin-inline-start",
                "margin-inline-end",
                "margin-block-start",
                "margin-block-end",
                "inset-inline-start",
                "inset-inline-end",
                "inset-block-start",
                "inset-block-end",
            ],
            vec!["auto", "-4px"],
            vec!["1px 2px", "none"],
        ),
        (
            vec!["border-block", "border-inline"],
            vec!["1px solid #123", "none", "0"],
            vec!["auto", "1px solid"],
        ),
        (
            vec![
                "border-left-color",
                "border-right-color",
                "border-top-color",
            ],
            vec!["#123", "transparent"],
            vec!["auto", "url(x)"],
        ),
        (
            vec!["caret-color"],
            vec!["auto", "#123"],
            vec!["none", "url(x)"],
        ),
        (
            vec![
                "border-top-left-radius",
                "border-top-right-radius",
                "border-bottom-left-radius",
                "border-bottom-right-radius",
            ],
            vec!["0", "4px 6px"],
            vec!["-1px", "4px/6px", "1px 2px 3px"],
        ),
        (
            vec!["word-wrap"],
            vec!["normal", "break-word", "anywhere"],
            vec!["break-all"],
        ),
        (vec!["direction"], vec!["rtl", "ltr"], vec!["auto"]),
        (
            vec!["text-indent"],
            vec!["0", "-10px", "5%"],
            vec!["10px hanging", "auto"],
        ),
        (
            vec!["text-wrap"],
            vec!["wrap", "nowrap", "balance"],
            vec!["break-word"],
        ),
        (
            vec!["font-variant-numeric"],
            vec![
                "normal",
                "tabular-nums",
                "proportional-nums",
                "lining-nums",
                "oldstyle-nums",
            ],
            vec!["tabular-nums proportional-nums", "none"],
        ),
        (vec!["table-layout"], vec!["auto", "fixed"], vec!["none"]),
        (
            vec!["break-before", "break-after"],
            vec![
                "auto",
                "avoid",
                "page",
                "avoid-page",
                "left",
                "right",
                "column",
                "avoid-column",
            ],
            vec!["always", "none"],
        ),
        (
            vec!["break-inside"],
            vec!["auto", "avoid", "avoid-page", "avoid-column"],
            vec!["page", "left", "none"],
        ),
        (
            vec!["print-color-adjust"],
            vec!["economy", "exact"],
            vec!["preserve"],
        ),
        (
            vec!["scrollbar-width"],
            vec!["auto", "thin", "none"],
            vec!["10px"],
        ),
        (
            vec!["overscroll-behavior"],
            vec!["auto", "contain none", "none auto"],
            vec!["auto none contain", "scroll"],
        ),
        (
            vec!["appearance"],
            vec!["auto", "none", "base-select"],
            vec!["base-input", "textfield"],
        ),
        (
            vec!["field-sizing"],
            vec!["fixed", "content"],
            vec!["auto", "content fixed"],
        ),
        (
            vec!["letter-spacing"],
            vec!["normal", "-1.5px"],
            vec!["auto", "-10001px"],
        ),
        (
            vec!["margin"],
            vec!["0 -24px", "-6px 0 12px", "auto -1px auto 0"],
            vec!["0 0 0 0 0", "-10001px"],
        ),
        (
            vec!["font-size"],
            vec!["calc(1.375rem + 1.5vw)", "clamp(1rem, 2vw, 2rem)"],
            vec!["calc(1px + )", "1rem + 1vw"],
        ),
        (
            vec!["top", "left", "right", "bottom"],
            vec!["calc(100% + 8px)", "-100px"],
            vec!["100% + 8px", "calc(100% / 0)"],
        ),
        (
            vec!["width"],
            vec!["min(540px, 100vw - 32px)"],
            vec!["min(540px, 100vw - )", "min(100vw -32px, 540px)"],
        ),
    ] {
        for key in keys {
            for value in &valid {
                assert!(css::property(key, value).is_ok(), "{key}:{value}");
            }
            for value in &invalid {
                assert!(css::property(key, value).is_err(), "{key}:{value}");
            }
        }
    }
    for unit in ["dvw", "dvh", "svw", "svh", "lvw", "lvh"] {
        assert!(css::property("height", &format!("65{unit}")).is_ok());
        assert!(css::property("height", &format!("10001{unit}")).is_err());
    }
    for display in [
        "table",
        "inline-table",
        "table-row-group",
        "table-header-group",
        "table-footer-group",
        "table-row",
        "table-column-group",
        "table-column",
        "table-cell",
        "table-caption",
    ] {
        let rule = format!(".content{{display:{display};}}");
        let legacy = compile(&rule, Profile::Legacy).unwrap();
        assert_eq!(
            legacy.files["app.css"],
            compile(&rule, Profile::Uix1).unwrap().files["app.css"]
        );
        assert_eq!(
            compile(
                &format!(".content:empty{{display:{display};}}"),
                Profile::Uix1
            )
            .err()
            .unwrap()
            .code,
            "UIX_STYLE_STATE"
        );
    }
    for media in [
        "screen",
        "only screen",
        "print",
        "only print and (min-width:10cm)",
        "(hover:hover)",
        "(hover:none)",
        "only screen and (max-width:700px)",
    ] {
        let style = format!("@media {media}{{.content{{color:red;}}}}");
        assert!(compile(&style, Profile::Uix1).is_ok(), "{media}");
    }
    for media in [
        "only (hover:hover)",
        "only speech",
        "only screen or print",
        "screen and (hover:yes)",
    ] {
        assert!(
            css::parse(&format!("@media {media}{{.content{{color:red;}}}}"), 1, 1).is_err(),
            "{media}"
        );
    }
}

#[test]
fn selectors_parse_balanced_functions_and_reject_unbounded_or_ambiguous_forms() {
    for selector in [
        "#content > .row:nth-child(2n + 1)",
        ".x:not(:disabled)",
        ".x:not([aria-selected='true'])",
        ":root .a:first-of-type + .b:last-of-type",
        "input:placeholder-shown",
        "input:required:invalid:read-only",
        "*:root",
        "dialog::backdrop",
    ] {
        assert!(css::validate_selector(selector).is_ok(), "{selector}");
    }
    for selector in [
        ".x:not(.a .b)",
        ".x:not(.a:hover)",
        ".x:not(:not(.a))",
        ".x:not(.a,.b)",
        ".x:nth-child(2 n)",
        ".x:nth-child(2n of .a)",
        ".x:nth-child(2147483647)",
        ".x:nth-child(-2147483648)",
        ".x > > .y",
        "dialog::backdrop .x",
        ".x:has(.y)",
        ".x:nth-child()",
    ] {
        assert!(css::validate_selector(selector).is_err(), "{selector}");
    }
}

#[test]
fn profile_host_and_availability_gates_preserve_app_wide_css() {
    for selector in [
        "[data-compartment=main] .content",
        "[data-secret]",
        "[id=app]",
        "[ID=\"app\"]",
        "[id='flow-inspector']",
        "[id=lab-layer]",
        "[class=lab-drag-layer]",
        "[class='other lab-drag-layer extra']",
        ":not([class=\"lab-drag-layer\"])",
        ":not([id='app'])",
        ":root.dark .content",
        "body[hidden]",
        ".lab-drag-layer",
        "[data-ifc-owned]",
        "[data-ready]",
        "#app",
        ":not([data-compartment])",
    ] {
        let style = format!("{selector}{{color:red;}}");
        assert!(compile(&style, Profile::Legacy).is_ok(), "{selector}");
        assert_eq!(
            compile(&style, Profile::Uix1).err().unwrap().code,
            "UIX_STYLE_HOST_SELECTOR",
            "{selector}"
        );
    }
    for selector in [
        ".x:invalid",
        ".x:not(:checked)",
        ".x:nth-child(odd)",
        ".x:first-of-type",
        ".x:placeholder-shown",
        ".x:required",
        ".x:read-only",
    ] {
        assert_eq!(
            compile(&format!("{selector}{{display:none;}}"), Profile::Uix1)
                .err()
                .unwrap()
                .code,
            "UIX_STYLE_STATE",
            "{selector}"
        );
        assert!(compile(&format!("{selector}{{color:red;}}"), Profile::Uix1).is_ok());
    }
    for value in ["var(--display)", "inherit", "initial", "unset", "revert"] {
        let style = format!(":root{{--display:block;}}.content{{display:{value};}}");
        assert!(compile(&style, Profile::Legacy).is_ok());
        assert_eq!(
            compile(&style, Profile::Uix1).err().unwrap().code,
            "UIX_STYLE_AVAILABILITY"
        );
    }
    let style = ":root{--accent:#123;color-scheme:light dark;}html,body{margin:0;} :root .content{color:var(--accent);transition:color .2s;} @media print{.content{display:none;}}";
    let legacy = compile(style, Profile::Legacy).unwrap();
    let native = compile(style, Profile::Uix1).unwrap();
    assert_eq!(legacy.files["app.css"], native.files["app.css"]);
    assert!(native.files["features.json"].contains("UIX-14.v1"));
    assert!(!legacy.files["features.json"].contains("UIX-14.v1"));
}
