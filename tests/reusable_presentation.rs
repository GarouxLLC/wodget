use wodget::{artifacts::Artifacts, check, css, parser, web};

fn compile(
    style: &str,
    view: &str,
    profile: web::profile::Profile,
) -> Result<Artifacts, wodget::Diagnostic> {
    let program = parser::parse(&format!(
        r#"app "Presentation" {{layout workspace;style{{{style}}}actor main{{view{{{view}}}}}}}"#
    ))?;
    let policy = serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap();
    Ok(web::emit(&check::check_profile(
        &program, &policy, profile,
    )?))
}
const VIEW: &str =
    r#"<p class="sample"><s>Superseded</s><del>Removed</del><ins>Added</ins><kbd>Enter</kbd></p>"#;
const STYLE: &str = r#"
@keyframes accent {from {color:red;background-color:white;} 50%,to {color:blue;background-color:white;}}
.sample {animation:accent 1s linear infinite alternate;}
.sample::selection {color:white;background-color:blue;}
.sample::before {content:"→ ";color:red;}
.sample::after {content:' ✓';color:green;}
@media (prefers-reduced-motion:reduce) {.sample {animation:none;}}
"#;

#[test]
fn paint_only_contexts_reject_variables_inside_color_mix() {
    for paint in [
        "color-mix(in srgb,var(--ink),blue)",
        "color-mix(in srgb,var(--ink,red),blue)",
        "color-mix(in srgb,color-mix(in srgb,var(--ink),blue),white)",
    ] {
        for rule in [
            format!(".sample::selection{{color:{paint};}}"),
            format!(
                "@keyframes accent{{from{{color:{paint};}}to{{color:blue;}}}}.sample{{animation:accent 1s;}}"
            ),
        ] {
            let styles = format!(".sample{{--ink:red;}}{rule}");
            assert!(
                compile(&styles, VIEW, web::profile::Profile::Uix1).is_err(),
                "{styles}"
            );
        }
    }
}

#[test]
fn reusable_presentation_elements_and_scoped_css_compile() {
    let out = compile(STYLE, VIEW, web::profile::Profile::Uix1).unwrap();
    let css = &out.files["app.css"];
    assert_eq!(css.matches("@keyframes ifc-animation-accent{").count(), 1);
    assert!(css.contains("animation:ifc-animation-accent 1s linear infinite alternate;"));
    assert!(css.contains("@media (prefers-reduced-motion:reduce){.sample{animation:none;}"));
    assert!(css.contains("content:\"→ \";"));
    assert!(out.files["ir.json"].contains("\"tag\": \"kbd\""));
}

#[test]
fn presentation_formatting_is_idempotent_and_preserves_ast() {
    let source =
        format!(r#"app "Styles"{{layout workspace;style{{{STYLE}}}actor main{{view{{{VIEW}}}}}}}"#);
    let formatted = wodget::language::formatter::format(&source).unwrap();
    assert_eq!(
        wodget::language::formatter::format(&formatted).unwrap(),
        formatted
    );
    let a = parser::parse(&source).unwrap();
    let b = parser::parse(&formatted).unwrap();
    assert_eq!(a.styles.len(), b.styles.len());
    for (a, b) in a.styles.iter().zip(&b.styles) {
        assert_eq!(
            (&a.selector, &a.keyframes, &a.properties, &a.media),
            (&b.selector, &b.keyframes, &b.properties, &b.media)
        );
    }
}

#[test]
fn content_is_literal_and_only_generated_elements_may_use_it() {
    for value in [
        "attr(title)",
        "url(a)",
        "counter(section)",
        "var(--label)",
        "inherit",
        "\"a\" \"b\"",
        "'a\nb'",
    ] {
        assert!(
            compile(
                &format!(".sample::before{{content:{value};}}"),
                VIEW,
                web::profile::Profile::Uix1
            )
            .is_err(),
            "{value}"
        );
    }
    for selector in [".sample", ".sample::selection", ".sample::before,.other"] {
        assert!(
            compile(
                &format!("{selector}{{content:'a';}}"),
                VIEW,
                web::profile::Profile::Uix1
            )
            .is_err(),
            "{selector}"
        );
    }
}

#[test]
fn animation_rejects_unadmitted_properties_and_dynamic_values() {
    for declaration in [
        "opacity:2",
        "transform:inherit",
        "width:0",
        "display:none",
        "pointer-events:none",
        "visibility:hidden",
        "content:'hidden'",
        "color:var(--ink)",
        "background-color:inherit",
        "--ink:red",
    ] {
        let style =
            format!("@keyframes test{{from{{{declaration};}}}}.sample{{animation:test 1s;}}");
        assert!(
            compile(&style, VIEW, web::profile::Profile::Uix1).is_err(),
            "{declaration}"
        );
    }
    for style in [
        ".sample::selection{display:none;}",
        ".sample::selection{color:var(--ink);}",
        ".sample::selection{background:url(x);}",
        ".sample::before > .child{color:red;}",
        ".sample::before:hover{color:red;}",
        ".sample::selection::after{color:red;}",
        "main::selection{color:red;}",
        ".workspace::before{content:'host';}",
        "@keyframes test{to{color:red;}}.sample,p{animation:test 1s;}",
        "@keyframes test{101%{color:red;}}",
        "@keyframes test{50%{color:red;}@media (max-width:1px){to{color:blue;}}}",
        "@keyframes test{}",
        "@keyframes test{to{color:red;}}@keyframes test{to{color:blue;}}",
        "@keyframes test{to{color:red;}}}style{@keyframes test{to{color:blue;}}",
        ".sample{animation:missing 1s;}",
        ".sample{animation-name:var(--name);}",
        "@keyframes ifc-host{to{color:red;}}",
    ] {
        assert!(
            compile(style, VIEW, web::profile::Profile::Uix1).is_err(),
            "{style}"
        );
    }
}

#[test]
fn new_presentation_requires_uix_and_rejects_url_attributes() {
    assert_eq!(
        compile(STYLE, "<p>Text</p>", web::profile::Profile::Legacy)
            .err()
            .unwrap()
            .code,
        "UIX_STYLE_PROFILE"
    );
    for tag in ["s", "del", "ins", "kbd"] {
        assert!(
            compile(
                "",
                &format!("<{tag}>Text</{tag}>"),
                web::profile::Profile::Legacy
            )
            .is_err()
        );
        assert!(
            compile(
                "",
                &format!("<{tag} cite=\"https://example.invalid\">Text</{tag}>"),
                web::profile::Profile::Uix1
            )
            .is_err()
        );
    }
}

#[test]
fn animation_longhands_and_nested_media_are_preserved() {
    let style = "@media (min-width:1px){@keyframes tint{0%{color:red;}100%{color:blue;}}}.sample{animation-name:tint;animation-duration:1s;animation-delay:-1s;animation-iteration-count:2;animation-direction:alternate;animation-fill-mode:both;animation-play-state:paused;animation-timing-function:steps(2,end);}";
    let out = compile(style, VIEW, web::profile::Profile::Uix1).unwrap();
    assert!(out.files["app.css"].contains("@media (min-width:1px){@keyframes ifc-animation-tint"));
    assert!(out.files["app.css"].contains("animation-name:ifc-animation-tint;"));
    assert!(
        css::parse(style, 1, 1)
            .and_then(|styles| css::validate(&styles))
            .is_ok()
    );
}

#[test]
fn content_and_animation_lexical_boundaries() {
    for time in ["1.s", "1.ms", ".s", "1..0s"] {
        let style = format!(
            "@keyframes accent{{from{{color:red;}}to{{color:blue;}}}}.sample{{animation:accent {time};}}"
        );
        assert!(
            compile(&style, VIEW, web::profile::Profile::Uix1).is_err(),
            "{time}"
        );
    }
    assert!(
        compile(
            "@keyframes accent{1.%{color:red;}}",
            VIEW,
            web::profile::Profile::Uix1
        )
        .is_err()
    );
    for text in ["</style>", "\u{061c}", "\u{200e}", "\u{202e}", "\u{2066}"] {
        assert!(
            compile(
                &format!(".sample::before{{content:\"{text}\";}}"),
                VIEW,
                web::profile::Profile::Uix1
            )
            .is_err()
        );
    }
    for time in ["1s", ".5s", "0.5ms"] {
        compile(&format!("@keyframes accent{{from{{color:red;}}to{{color:blue;}}}}.sample{{animation:accent {time};}}"),VIEW,web::profile::Profile::Uix1).unwrap();
    }
}

#[test]
fn generated_content_uses_a_closed_visible_repertoire() {
    for value in [
        "\u{3164}",
        "\u{ffa0}",
        "\u{115f}",
        "\u{1160}",
        "Résumé 版本",
        "\u{200b}",
        "\u{feff}",
        "\u{200d}",
        "\u{2060}",
        "\u{202e}",
        "</style>",
        "\u{061c}",
        "\u{2069}",
    ] {
        assert!(
            compile(
                &format!(".sample::before{{content:\"{value}\";}}"),
                VIEW,
                web::profile::Profile::Uix1
            )
            .is_err(),
            "{value:?}"
        );
    }
    for value in ["Status: done!", "→ ✓ •", "— …"] {
        compile(
            &format!(".sample::before{{content:\"{value}\";}}"),
            VIEW,
            web::profile::Profile::Uix1,
        )
        .unwrap();
    }
}

#[test]
fn motion_uses_checked_literals_and_new_ir() {
    for declaration in [
        "opacity:0",
        "opacity:.5",
        "transform:scale(0)",
        "transform:translateX(10px)",
    ] {
        let style =
            format!("@keyframes motion{{to{{{declaration};}}}}.sample{{animation:motion 1s;}}");
        let out = compile(&style, VIEW, web::profile::Profile::Uix1).unwrap();
        let ir: serde_json::Value = serde_json::from_str(&out.files["ir.json"]).unwrap();
        assert_eq!(ir["schema_version"], 48);
    }
    for declaration in [
        "opacity:inherit",
        "opacity:var(--x)",
        "transform:var(--x)",
        "transform:url(x)",
    ] {
        let style =
            format!("@keyframes motion{{to{{{declaration};}}}}.sample{{animation:motion 1s;}}");
        assert!(
            compile(&style, VIEW, web::profile::Profile::Uix1).is_err(),
            "{declaration}"
        );
    }
    for style in [
        "@keyframes motion{to{opacity:0;}}.sample:hover{animation:motion 1s;}",
        "@keyframes unused{to{opacity:0;}}@keyframes tint{to{color:red;}}.sample:hover{animation:tint 1s;}",
        "@keyframes motion{to{opacity:0;}}.sample:focus-within{animation:motion 1s;}",
    ] {
        compile(style, VIEW, web::profile::Profile::Uix1).unwrap();
    }
}
