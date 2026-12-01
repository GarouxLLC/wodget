use wodget::{check::Policy, compile, css};

fn admit(source: &str) -> bool {
    css::parse(source, 1, 1)
        .and_then(|styles| css::validate(&styles))
        .is_ok()
}

#[test]
fn native_theme_media_and_overlay_values_preserve_order() {
    let source = r#":root { --panel:#fff; --ink:#333; --shadow:0 2px 4px rgba(0, 0, 0, 0.04), 0 8px 24px rgba(0, 0, 0, 0.08); }
      @media (prefers-color-scheme: dark) { :root { --panel:#1b1b1b; --ink:#ebebeb; } }
      .drawer { position:fixed; top:8px; right:8px; bottom:8px; width:min(520px, calc(100vw - 16px)); background:var(--panel); color:var(--ink); box-shadow:var(--shadow); z-index:41; font-family:'Segoe UI', system-ui, sans-serif; }
      @media (max-width: 760px) { .drawer { width:calc(100vw - 16px); } @media (orientation: landscape) { .drawer { top:0; } } }
      .drawer > p:last-child { margin-bottom:0; }
      .tab[aria-selected='true'] { border-bottom:2px solid var(--ink); }
    "#;
    let styles = css::parse(source, 4, 3).unwrap();
    css::validate(&styles).unwrap();
    assert_eq!(styles[1].media, ["(prefers-color-scheme: dark)"]);
    assert_eq!(
        styles[4].media,
        ["(max-width: 760px)", "(orientation: landscape)"]
    );
    let policy: Policy = serde_json::from_str(r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#).unwrap();
    let app = format!(
        r#"app "CSS" {{layout workspace;style{{{source}}} actor main{{view{{<p>CSS</p>}}}}}}"#
    );
    let out = compile(&app, &policy).unwrap();
    assert!(
        out.files["app.css"]
            .contains("@media (max-width: 760px){@media (orientation: landscape){.drawer{top:0;}")
    );
    assert!(out.files["app.css"].contains("font-family:'Segoe UI', system-ui, sans-serif;"));
}

#[test]
fn css_variables_cannot_hide_network_or_unbounded_expansion() {
    for source in [
        ":root {--x:url(https://example.test);} .x{background:var(--x);}",
        ":root {--x:image-set('https://example.test');}",
        ":root {--x:var(--y);--y:var(--x);}",
        ".x{color:var(--missing);}",
        "@import 'theme.css';",
        "@font-face {font-family:Local;src:url(x);}",
        "@media (unknown: 10px){.x{color:red;}}",
        "@media (max-width:50%){.x{color:red;}}",
        ".x{color:red!important;}",
        ".x{font-family:'safe; } body {';}",
        ":root{--n:1fr;} .x{grid-template-columns:repeat(999999,var(--n));}",
        ".x{color:r\\65 d;}",
        ".x{color:rgb(0, 0, 0;}",
        ".x{position:fixed;behavior:var(--x);--x:initial;}",
    ] {
        assert!(!admit(source), "{source}");
    }
    assert!(admit(":root{--x:#fff;} .x{color:var(--x,#000);}"));
    let nested = format!(
        "{} .x{{color:red;}} {}",
        "@media (max-width:1px){".repeat(9),
        "}".repeat(9)
    );
    assert!(!admit(&nested));
    let mut doubling = String::from(":root{--v0:red;");
    for n in 1..20 {
        doubling.push_str(&format!("--v{n}:var(--v{}) var(--v{});", n - 1, n - 1));
    }
    doubling.push('}');
    assert!(!admit(&doubling));
}

#[test]
fn css_bounds_apply_across_separate_source_blocks() {
    let mut styles = Vec::new();
    for _ in 0..513 {
        styles.extend(css::parse(".x{color:red;}", 1, 1).unwrap());
    }
    assert!(css::validate(&styles).is_err());
    assert!(css::parse(".x { font-family:'quoted /* text */'; }", 1, 1).is_err());
    assert!(admit(
        "/* } { */ .x {color:red; /* braces } ignored */ color:blue;}"
    ));
}

#[test]
fn grid_track_grammar_distinguishes_lengths_flex_and_auto_repeat() {
    for value in [
        "minmax(1fr, 100px)",
        "fit-content(1fr)",
        "min(1fr, 20px)",
        "repeat(auto-fit, 1fr)",
        "1fr repeat(auto-fill, 100px)",
        "repeat(auto-fit, 100px) repeat(auto-fill, 100px)",
        "minmax(minmax(0,1fr),1fr)",
    ] {
        assert!(
            css::property("grid-template-columns", value).is_err(),
            "{value}"
        );
    }
    for value in [
        "minmax(min(100%, 320px), 1fr)",
        "repeat(auto-fit, minmax(140px, 1fr))",
        "repeat(3, 1fr)",
        "fit-content(200px)",
        "100px repeat(auto-fill, minmax(0, 1fr))",
    ] {
        assert!(
            css::property("grid-template-columns", value).is_ok(),
            "{value}"
        );
    }
    assert!(css::property("grid-auto-columns", "repeat(2, 1fr)").is_err());
}

#[test]
fn color_and_visual_function_grammars_reject_malformed_values() {
    for value in [
        "rgba(0,,0,0.2)",
        "rgb(1deg,2,3)",
        "hsl(120,50,50)",
        "rgb(1,2%,3)",
        "rgb(1 2 3 /)",
    ] {
        assert!(css::property("color", value).is_err(), "{value}");
    }
    for value in [
        "rgba(0, 0, 0, 0.25)",
        "rgb(10% 20% 30% / 50%)",
        "hsl(120deg 50% 30%)",
    ] {
        assert!(css::property("color", value).is_ok(), "{value}");
    }
    assert!(css::property("transform", "translateX(-50%) rotate(1.5deg)").is_ok());
    assert!(css::property("filter", "saturate(0.8) brightness(0.85) contrast(1.2)").is_ok());
    assert!(css::property("filter", "url(external.svg)").is_err());
}
