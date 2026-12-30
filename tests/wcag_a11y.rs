use std::collections::BTreeMap;
use wodget::{
    Severity,
    analysis::a11y::{ALL_RULES, Tier2BrowserReport, Tier2CheckStatus, WcagLedger, analyse_ast},
    check::{CheckOptions, Policy, check_profile_with_options},
    modules, parser,
    web::profile::Profile,
};

/// Valid synthetic JPEG fixture for bundled image asset tests.
fn tiny_png() -> Vec<u8> {
    include_bytes!("../fixtures/uix-assets/synthetic.jpg").to_vec()
}

fn check_linked_with_png(
    source: &str,
    actors: &[&str],
    require_wcag_aa: bool,
) -> Result<(Vec<wodget::Diagnostic>, WcagLedger), wodget::Diagnostic> {
    let policy = policy_for(actors);
    let sources = BTreeMap::from([("app.wodget".to_owned(), source.to_owned())]);
    let snapshots = BTreeMap::from([("hero.jpg".to_owned(), tiny_png())]);
    let linked = modules::link("app.wodget", &sources)?.with_asset_snapshots(&snapshots)?;
    let checked = linked.check_profile_with_options(
        &policy,
        Profile::Uix1,
        CheckOptions {
            strict_css: false,
            require_wcag_aa,
        },
    )?;
    Ok((checked.warnings.clone(), checked.a11y_ledger().clone()))
}

fn policy_for(actors: &[&str]) -> Policy {
    let mut map = serde_json::Map::new();
    for &a in actors {
        map.insert(a.into(), serde_json::json!({"reads": [], "uses": []}));
    }
    Policy::from_value(serde_json::json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "actors": map
    }))
    .expect("valid policy")
}

fn check_default(source: &str, actors: &[&str]) -> (Vec<wodget::Diagnostic>, WcagLedger) {
    let policy = policy_for(actors);
    let program = parser::parse(source).expect("parse program");
    let checked = check_profile_with_options(
        &program,
        &policy,
        Profile::Uix1,
        CheckOptions {
            strict_css: false,
            require_wcag_aa: false,
        },
    )
    .expect("default mode must emit warnings without breaking existing apps");
    (checked.warnings.clone(), checked.a11y_ledger().clone())
}

fn check_strict_wcag(source: &str, actors: &[&str]) -> Result<WcagLedger, wodget::Diagnostic> {
    let policy = policy_for(actors);
    let program = parser::parse(source).expect("parse program");
    let checked = check_profile_with_options(
        &program,
        &policy,
        Profile::Uix1,
        CheckOptions {
            strict_css: false,
            require_wcag_aa: true,
        },
    )?;
    Ok(checked.a11y_ledger().clone())
}

#[test]
fn rule_01_img_alt_positive_and_negative() {
    // Negative 1: empty alt="" without decorative aria-hidden="true".
    let bad_empty_alt = r#"
app "ImgAlt" {
  asset hero: image from "./hero.jpg";
  layout workspace;
  actor main {
    view {
      <h1>Gallery</h1>
      <img src={hero} alt="">
    }
  }
}
"#;
    let (warnings, ledger) =
        check_linked_with_png(bad_empty_alt, &["main"], false).expect("default mode emits warning");
    let w = warnings
        .iter()
        .find(|d| d.code == "A11Y_IMG_ALT")
        .expect("must warn A11Y_IMG_ALT");
    assert_eq!(w.severity, Severity::Warning);
    assert_eq!(w.wcag_sc, vec!["1.1.1"]);
    assert!(w.quick_fix.is_some());
    assert!(!ledger.tier1_static.passed);

    let err = check_linked_with_png(bad_empty_alt, &["main"], true)
        .expect_err("must fail under --require-wcag-aa");
    assert_eq!(err.code, "A11Y_IMG_ALT");
    assert_eq!(err.severity, Severity::Error);
    assert_eq!(err.wcag_sc, vec!["1.1.1"]);

    // Negative 2: missing alt completely (verified on AST analyzer directly).
    let missing_alt_ast = parser::parse(
        r#"app "ImgMissing" { layout workspace; actor main { view { <img src={icon}> } } }"#,
    )
    .unwrap();
    let (ast_diags, _) = analyse_ast(&missing_alt_ast, "en", true);
    assert!(ast_diags.iter().any(|d| d.code == "A11Y_IMG_ALT"));

    // Positive: descriptive alt AND explicit decorative alt="" + aria-hidden="true".
    let good = r#"
app "ImgAltGood" {
  asset hero: image from "./hero.jpg";
  layout workspace;
  actor main {
    view {
      <h1>Gallery</h1>
      <img src={hero} alt="Quarterly revenue chart">
      <img src={hero} alt="" aria-hidden="true">
    }
  }
}
"#;
    let (_, ledger) =
        check_linked_with_png(good, &["main"], true).expect("positive img alt passes");
    assert!(ledger.tier1_static.passed);
    assert_eq!(ledger.tier3_human_review.alt_texts.len(), 1);
    assert_eq!(
        ledger.tier3_human_review.alt_texts[0].text,
        "Quarterly revenue chart"
    );
}

#[test]
fn rule_02_svg_label_positive_and_negative_across_branches() {
    // Negative: unlabeled <svg> inside an {#if} else/error branch!
    let bad = r#"
app "SvgBad" {
  layout workspace;
  actor main {
    state failed: bool = false;
    view {
      {#if failed}
        <p>Error</p>
      {:else}
        <svg viewBox="0 0 16 16"><circle cx="8" cy="8" r="6"></circle></svg>
      {/if}
    }
  }
}
"#;
    let (warnings, ledger) = check_default(bad, &["main"]);
    let w = warnings
        .iter()
        .find(|d| d.code == "A11Y_SVG_LABEL")
        .expect("must detect unlabeled svg inside branch");
    assert_eq!(w.wcag_sc, vec!["1.1.1"]);
    assert!(w.quick_fix.as_deref().unwrap().contains("aria-hidden"));
    assert_eq!(ledger.tier1_static.diagnostics[0].branch, "view/if:else");

    let err = check_strict_wcag(bad, &["main"]).expect_err("strict wcag rejects unlabeled svg");
    assert_eq!(err.code, "A11Y_SVG_LABEL");

    // Positive: aria-label OR aria-hidden="true".
    let good = r#"
app "SvgGood" {
  layout workspace;
  actor main {
    view {
      <svg viewBox="0 0 16 16" aria-label="Status indicator"><circle cx="8" cy="8" r="6"></circle></svg>
      <svg viewBox="0 0 16 16" aria-hidden="true"><circle cx="8" cy="8" r="6"></circle></svg>
    }
  }
}
"#;
    let ledger = check_strict_wcag(good, &["main"]).expect("labeled and hidden svgs pass");
    assert!(ledger.tier1_static.passed);
    assert_eq!(ledger.tier3_human_review.alt_texts.len(), 1);
    assert_eq!(
        ledger.tier3_human_review.alt_texts[0].text,
        "Status indicator"
    );
}

#[test]
fn rule_03_control_label_positive_and_negative() {
    let bad = r#"
app "ControlBad" {
  layout workspace;
  actor main {
    state name: text = "";
    view {
      <input type="text" bind:value={name}>
    }
  }
}
"#;
    let (warnings, _) = check_default(bad, &["main"]);
    let w = warnings
        .iter()
        .find(|d| d.code == "A11Y_CONTROL_LABEL")
        .expect("unlabeled input must warn");
    assert_eq!(w.wcag_sc, vec!["1.3.1", "3.3.2", "4.1.2"]);
    assert!(w.quick_fix.is_some());
    assert_eq!(
        check_strict_wcag(bad, &["main"]).unwrap_err().code,
        "A11Y_CONTROL_LABEL"
    );

    let good = r#"
app "ControlGood" {
  layout workspace;
  actor main {
    state name: text = "";
    state bio: text = "";
    state role_pick: text = "admin";
    view {
      <label for="user-name">Name</label>
      <input id="user-name" type="text" bind:value={name}>
      <label>Bio <textarea bind:value={bio}></textarea></label>
      <select aria-label="Role" bind:value={role_pick}>
        <option value="admin">Admin</option>
      </select>
    }
  }
}
"#;
    assert!(
        check_strict_wcag(good, &["main"])
            .unwrap()
            .tier1_static
            .passed
    );
}

#[test]
fn rule_04_interactive_name_positive_and_negative() {
    let bad = r#"
app "BtnBad" {
  layout workspace;
  actor main {
    action noop() {}
    view {
      <button type="button" on:click={noop()}><svg viewBox="0 0 10 10" aria-hidden="true"><circle cx="5" cy="5" r="4"></circle></svg></button>
    }
  }
}
"#;
    let (warnings, _) = check_default(bad, &["main"]);
    let w = warnings
        .iter()
        .find(|d| d.code == "A11Y_INTERACTIVE_NAME")
        .expect("empty/icon-only button must warn");
    assert_eq!(w.wcag_sc, vec!["2.4.4", "4.1.2"]);
    assert_eq!(
        check_strict_wcag(bad, &["main"]).unwrap_err().code,
        "A11Y_INTERACTIVE_NAME"
    );

    // Positive: labeled icon button + typed route anchor link.
    let route_policy = Policy::from_value(serde_json::json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "records": { "Loc": { "route": { "option": { "record": "Route" } } } },
        "unions": { "Route": { "Docs": null } },
        "actors": { "main": { "reads": [], "uses": ["go"] } },
        "operations": {
            "go": {
                "kind": "mutation",
                "input": { "record": "Route" },
                "output": { "record": "Loc" },
                "binding": "go"
            }
        },
        "providers": {
            "go": {
                "transport": "host",
                "adapter": "history_push",
                "configuration": { "routes": { "Docs": { "path": "/docs" } } }
            }
        }
    }))
    .unwrap();
    let good = r#"
app "BtnGood" {
  layout workspace;
  union Route { Docs; }
  record Loc { route: option<Route>; }
  capability go mutation(Route) -> Loc;
  actor main {
    uses go;
    action noop() {}
    view {
      <button type="button" aria-label="Close" on:click={noop()}><svg viewBox="0 0 10 10" aria-hidden="true"><circle cx="5" cy="5" r="4"></circle></svg></button>
      <a route:go={Route::Docs()}>Documentation</a>
    }
  }
}
"#;
    let parsed_good = parser::parse(good).unwrap();
    let checked_good = check_profile_with_options(
        &parsed_good,
        &route_policy,
        Profile::Uix1,
        CheckOptions {
            strict_css: false,
            require_wcag_aa: true,
        },
    )
    .unwrap();
    let ledger = checked_good.a11y_ledger();
    assert!(ledger.tier1_static.passed);
    assert_eq!(ledger.tier3_human_review.link_labels.len(), 1);
    assert_eq!(
        ledger.tier3_human_review.link_labels[0].text,
        "Documentation"
    );
}

#[test]
fn rule_05_table_header_positive_and_negative() {
    let bad_no_th = r#"
app "TableNoTh" {
  layout workspace;
  actor main {
    view {
      <table><tbody><tr><td>A</td><td>1</td></tr></tbody></table>
    }
  }
}
"#;
    assert_eq!(
        check_strict_wcag(bad_no_th, &["main"]).unwrap_err().code,
        "A11Y_TABLE_HEADER"
    );

    let bad_no_scope = r#"
app "TableNoScope" {
  layout workspace;
  actor main {
    view {
      <table><thead><tr><th>Name</th></tr></thead><tbody><tr><td>A</td></tr></tbody></table>
    }
  }
}
"#;
    let err = check_strict_wcag(bad_no_scope, &["main"]).unwrap_err();
    assert_eq!(err.code, "A11Y_TABLE_HEADER");
    assert_eq!(err.wcag_sc, vec!["1.3.1"]);

    let good = r#"
app "TableGood" {
  layout workspace;
  actor main {
    view {
      <table>
        <thead><tr><th scope="col">Name</th><th scope="col">Value</th></tr></thead>
        <tbody><tr><th scope="row">CPU</th><td>42%</td></tr></tbody>
      </table>
    }
  }
}
"#;
    assert!(
        check_strict_wcag(good, &["main"])
            .unwrap()
            .tier1_static
            .passed
    );
}

#[test]
fn rule_06_heading_order_positive_and_negative() {
    let bad = r#"
app "HeadingSkip" {
  layout workspace;
  actor main {
    view {
      <h1>Dashboard</h1>
      <h4>Details</h4>
    }
  }
}
"#;
    let err = check_strict_wcag(bad, &["main"]).unwrap_err();
    assert_eq!(err.code, "A11Y_HEADING_ORDER");
    assert_eq!(err.wcag_sc, vec!["1.3.1"]);
    assert!(err.quick_fix.as_deref().unwrap().contains("<h2>"));

    let good = r#"
app "HeadingGood" {
  layout workspace;
  actor main {
    state mode: bool = true;
    view {
      <h1>Dashboard</h1>
      {#if mode}
        <h2>Active</h2>
        <h3>Sub</h3>
      {:else}
        <h2>Empty</h2>
      {/if}
    }
  }
}
"#;
    let ledger = check_strict_wcag(good, &["main"]).unwrap();
    assert!(ledger.tier1_static.passed);
    assert_eq!(ledger.tier3_human_review.headings.len(), 4);
}

#[test]
fn rule_07_clickable_non_interactive_positive_and_negative() {
    let bad = r#"
app "ClickDiv" {
  layout workspace;
  actor main {
    action go() {}
    view {
      <div on:click={go()}>Click me</div>
    }
  }
}
"#;
    let err = check_strict_wcag(bad, &["main"]).unwrap_err();
    assert_eq!(err.code, "A11Y_CLICKABLE_NON_INTERACTIVE");
    assert_eq!(err.wcag_sc, vec!["2.1.1", "4.1.2"]);
    assert!(err.quick_fix.as_deref().unwrap().contains("<button"));

    let good = r#"
app "ClickButton" {
  layout workspace;
  actor main {
    action go() {}
    view {
      <button type="button" on:click={go()}>Click me</button>
    }
  }
}
"#;
    assert!(
        check_strict_wcag(good, &["main"])
            .unwrap()
            .tier1_static
            .passed
    );
}

#[test]
fn rule_08_positive_tabindex_positive_and_negative() {
    let bad_dynamic = r#"
app "TabPos" {
  layout workspace;
  actor main {
    view {
      <button type="button" tabindex={3}>Jump</button>
    }
  }
}
"#;
    let err = check_strict_wcag(bad_dynamic, &["main"]).unwrap_err();
    assert_eq!(err.code, "A11Y_POSITIVE_TABINDEX");
    assert_eq!(err.wcag_sc, vec!["2.4.3"]);

    // Also caught on static tabindex="2" in AST analysis.
    let bad_static = parser::parse(
        r#"app "TabStatic" { layout workspace; actor main { view { <div tabindex="2">X</div> } } }"#,
    )
    .unwrap();
    let (diags, _) = analyse_ast(&bad_static, "en", true);
    assert!(diags.iter().any(|d| d.code == "A11Y_POSITIVE_TABINDEX"));

    let good = r#"
app "TabGood" {
  layout workspace;
  actor main {
    view {
      <button type="button" tabindex={0}>Natural</button>
      <div tabindex="-1">Programmatic</div>
    }
  }
}
"#;
    assert!(
        check_strict_wcag(good, &["main"])
            .unwrap()
            .tier1_static
            .passed
    );
}

#[test]
fn rule_09_aria_vocab_positive_and_negative() {
    // Tested both via static layout shell and AST analyzer directly against wodget-dom-vocab.
    let bad_layout = r#"
app "AriaBad" {
  layout workspace {
    <main>
      <h1 role="button">Conflicting role</h1>
      <actor-slot name="content" />
    </main>
  }
  actor main { view in content { <p>Body</p> } }
}
"#;
    let err = check_strict_wcag(bad_layout, &["main"]).unwrap_err();
    assert_eq!(err.code, "A11Y_ARIA_VOCAB");
    assert_eq!(err.wcag_sc, vec!["4.1.2"]);

    let bad_attr = parser::parse(
        r#"app "AriaAttrBad" { layout workspace; actor main { view { <div aria-bogus="true" role="nonsense">X</div> } } }"#,
    )
    .unwrap();
    let (diags, _) = analyse_ast(&bad_attr, "en", true);
    assert_eq!(
        diags.iter().filter(|d| d.code == "A11Y_ARIA_VOCAB").count(),
        2
    );

    let good = r#"
app "AriaGood" {
  layout workspace {
    <main>
      <h1>Title</h1>
      <actor-slot name="content" />
    </main>
  }
  actor main {
    view in content {
      <p role="status" aria-live="polite">Saved</p>
    }
  }
}
"#;
    assert!(
        check_strict_wcag(good, &["main"])
            .unwrap()
            .tier1_static
            .passed
    );
}

#[test]
fn default_layout_supplies_the_only_main_landmark() {
    for element in ["<main>Sales</main>", r#"<div role="main">Sales</div>"#] {
        let source =
            format!(r#"app "Sales" {{ layout workspace; actor main {{ view {{ {element} }} }} }}"#);
        let ast = parser::parse(&source).unwrap();
        let (warnings, _) = analyse_ast(&ast, "en", false);
        assert!(
            warnings
                .iter()
                .any(|d| d.code == "A11Y_PAGE_METADATA" && d.message.contains("nested"))
        );
        // UIX1 rejects role="main" during DOM admission, before typed IR.
        let error = check_strict_wcag(&source, &["main"]).unwrap_err();
        if element.starts_with("<main>") {
            assert_eq!(error.code, "A11Y_PAGE_METADATA");
            assert!(error.message.contains("nested"));
        } else {
            assert_eq!(error.code, "DOM_ATTRIBUTE");
        }
    }
    let valid = r#"app "Sales" { layout workspace; actor main { view { <div>Sales</div> } } }"#;
    assert!(
        check_strict_wcag(valid, &["main"])
            .unwrap()
            .tier1_static
            .passed
    );
}

#[test]
fn rule_10_page_metadata_positive_and_negative() {
    let bad_empty_title = r#"
app "" {
  layout workspace;
  actor main { view { <p>Hello</p> } }
}
"#;
    let err = check_strict_wcag(bad_empty_title, &["main"]).unwrap_err();
    assert_eq!(err.code, "A11Y_PAGE_METADATA");
    assert_eq!(err.wcag_sc, vec!["2.4.1", "2.4.2", "3.1.1"]);

    let bad_no_main = r#"
app "NoMain" {
  layout workspace {
    <div class="shell"><actor-slot name="content" /></div>
  }
  actor main { view in content { <p>Hello</p> } }
}
"#;
    assert_eq!(
        check_strict_wcag(bad_no_main, &["main"]).unwrap_err().code,
        "A11Y_PAGE_METADATA"
    );

    let good = r#"
app "GoodMeta" {
  layout workspace {
    <main class="shell"><actor-slot name="content" /></main>
  }
  actor main { view in content { <h1>Welcome</h1> } }
}
"#;
    let duplicate = good.replace("<h1>Welcome</h1>", "<main>Welcome</main>");
    let err = check_strict_wcag(&duplicate, &["main"]).unwrap_err();
    assert_eq!(err.code, "A11Y_PAGE_METADATA");
    assert!(err.message.contains("multiple main"));
    assert!(
        check_strict_wcag(good, &["main"])
            .unwrap()
            .tier1_static
            .passed
    );
}

#[test]
fn rule_11_token_contrast_enforces_light_and_dark_themes() {
    // Low contrast in dark theme (--text #555555 on --bg #222222 is ~2.1:1 < 4.5:1)
    let bad_dark = r#"
app "ContrastBad" {
  layout workspace;
  tokens {
    light {
      --bg: #ffffff;
      --text: #111111;
      --border: #555555;
    }
    dark {
      --bg: #222222;
      --text: #555555;
      --border: #767676;
    }
  }
  actor main { view { <p>Hello</p> } }
}
"#;
    let err = check_strict_wcag(bad_dark, &["main"]).unwrap_err();
    assert_eq!(err.code, "A11Y_TOKEN_CONTRAST");
    assert_eq!(err.wcag_sc, vec!["1.4.3", "1.4.11"]);
    assert!(err.message.contains("dark theme"));
    assert!(err.quick_fix.is_some());

    // Low contrast border in light theme (#cccccc on #ffffff is 1.61:1 < 3.0:1)
    let bad_border = r#"
app "BorderContrastBad" {
  layout workspace;
  tokens {
    light {
      --bg: #ffffff;
      --text: #111111;
      --border: #cccccc;
    }
  }
  actor main { view { <p>Hello</p> } }
}
"#;
    assert_eq!(
        check_strict_wcag(bad_border, &["main"]).unwrap_err().code,
        "A11Y_TOKEN_CONTRAST"
    );

    // Compliant light AND dark themes (>= 4.5:1 text, >= 3.0:1 UI border & accent)
    let good = r#"
app "ContrastGood" {
  layout workspace;
  tokens {
    light {
      --bg: #ffffff;
      --surface: #f4f6f4;
      --text: #1a1f1a;
      --border: #6b766b;
      --accent: #0f5f54;
    }
    dark {
      --bg: #111614;
      --surface: #1b221f;
      --text: #eef3ef;
      --border: #8fa094;
      --accent: #66decc;
    }
  }
  style {
    .badge { color: var(--text); background: var(--surface); border: 1px solid var(--border); }
  }
  actor main { view { <p class="badge">High contrast</p> } }
}
"#;
    assert!(
        check_strict_wcag(good, &["main"])
            .unwrap()
            .tier1_static
            .passed
    );
}

#[test]
fn wcag_ledger_json_contains_all_three_tiers_and_all_11_rules() {
    let source = r#"
app "Full Ledger App" {
  asset hero: image from "./hero.jpg";
  union Route { Help; }
  record Loc { route: option<Route>; }
  capability go mutation(Route) -> Loc;
  layout workspace {
    <main>
      <actor-slot name="main_slot" />
    </main>
  }
  actor main {
    uses go;
    state open: bool = false;
    action close_dlg(reason: text) { set open = false; }
    view in main_slot {
      <img src={hero} alt="Product banner">
      <h1>Overview</h1>
      <h2>Details</h2>
      <a route:go={Route::Help()}>Read help guide</a>
      <p role="status" aria-live="polite">All systems nominal</p>
      <dialog open={open} aria-label="Settings dialog" closedby="any" on:cancel={close_dlg(event.reason)}>
        <button type="button">Done</button>
      </dialog>
    }
  }
}
"#;
    let policy = Policy::from_value(serde_json::json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "records": { "Loc": { "route": { "option": { "record": "Route" } } } },
        "unions": { "Route": { "Help": null } },
        "actors": { "main": { "reads": [], "uses": ["go"] } },
        "operations": {
            "go": {
                "kind": "mutation",
                "input": { "record": "Route" },
                "output": { "record": "Loc" },
                "binding": "go"
            }
        },
        "providers": {
            "go": {
                "transport": "host",
                "adapter": "history_push",
                "configuration": { "routes": { "Help": { "path": "/help" } } }
            }
        }
    }))
    .unwrap();
    let sources = BTreeMap::from([("app.wodget".to_owned(), source.to_owned())]);
    let snapshots = BTreeMap::from([("hero.jpg".to_owned(), tiny_png())]);
    let linked = modules::link("app.wodget", &sources)
        .unwrap()
        .with_asset_snapshots(&snapshots)
        .unwrap();
    let checked = linked
        .check_profile_with_options(
            &policy,
            Profile::Uix1,
            CheckOptions {
                strict_css: false,
                require_wcag_aa: true,
            },
        )
        .expect("compliant app passes");
    let mut ledger = checked.a11y_ledger().clone();
    assert_eq!(ledger.schema_version, 1);
    assert_eq!(ledger.standard, "WCAG 2.2 AA");
    assert_eq!(ledger.tier1_static.rules.len(), ALL_RULES.len());
    assert_eq!(ledger.tier1_static.rules.len(), 11);
    assert!(ledger.tier1_static.passed);
    assert_eq!(ledger.tier2_browser.status, "not_run");
    assert_eq!(ledger.tier2_browser.checks.len(), 7);

    // Tier 3 human-review checklist populated from actual app content.
    assert_eq!(ledger.tier3_human_review.alt_texts.len(), 1);
    assert_eq!(ledger.tier3_human_review.headings.len(), 2);
    assert_eq!(ledger.tier3_human_review.link_labels.len(), 1);
    assert_eq!(ledger.tier3_human_review.error_copy.len(), 1);
    assert_eq!(ledger.tier3_human_review.composite_widgets.len(), 1);
    assert_eq!(
        ledger.tier3_human_review.composite_widgets[0].role,
        "dialog"
    );

    // Tier 2 slot supports recording browser harness results deterministically.
    ledger
        .tier2_browser
        .record_check("WCAG_1_4_10_REFLOW_320", true, "scrollWidth=320 <= 320");
    assert_eq!(ledger.tier2_browser.status, "partial");

    // Round-trips cleanly as JSON.
    let json = serde_json::to_string_pretty(&ledger).unwrap();
    let decoded: WcagLedger = serde_json::from_str(&json).unwrap();
    assert_eq!(decoded, ledger);
}

#[test]
fn cli_check_emits_wcag_ledger_json_and_enforces_require_wcag_aa() {
    use std::process::Command;

    let tmp = std::env::temp_dir().join(format!("wodget_wcag_cli_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();

    let app_path = tmp.join("app.wodget");
    let pol_path = tmp.join("policy.json");
    let report_path = tmp.join("wcag-ledger.json");

    std::fs::write(
        &app_path,
        r#"
app "CLI WCAG Test" {
  layout workspace;
  actor main {
    action go() {}
    view {
      <h1>Title</h1>
      <h4>Skipped heading</h4>
      <button type="button" on:click={go()}>Action</button>
    }
  }
}
"#,
    )
    .unwrap();
    std::fs::write(
        &pol_path,
        r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#,
    )
    .unwrap();

    let bin = env!("CARGO_BIN_EXE_wodget");

    // 1. Default mode with `--a11y-report` succeeds (warnings only) and writes `wcag-ledger.json`.
    let out_warn = Command::new(bin)
        .args([
            "check",
            "--a11y-report",
            report_path.to_str().unwrap(),
            app_path.to_str().unwrap(),
            pol_path.to_str().unwrap(),
        ])
        .output()
        .expect("run wodget check");
    assert!(
        out_warn.status.success(),
        "default check should succeed with warnings: {}",
        String::from_utf8_lossy(&out_warn.stderr)
    );
    let ledger: WcagLedger =
        serde_json::from_str(&std::fs::read_to_string(&report_path).unwrap()).unwrap();
    assert!(!ledger.tier1_static.passed);
    assert_eq!(ledger.tier1_static.violation_count, 1);
    assert_eq!(
        ledger.tier1_static.diagnostics[0].code,
        "A11Y_HEADING_ORDER"
    );

    // 2. With `--require-wcag-aa`, exits non-zero AND still writes `wcag-ledger.json`.
    let out_err = Command::new(bin)
        .args([
            "check",
            "--require-wcag-aa",
            "--a11y-report",
            report_path.to_str().unwrap(),
            app_path.to_str().unwrap(),
            pol_path.to_str().unwrap(),
        ])
        .output()
        .expect("run wodget check --require-wcag-aa");
    assert!(
        !out_err.status.success(),
        "--require-wcag-aa must fail on WCAG violation"
    );
    let ledger_strict: WcagLedger =
        serde_json::from_str(&std::fs::read_to_string(&report_path).unwrap()).unwrap();
    assert!(ledger_strict.require_wcag_aa);
    assert!(!ledger_strict.tier1_static.passed);

    // 3. P2-6: `--a11y-report` works consistently across `compile`, `compile-web`,
    // `compile-wasm`, and `compile-wasm-embed` (including failing on `--require-wcag-aa`
    // while STILL writing `wcag-ledger.json` and NOT writing partial output!).
    for subcmd in [
        "compile",
        "compile-web",
        "compile-wasm",
        "compile-wasm-embed",
    ] {
        let out_dir = tmp.join(format!("out-{subcmd}"));
        let rep = tmp.join(format!("report-{subcmd}.json"));
        let res_ok = Command::new(bin)
            .args([
                subcmd,
                "--a11y-report",
                rep.to_str().unwrap(),
                app_path.to_str().unwrap(),
                pol_path.to_str().unwrap(),
                out_dir.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(
            res_ok.status.success(),
            "{subcmd} with --a11y-report should succeed: {}",
            String::from_utf8_lossy(&res_ok.stderr)
        );
        let l: WcagLedger = serde_json::from_str(&std::fs::read_to_string(&rep).unwrap()).unwrap();
        assert_eq!(l.tier1_static.diagnostics[0].code, "A11Y_HEADING_ORDER");

        // Now with `--require-wcag-aa`: fails, STILL writes report, does NOT create output dir!
        let fail_dir = tmp.join(format!("fail-{subcmd}"));
        let fail_rep = tmp.join(format!("fail-report-{subcmd}.json"));
        let res_fail = Command::new(bin)
            .args([
                subcmd,
                "--require-wcag-aa",
                "--a11y-report",
                fail_rep.to_str().unwrap(),
                app_path.to_str().unwrap(),
                pol_path.to_str().unwrap(),
                fail_dir.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(
            !res_fail.status.success(),
            "{subcmd} --require-wcag-aa must exit non-zero on WCAG violation"
        );
        assert!(
            fail_rep.is_file(),
            "{subcmd} must still write --a11y-report when --require-wcag-aa fails"
        );
        assert!(
            !fail_dir.exists(),
            "{subcmd} must not emit bundle output when --require-wcag-aa fails"
        );
    }

    // 4. Unsupported commands (`ast`, `ir`) must reject `--a11y-report`.
    let ast_bad = Command::new(bin)
        .args([
            "ast",
            "--a11y-report",
            report_path.to_str().unwrap(),
            app_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!ast_bad.status.success(), "ast must reject --a11y-report");

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn p2_3_branch_aware_wcag_analysis_does_not_merge_mutually_exclusive_branches() {
    // 1. `<label for="x">` / `<label for={email_el}>` in `if:then` must NOT satisfy `<input>` in `if:else`!
    let split_label = r#"
app "SplitLabel" {
  layout workspace { <main><actor-slot name="c" /></main> }
  actor main {
    ref email_el: element_ref<text_input>;
    state mode: bool = false;
    state email: text = "";
    view in c {
      <div>
        <h1>Form</h1>
        {#if mode}
          <label for={email_el}>Email</label>
        {:else}
          <input ref={email_el} type="text" bind:value={email}>
        {/if}
      </div>
    }
  }
}
"#;
    assert_eq!(
        check_strict_wcag(split_label, &["main"]).unwrap_err().code,
        "A11Y_CONTROL_LABEL"
    );
    let ast_split = parser::parse(split_label).unwrap();
    let (ast_diags, _) = analyse_ast(&ast_split, "en", true);
    assert!(ast_diags.iter().any(|d| d.code == "A11Y_CONTROL_LABEL"));

    // 2. Unconditional outer `<label for={email_el}>` DOES satisfy `<input ref={email_el}>` inside `if:else`!
    let outer_label = r#"
app "OuterLabel" {
  layout workspace { <main><actor-slot name="c" /></main> }
  actor main {
    ref email_el: element_ref<text_input>;
    state mode: bool = false;
    state email: text = "";
    view in c {
      <div>
        <h1>Form</h1>
        <label for={email_el}>Email</label>
        {#if mode}
          <p>Read only</p>
        {:else}
          <input ref={email_el} type="text" bind:value={email}>
        {/if}
      </div>
    }
  }
}
"#;
    assert!(
        check_strict_wcag(outer_label, &["main"])
            .unwrap()
            .tier1_static
            .passed
    );

    // 3. Button with conditional text and empty alternative must fail `A11Y_INTERACTIVE_NAME`!
    let cond_btn = r#"
app "CondBtn" {
  layout workspace { <main><actor-slot name="c" /></main> }
  actor main {
    state active: bool = false;
    action go() {}
    view in c {
      <div>
        <h1>Controls</h1>
        <button type="button" on:click={go()}>
          {#if active}Save{/if}
        </button>
      </div>
    }
  }
}
"#;
    assert_eq!(
        check_strict_wcag(cond_btn, &["main"]).unwrap_err().code,
        "A11Y_INTERACTIVE_NAME"
    );
    let (ast_cb, _) = analyse_ast(&parser::parse(cond_btn).unwrap(), "en", true);
    assert!(ast_cb.iter().any(|d| d.code == "A11Y_INTERACTIVE_NAME"));

    // 4. Button with conditional expression `{if active then "Save" else ""}` must fail!
    let cond_expr_btn = r#"
app "CondExprBtn" {
  layout workspace { <main><actor-slot name="c" /></main> }
  actor main {
    state active: bool = false;
    action go() {}
    view in c {
      <div>
        <h1>Controls</h1>
        <button type="button" on:click={go()}>{if active then "Save" else ""}</button>
      </div>
    }
  }
}
"#;
    assert_eq!(
        check_strict_wcag(cond_expr_btn, &["main"])
            .unwrap_err()
            .code,
        "A11Y_INTERACTIVE_NAME"
    );

    // 5. Button whose only content is an `#each` loop (which may be empty!) must fail!
    let loop_btn = r#"
app "LoopBtn" {
  layout workspace { <main><actor-slot name="c" /></main> }
  actor main {
    state tags: list<text> = [];
    action go() {}
    view in c {
      <div>
        <h1>Controls</h1>
        <button type="button" on:click={go()}>
          {#each tags as t key t}
            <span>{t}</span>
          {/each}
        </button>
      </div>
    }
  }
}
"#;
    assert_eq!(
        check_strict_wcag(loop_btn, &["main"]).unwrap_err().code,
        "A11Y_INTERACTIVE_NAME"
    );

    // 6. Conditional-only `<th>` in `<table>` must fail `A11Y_TABLE_HEADER`!
    let cond_table = r#"
app "CondTable" {
  layout workspace { <main><actor-slot name="c" /></main> }
  actor main {
    state show_head: bool = false;
    view in c {
      <div>
        <h1>Table</h1>
        <table>
          {#if show_head}
            <thead><tr><th scope="col">Name</th></tr></thead>
          {/if}
          <tbody><tr><td>Alice</td></tr></tbody>
        </table>
      </div>
    }
  }
}
"#;
    assert_eq!(
        check_strict_wcag(cond_table, &["main"]).unwrap_err().code,
        "A11Y_TABLE_HEADER"
    );

    // 7. Conditional-only `<h1>` before unconditional `<h3>` must fail `A11Y_HEADING_ORDER`!
    let cond_heading = r#"
app "CondHeading" {
  layout workspace { <main><actor-slot name="c" /></main> }
  actor main {
    state show_h1: bool = false;
    view in c {
      <div>
        {#if show_h1}
          <h1>Title</h1>
        {/if}
        <h3>Subheading</h3>
      </div>
    }
  }
}
"#;
    assert_eq!(
        check_strict_wcag(cond_heading, &["main"]).unwrap_err().code,
        "A11Y_HEADING_ORDER"
    );

    // 8. Conditional-only `<main>` must fail `A11Y_PAGE_METADATA`!
    let cond_main = r#"
app "CondMain" {
  layout workspace { <div class="shell"><actor-slot name="c" /></div> }
  actor main {
    state ready: bool = false;
    view in c {
      {#if ready}
        <main><h1>Ready</h1></main>
      {:else}
        <p>Loading</p>
      {/if}
    }
  }
}
"#;
    assert_eq!(
        check_strict_wcag(cond_main, &["main"]).unwrap_err().code,
        "A11Y_PAGE_METADATA"
    );
}

#[test]
fn p1_4_per_theme_transitive_token_aliases_and_unresolved_dark_overrides() {
    // 1. Dark overrides base tokens (`--ink`, `--surface-base`) without redeclaring
    //    `--text: var(--ink)` or `--bg: var(--surface-base)`: dark theme MUST resolve
    //    transitively to `#222222` on `#111111` (1.19:1 < 4.5:1) and fail `A11Y_TOKEN_CONTRAST`!
    let bad_dark_alias = r#"
app "DarkAliasLowContrast" {
  layout workspace { <main><actor-slot name="c" /></main> }
  tokens {
    light {
      --ink: #111111;
      --surface-base: #ffffff;
      --text: var(--ink);
      --bg: var(--surface-base);
    }
    dark {
      --ink: #222222;
      --surface-base: #111111;
    }
  }
  actor main { view in c { <div><h1>Title</h1><p>Hello</p></div> } }
}
"#;
    let err = check_strict_wcag(bad_dark_alias, &["main"])
        .expect_err("dark transitive alias low contrast must fail");
    assert_eq!(err.code, "A11Y_TOKEN_CONTRAST");
    assert!(
        err.message.contains("dark theme"),
        "expected dark theme diagnostic, got: {}",
        err.message
    );

    // 2. Compliant transitive aliases across light & dark (with 2-hop chain) PASS!
    let good_dark_alias = r#"
app "DarkAliasGoodContrast" {
  layout workspace { <main><actor-slot name="c" /></main> }
  tokens {
    light {
      --raw-ink: #111111;
      --ink: var(--raw-ink);
      --surface-base: #ffffff;
      --text: var(--ink);
      --bg: var(--surface-base);
    }
    dark {
      --raw-ink: #f0f4f2;
      --surface-base: #111614;
    }
  }
  actor main { view in c { <div><h1>Title</h1><p>Hello</p></div> } }
}
"#;
    let ok_ledger = check_strict_wcag(good_dark_alias, &["main"])
        .expect("compliant multi-hop transitive light/dark aliases must pass");
    assert!(ok_ledger.tier1_static.passed);
    let contrast_rule = ok_ledger
        .tier1_static
        .rules
        .iter()
        .find(|r| r.code == "A11Y_TOKEN_CONTRAST")
        .unwrap();
    assert_eq!(contrast_rule.status, "pass");
    assert!(ok_ledger.tier3_human_review.unresolved_contrast.is_empty());

    // 3. Dark override changes `--text` from light `#111111` to a non-color / dynamic
    //    `color-mix(...)`: MUST NOT retain light `#111111` in dark AND MUST NOT report
    //    `A11Y_TOKEN_CONTRAST` as `"pass"` — reports `"unresolved"` in ledger!
    let unresolved_dark = r#"
app "DarkUnresolvedOverride" {
  layout workspace { <main><actor-slot name="c" /></main> }
  tokens {
    light {
      --bg: #ffffff;
      --text: #111111;
    }
    dark {
      --bg: #111111;
      --text: color-mix(in srgb, #ffffff 80%, #888888);
    }
  }
  actor main { view in c { <div><h1>Title</h1><p>Hello</p></div> } }
}
"#;
    let parsed_unres = parser::parse(unresolved_dark).unwrap();
    let policy = policy_for(&["main"]);
    let checked_unres = check_profile_with_options(
        &parsed_unres,
        &policy,
        Profile::Uix1,
        CheckOptions::default(),
    )
    .expect("non-color dark override parses cleanly");
    let ledger = checked_unres.a11y_ledger();
    // Crucial: must NOT have falsely emitted a violation from inherited light `#111111` on dark `#111111`!
    assert_eq!(
        ledger.tier1_static.violation_count, 0,
        "inherited light color must be cleared when dark overrides token to non-color"
    );
    // Crucial: must NOT report pass!
    assert!(
        !ledger.tier1_static.passed,
        "unresolved contrast must not mark tier1_static.passed = true"
    );
    let rule = ledger
        .tier1_static
        .rules
        .iter()
        .find(|r| r.code == "A11Y_TOKEN_CONTRAST")
        .unwrap();
    assert_eq!(rule.status, "unresolved");
    assert!(
        ledger
            .tier3_human_review
            .unresolved_contrast
            .iter()
            .any(|u| u.scheme == "dark" && u.subject.contains("--text")),
        "ledger must record unresolved dark --text/--bg contrast item"
    );

    // 3b. CLI parity: `wodget check --require-wcag-aa` with and without `--a11y-report`
    //     must agree on unresolved static contrast (0 violations) and write `"unresolved"` to the ledger!
    let bin = env!("CARGO_BIN_EXE_wodget");
    let tmp = std::env::temp_dir().join(format!(
        "wodget-unresolved-cli-parity-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let app_p = tmp.join("app.wodget");
    let pol_p = tmp.join("policy.json");
    let rep_p = tmp.join("wcag-ledger.json");
    std::fs::write(&app_p, unresolved_dark).unwrap();
    std::fs::write(
        &pol_p,
        r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#,
    )
    .unwrap();
    let no_rep = std::process::Command::new(bin)
        .args([
            "check",
            "--require-wcag-aa",
            app_p.to_str().unwrap(),
            pol_p.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    let with_rep = std::process::Command::new(bin)
        .args([
            "check",
            "--require-wcag-aa",
            "--a11y-report",
            rep_p.to_str().unwrap(),
            app_p.to_str().unwrap(),
            pol_p.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(
        no_rep.status.success(),
        with_rep.status.success(),
        "--require-wcag-aa must agree with and without --a11y-report (no_rep stderr={}, with_rep stderr={})",
        String::from_utf8_lossy(&no_rep.stderr),
        String::from_utf8_lossy(&with_rep.stderr),
    );
    assert!(
        with_rep.status.success(),
        "0 static violations must not fail with '0 violation(s)'"
    );
    let written: WcagLedger =
        serde_json::from_str(&std::fs::read_to_string(&rep_p).unwrap()).unwrap();
    assert!(!written.tier1_static.passed);
    assert_eq!(written.tier1_static.violation_count, 0);
    assert_eq!(
        written
            .tier1_static
            .rules
            .iter()
            .find(|r| r.code == "A11Y_TOKEN_CONTRAST")
            .unwrap()
            .status,
        "unresolved"
    );
    let _ = std::fs::remove_dir_all(&tmp);

    // 4. Duplicate declaration cascade order: later declaration wins in light theme.
    let cascade_override = r#"
app "CascadeOverride" {
  layout workspace { <main><actor-slot name="c" /></main> }
  tokens {
    light {
      --bg: #ffffff;
      --text: #eeeeee;
      --text: #111111;
    }
  }
  actor main { view in c { <div><h1>Title</h1><p>Hello</p></div> } }
}
"#;
    assert!(
        check_strict_wcag(cascade_override, &["main"])
            .expect("later compliant cascade declaration wins")
            .tier1_static
            .passed
    );
}

#[test]
fn p2_3_exact_keyed_ref_matching_component_scope_isolation_and_branch_names() {
    // 1. Mismatched literal keys on a keyed ref (`fields["email"]` vs `fields["password"]`)
    //    MUST NOT match in either IR or AST!
    let mismatched_keys = r#"
app "MismatchedKeyedRef" {
  layout workspace { <main><actor-slot name="c" /></main> }
  actor main {
    refs fields: element_ref<text_input> keyed text;
    state pw: text = "";
    view in c {
      <div>
        <h1>Login</h1>
        <label for={fields["email"]}>Email</label>
        <input ref={fields["password"]} type="text" bind:value={pw}>
      </div>
    }
  }
}
"#;
    assert_eq!(
        check_strict_wcag(mismatched_keys, &["main"])
            .unwrap_err()
            .code,
        "A11Y_CONTROL_LABEL"
    );
    let (ast_diags, _) = analyse_ast(&parser::parse(mismatched_keys).unwrap(), "en", true);
    assert!(ast_diags.iter().any(|d| d.code == "A11Y_CONTROL_LABEL"));

    // 2. Matching literal keys (`fields["email"]` == `fields["email"]`) PASS!
    let matched_keys = r#"
app "MatchedKeyedRef" {
  layout workspace { <main><actor-slot name="c" /></main> }
  actor main {
    refs fields: element_ref<text_input> keyed text;
    state email: text = "";
    view in c {
      <div>
        <h1>Login</h1>
        <label for={fields["email"]}>Email</label>
        <input ref={fields["email"]} type="text" bind:value={email}>
      </div>
    }
  }
}
"#;
    assert!(
        check_strict_wcag(matched_keys, &["main"])
            .expect("matching keyed ref must pass")
            .tier1_static
            .passed
    );

    // 3. Distinct loop-item / variable keys MUST NOT match!
    let mismatched_var_keys = r#"
app "MismatchedVarKeys" {
  layout workspace { <main><actor-slot name="c" /></main> }
  actor main {
    refs fields: element_ref<text_input> keyed text;
    state key_a: text = "a";
    state key_b: text = "b";
    state val: text = "";
    view in c {
      <div>
        <h1>Form</h1>
        <label for={fields[key_a]}>Field A</label>
        <input ref={fields[key_b]} type="text" bind:value={val}>
      </div>
    }
  }
}
"#;
    assert_eq!(
        check_strict_wcag(mismatched_var_keys, &["main"])
            .unwrap_err()
            .code,
        "A11Y_CONTROL_LABEL"
    );
    let (ast_var_diags, _) = analyse_ast(&parser::parse(mismatched_var_keys).unwrap(), "en", true);
    assert!(ast_var_diags.iter().any(|d| d.code == "A11Y_CONTROL_LABEL"));

    // 4. Component-instance scope isolation: Instance 1 has `<label for={inp}>`,
    //    Instance 2 has `show_label = false` -> Instance 1 MUST NOT satisfy Instance 2!
    let sibling_instances = r#"
app "SiblingComponentScopeIsolation" {
  layout workspace { <main><actor-slot name="c" /></main> }
  component Field {
    prop show_label: bool;
    state text_val: text = "";
    ref inp: element_ref<text_input>;
    action set_text(v: text) { set text_val = v; }
    view {
      <div>
        {#if show_label}
          <label for={inp}>Name</label>
        {/if}
        <input ref={inp} type="text" value={text_val} on:input={set_text(event.value)}>
      </div>
    }
  }
  actor main {
    view in c {
      <div>
        <h1>Form</h1>
        <Field show_label={true}></Field>
        <Field show_label={false}></Field>
      </div>
    }
  }
}
"#;
    let sib_err = check_strict_wcag(sibling_instances, &["main"]).unwrap_err();
    assert_eq!(sib_err.code, "A11Y_CONTROL_LABEL", "got: {sib_err:?}");

    // 5. Branch-dependent empty `aria-label` and `aria-labelledby` rejected consistently
    //    across `<input>`, `<svg>`, `<button>`, and `<a>` (both IR and AST)!
    for (label, expected_code, body) in [
        (
            "input branch-empty aria-label",
            "A11Y_CONTROL_LABEL",
            r#"<input type="text" bind:value={v} aria-label={if ok then "Email" else ""}>"#,
        ),
        (
            "input branch-empty aria-labelledby",
            "A11Y_CONTROL_LABEL",
            r#"<input type="text" bind:value={v} aria-labelledby={if ok then [lbl_ref] else empty_refs}>"#,
        ),
        (
            "input empty aria-labelledby list",
            "A11Y_CONTROL_LABEL",
            r#"<input type="text" bind:value={v} aria-labelledby={[]}>"#,
        ),
        (
            "svg branch-empty aria-label",
            "A11Y_SVG_LABEL",
            r#"<svg viewBox="0 0 16 16" aria-label={if ok then "Logo" else ""}></svg>"#,
        ),
        (
            "svg branch-empty aria-labelledby",
            "A11Y_SVG_LABEL",
            r#"<svg viewBox="0 0 16 16" aria-labelledby={if ok then [lbl_ref] else []}></svg>"#,
        ),
        (
            "button branch-empty aria-labelledby",
            "A11Y_INTERACTIVE_NAME",
            r#"<button type="button" aria-labelledby={if ok then [lbl_ref] else []}></button>"#,
        ),
        (
            "link empty aria-labelledby",
            "A11Y_INTERACTIVE_NAME",
            r#"<a aria-labelledby={[]}></a>"#,
        ),
    ] {
        let src = format!(
            r#"
app "BranchNameCase" {{
  layout workspace {{ <main><actor-slot name="c" /></main> }}
  actor main {{
    ref lbl_ref: element_ref<element>;
    state ok: bool = true;
    state v: text = "";
    view in c {{
      <div>
        <h1 ref={{lbl_ref}}>Heading</h1>
        {body}
      </div>
    }}
  }}
}}
"#
        );
        let src = src.replace("empty_refs", "[]");
        let ir_err = check_strict_wcag(&src, &["main"])
            .err()
            .unwrap_or_else(|| panic!("{label}: IR check must fail with {expected_code}"));
        assert_eq!(
            ir_err.code, expected_code,
            "{label}: IR code mismatch ({ir_err:?})"
        );
        let (ast_diags, _) = analyse_ast(&parser::parse(&src).unwrap(), "en", true);
        assert!(
            ast_diags.iter().any(|d| d.code == expected_code),
            "{label}: AST check must also emit {expected_code}"
        );
    }

    // 5b. AST-level `<svg><title>` non-empty & branch-dependent checks.
    for (label, body) in [
        (
            "svg empty title",
            r#"<svg viewBox="0 0 16 16"><title></title></svg>"#,
        ),
        (
            "svg branch-empty title",
            r#"<svg viewBox="0 0 16 16"><title>{if ok then "Chart" else ""}</title></svg>"#,
        ),
    ] {
        let src = format!(
            r#"app "SvgTitleAst" {{ layout workspace {{ <main><actor-slot name="c" /></main> }} actor main {{ state ok: bool = true; view in c {{ <div><h1>H</h1>{body}</div> }} }} }}"#
        );
        let (ast_diags, _) = analyse_ast(&parser::parse(&src).unwrap(), "en", true);
        assert!(
            ast_diags.iter().any(|d| d.code == "A11Y_SVG_LABEL"),
            "{label}: AST check must emit A11Y_SVG_LABEL"
        );
    }

    // 6. Positive branch-guaranteed names PASS on all controls!
    let good_branch_names = r#"
app "GoodBranchNames" {
  layout workspace { <main><actor-slot name="c" /></main> }
  actor main {
    ref lbl_ref: element_ref<element>;
    state ok: bool = true;
    state v: text = "";
    view in c {
      <div>
        <h1 ref={lbl_ref}>Heading</h1>
        <input type="text" bind:value={v} aria-label={if ok then "Email" else "Work Email"}>
        <svg viewBox="0 0 16 16" aria-label={if ok then "Chart A" else "Chart B"}></svg>
        <button type="button" aria-labelledby={if ok then [lbl_ref] else [lbl_ref]}></button>
      </div>
    }
  }
}
"#;
    assert!(
        check_strict_wcag(good_branch_names, &["main"])
            .expect("non-empty branch-guaranteed names must pass")
            .tier1_static
            .passed
    );
}

#[test]
fn p2_5_tier2_ledger_schema_status_rollup_never_claims_pass_when_unresolved_or_partial() {
    let mut rep = Tier2BrowserReport::not_run();
    assert_eq!(rep.status, "not_run");

    // Recording 6 passes + 1 partial (e.g. WCAG 4.1.3 DOM live-region check requiring Tier 3 AT verification)
    // MUST roll up to "partial", NEVER "pass"!
    for id in [
        "WCAG_1_4_4_RESIZE_TEXT_200",
        "WCAG_1_4_10_REFLOW_320",
        "WCAG_1_4_3_COMPUTED_CONTRAST",
        "WCAG_2_4_7_FOCUS_VISIBLE",
        "WCAG_2_4_11_FOCUS_NOT_OBSCURED",
        "WCAG_2_5_8_TARGET_SIZE_24PX",
    ] {
        rep.record_status(
            id,
            Tier2CheckStatus::Pass,
            Some("full visible population".into()),
            Some("1280x800 light".into()),
            "verified",
        );
    }
    assert_eq!(
        rep.status, "partial",
        "1 remaining not_run check must keep aggregate status partial"
    );

    rep.record_status(
        "WCAG_4_1_3_STATUS_MESSAGES",
        Tier2CheckStatus::Partial,
        Some("DOM live-region presence & action-triggered mutation; AT speech requires Tier 3 human review".into()),
        Some("1280x800".into()),
        "status text mutated without focus shift",
    );
    assert_eq!(
        rep.status, "partial",
        "partial check must prevent aggregate pass"
    );

    // If any check is unresolved (e.g., gradient/transparent background contrast), aggregate MUST be "unresolved"!
    rep.record_status(
        "WCAG_1_4_3_COMPUTED_CONTRAST",
        Tier2CheckStatus::Unresolved,
        Some("solid-color backgrounds only".into()),
        Some("gradient background detected".into()),
        "2 elements have non-solid background-image",
    );
    assert_eq!(
        rep.status, "unresolved",
        "unresolved check must roll up to unresolved, never pass"
    );

    // Any fail overrides unresolved/partial to "fail".
    rep.record_status(
        "WCAG_2_4_7_FOCUS_VISIBLE",
        Tier2CheckStatus::Fail,
        None,
        None,
        "no computed focus indicator delta",
    );
    assert_eq!(rep.status, "fail");

    // Only when ALL 7 checks are Pass does aggregate become "pass".
    for id in [
        "WCAG_1_4_3_COMPUTED_CONTRAST",
        "WCAG_2_4_7_FOCUS_VISIBLE",
        "WCAG_4_1_3_STATUS_MESSAGES",
    ] {
        rep.record_status(id, Tier2CheckStatus::Pass, None, None, "verified");
    }
    assert_eq!(rep.status, "pass");

    // JSON round-trip preserves scope & conditions metadata cleanly.
    let json = serde_json::to_string(&rep).unwrap();
    assert!(json.contains("\"scope\""));
    assert!(json.contains("\"conditions\""));
    let decoded: Tier2BrowserReport = serde_json::from_str(&json).unwrap();
    assert_eq!(decoded, rep);
}

#[test]
fn p1_01_static_contrast_respects_css_overrides_scopes_whitespace_and_inheritance() {
    // 1. Exact prompt example: same-rule CSS override breaks contrast even though tokens pass!
    let exact_prompt = r#"
app "SameRuleOverride" {
  layout workspace;
  tokens {
    --ink: #111111;
    --paper: #ffffff;
  }
  style {
    .card {
      --ink: #eeeeee;
      color: var(--ink);
      background: var(--paper);
    }
  }
  actor main { view { <div class="card">Low contrast</div> } }
}
"#;
    let err1 = check_strict_wcag(exact_prompt, &["main"])
        .expect_err("same-rule --ink override must emit A11Y_TOKEN_CONTRAST");
    assert_eq!(err1.code, "A11Y_TOKEN_CONTRAST");
    assert_eq!(err1.wcag_sc, vec!["1.4.3", "1.4.11"]);
    assert!(err1.line > 0, "must preserve source location");
    assert!(err1.message.contains("#eeeeee") && err1.message.contains("#ffffff"));
    assert!(err1.quick_fix.is_some());

    // 2. Global `:root` override of high-contrast token default must fail!
    let global_root_override = r#"
app "GlobalRootOverride" {
  layout workspace;
  tokens {
    --text: #111111;
    --bg: #ffffff;
  }
  style {
    :root { --text: #cccccc; }
  }
  actor main { view { <p>Overridden root</p> } }
}
"#;
    let err2 = check_strict_wcag(global_root_override, &["main"])
        .expect_err("global :root override must be evaluated for semantic tokens");
    assert_eq!(err2.code, "A11Y_TOKEN_CONTRAST");
    assert!(err2.message.contains("#cccccc"));

    // 3. Scoped overrides isolated across components and actors:
    //    Component Bad overrides --ink to #eeeeee (FAIL); Component Good uses --ink from tokens (PASS).
    let scoped_isolated = r#"
app "ScopedOverrideIsolation" {
  layout workspace {
    <main>
      <actor-slot name="a_slot" />
      <actor-slot name="b_slot" />
    </main>
  }
  tokens {
    --ink: #111111;
    --paper: #ffffff;
  }
  component BadCard {
    scoped style {
      .card { --ink: #eeeeee; color: var(--ink); background: var(--paper); }
    }
    view { <div class="card">Bad</div> }
  }
  component GoodCard {
    scoped style {
      .card { color: var(--ink); background: var(--paper); }
    }
    view { <div class="card">Good</div> }
  }
  actor a isolated_style {
    style {
      .box { --ink: #dddddd; color: var(--ink); background: var(--paper); }
    }
    view in a_slot { <div class="box"><BadCard></BadCard></div> }
  }
  actor b isolated_style {
    style {
      .box { color: var(--ink); background: var(--paper); }
    }
    view in b_slot { <div class="box"><GoodCard></GoodCard></div> }
  }
}
"#;
    let (_, ledger_scoped) = check_default(scoped_isolated, &["a", "b"]);
    let diags = &ledger_scoped.tier1_static.diagnostics;
    assert_eq!(
        diags
            .iter()
            .filter(|d| d.code == "A11Y_TOKEN_CONTRAST")
            .count(),
        2,
        "only BadCard and actor a should fail; GoodCard and actor b must remain isolated and pass: {diags:?}"
    );
    assert!(
        ledger_scoped
            .tier3_human_review
            .unresolved_contrast
            .is_empty(),
        "isolated GoodCard and actor b must not be polluted into unresolved"
    );

    // 4. Transitive alias chain reaching same-rule AND :root overridden values!
    let alias_override = r#"
app "AliasOverride" {
  layout workspace;
  tokens {
    --base: #111111;
    --ink: var(--base);
    --paper: #ffffff;
  }
  style {
    .card {
      --base: #eeeeee;
      --local-ink: var(--base);
      color: var(--local-ink);
      background: var(--paper);
    }
  }
  actor main { view { <div class="card">Alias override</div> } }
}
"#;
    assert_eq!(
        check_strict_wcag(alias_override, &["main"])
            .unwrap_err()
            .code,
        "A11Y_TOKEN_CONTRAST"
    );

    let root_alias_override = r#"
app "RootAliasOverride" {
  layout workspace;
  tokens {
    --base: #111111;
    --ink: var(--base);
    --paper: #ffffff;
  }
  style {
    :root { --base: #eeeeee; }
    .card { color: var(--ink); background: var(--paper); }
  }
  actor main { view { <div class="card">Root alias override</div> } }
}
"#;
    assert_eq!(
        check_strict_wcag(root_alias_override, &["main"])
            .unwrap_err()
            .code,
        "A11Y_TOKEN_CONTRAST"
    );

    // 5. Whitespace inside `var( --ink )` and `var( --paper , #ffffff )`!
    let whitespace_var = r#"
app "WhitespaceVar" {
  layout workspace;
  tokens {
    --ink: #111111;
    --paper: #ffffff;
  }
  style {
    .card {
      --ink: #eeeeee;
      color: var(  --ink  );
      background: var(  --paper  ,  #ffffff  );
    }
  }
  actor main { view { <div class="card">Whitespace var</div> } }
}
"#;
    assert_eq!(
        check_strict_wcag(whitespace_var, &["main"])
            .unwrap_err()
            .code,
        "A11Y_TOKEN_CONTRAST"
    );

    // 6. Light-pass/dark-fail AND light-fail/dark-pass via `@media (prefers-color-scheme: ...)`!
    let light_pass_dark_fail = r#"
app "LightPassDarkFail" {
  layout workspace;
  tokens {
    --ink: #111111;
    --paper: #ffffff;
  }
  style {
    .card { color: var(--ink); background: var(--paper); }
    @media (prefers-color-scheme: dark) {
      .card { --ink: #eeeeee; }
    }
  }
  actor main { view { <div class="card">Dark fail</div> } }
}
"#;
    let err_dark = check_strict_wcag(light_pass_dark_fail, &["main"])
        .expect_err("dark media override must fail contrast");
    assert_eq!(err_dark.code, "A11Y_TOKEN_CONTRAST");
    assert!(err_dark.message.contains("dark theme"));

    let light_fail_dark_pass = r#"
app "LightFailDarkPass" {
  layout workspace;
  tokens {
    light { --ink: #dddddd; --paper: #ffffff; }
    dark { --ink: #eeeeee; --paper: #111111; }
  }
  style {
    .card { color: var(--ink); background: var(--paper); }
  }
  actor main { view { <div class="card">Light fail</div> } }
}
"#;
    let err_light = check_strict_wcag(light_fail_dark_pass, &["main"])
        .expect_err("light fail / dark pass must fail on light theme");
    assert_eq!(err_light.code, "A11Y_TOKEN_CONTRAST");
    assert!(err_light.message.contains("light theme"));

    // 7. Ambiguous conditional override (`@media (min-width: 600px)` / `@container`) must
    //    NEVER report pass using the stale token value; must record unresolved in Tier 3!
    let ambiguous_cond = r#"
app "AmbiguousConditional" {
  layout workspace;
  tokens {
    --ink: #111111;
    --paper: #ffffff;
  }
  style {
    .card { color: var(--ink); background: var(--paper); }
    @media (min-width: 600px) {
      .card { --ink: #eeeeee; }
    }
  }
  actor main { view { <div class="card">Conditional</div> } }
}
"#;
    let (_, ledger_amb) = check_default(ambiguous_cond, &["main"]);
    assert!(
        !ledger_amb.tier1_static.passed,
        "ambiguous conditional override must NOT report Tier 1 pass from stale token"
    );
    let contrast_rule = ledger_amb
        .tier1_static
        .rules
        .iter()
        .find(|r| r.code == "A11Y_TOKEN_CONTRAST")
        .unwrap();
    assert_eq!(contrast_rule.status, "unresolved");
    assert!(
        !ledger_amb.tier3_human_review.unresolved_contrast.is_empty(),
        "ambiguous conditional override must appear in Tier 3 unresolved_contrast"
    );

    // 8. Non-opaque / unsupported color combinations (`rgba(..., 0.4)`, `linear-gradient(...)`)
    //    must record unresolved in Tier 3 and never falsely pass.
    let non_opaque = r#"
app "NonOpaqueContrast" {
  layout workspace;
  tokens {
    --ink: rgba(17, 17, 17, 0.4);
    --paper: #ffffff;
  }
  style {
    .card { color: var(--ink); background: var(--paper); }
  }
  actor main { view { <div class="card">Translucent</div> } }
}
"#;
    let (_, ledger_alpha) = check_default(non_opaque, &["main"]);
    assert!(!ledger_alpha.tier1_static.passed);
    assert!(
        !ledger_alpha
            .tier3_human_review
            .unresolved_contrast
            .is_empty()
    );

    // 9. CSS computed-value inheritance semantics:
    //    `--alias: var(--base)` computed on `:root` retains `#111111` even when descendant
    //    `.card` locally overrides `--base: #eeeeee` without redeclaring `--alias`!
    let inherited_alias = r#"
app "InheritedAliasComputedValue" {
  layout workspace;
  tokens {
    --base: #111111;
    --alias: var(--base);
    --paper: #ffffff;
  }
  style {
    .card {
      --base: #eeeeee;
      color: var(--alias);
      background: var(--paper);
    }
  }
  actor main { view { <div class="card">Ancestor-computed alias</div> } }
}
"#;
    let ledger_inh = check_strict_wcag(inherited_alias, &["main"])
        .expect("inherited :root alias must retain ancestor-computed #111111 and pass contrast");
    assert!(
        ledger_inh.tier1_static.passed,
        "inherited alias must pass cleanly without false positive or unresolved: {ledger_inh:?}"
    );
}

#[test]
fn p1_02_keyboard_operable_custom_controls_and_composite_patterns() {
    // 1. role="button" + tabindex="0" + on:click WITHOUT on:keydown -> MUST FAIL (IR + AST)!
    let focus_only_button = r#"
app "FocusOnlyBtn" {
  layout workspace;
  actor main {
    state count: number = 0;
    action save() { set count = count + 1; }
    view {
      <div role="button" tabindex={0} on:click={save()}>Save</div>
    }
  }
}
"#;
    assert_eq!(
        check_strict_wcag(focus_only_button, &["main"])
            .unwrap_err()
            .code,
        "A11Y_CLICKABLE_NON_INTERACTIVE"
    );
    let (ast_diags, _) = analyse_ast(&parser::parse(focus_only_button).unwrap(), "en", true);
    assert!(
        ast_diags
            .iter()
            .any(|d| d.code == "A11Y_CLICKABLE_NON_INTERACTIVE")
    );

    // 2. role="button" + valid on:keydown (Enter/Space) WITHOUT reachable focus -> MUST FAIL!
    let no_focus_button = r#"
app "NoFocusBtn" {
  layout workspace;
  actor main {
    state count: number = 0;
    action save() { set count = count + 1; }
    action on_key(k: text) {
      if (k == "Enter" || k == " ") { set count = count + 1; }
    }
    view {
      <div role="button" on:click={save()} on:keydown={on_key(event.key)}>Save</div>
    }
  }
}
"#;
    assert_eq!(
        check_strict_wcag(no_focus_button, &["main"])
            .unwrap_err()
            .code,
        "A11Y_CLICKABLE_NON_INTERACTIVE"
    );
    let (ast_diags2, _) = analyse_ast(&parser::parse(no_focus_button).unwrap(), "en", true);
    assert!(
        ast_diags2
            .iter()
            .any(|d| d.code == "A11Y_CLICKABLE_NON_INTERACTIVE")
    );

    // 3. Unrelated keydown handler (Escape only, or no-op) -> MUST FAIL!
    let unrelated_keydown = r#"
app "UnrelatedKeydown" {
  layout workspace;
  actor main {
    state open: bool = true;
    action save() { set open = false; }
    action on_key(k: text) {
      if (k == "Escape") { set open = false; }
    }
    view {
      <div role="button" tabindex={0} on:click={save()} on:keydown={on_key(event.key)}>Save</div>
    }
  }
}
"#;
    assert_eq!(
        check_strict_wcag(unrelated_keydown, &["main"])
            .unwrap_err()
            .code,
        "A11Y_CLICKABLE_NON_INTERACTIVE"
    );
    let (ast_diags3, _) = analyse_ast(&parser::parse(unrelated_keydown).unwrap(), "en", true);
    assert!(
        ast_diags3
            .iter()
            .any(|d| d.code == "A11Y_CLICKABLE_NON_INTERACTIVE")
    );

    // 4. Correct custom keyboard-accessible control (role + tabindex=0 + Enter & Space activation) -> PASS!
    let valid_custom_btn = r#"
app "ValidCustomBtn" {
  layout workspace;
  actor main {
    state count: number = 0;
    action save() { set count = count + 1; }
    action on_key(k: text) {
      if (k == "Enter" || k == " ") { set count = count + 1; }
    }
    view {
      <div role="button" tabindex={0} on:click={save()} on:keydown={on_key(event.key)}>Save</div>
    }
  }
}
"#;
    assert!(
        check_strict_wcag(valid_custom_btn, &["main"])
            .expect("valid custom keyboard-operable button must pass")
            .tier1_static
            .passed
    );
    let (ast_valid, _) = analyse_ast(&parser::parse(valid_custom_btn).unwrap(), "en", true);
    assert!(
        !ast_valid
            .iter()
            .any(|d| d.code == "A11Y_CLICKABLE_NON_INTERACTIVE")
    );

    // 5. ALL 7 standalone unmanaged composite roles MUST FAIL (no unconditional exemptions)!
    for role in [
        "option",
        "treeitem",
        "menuitem",
        "menuitemcheckbox",
        "menuitemradio",
        "tab",
        "gridcell",
    ] {
        let unmanaged = format!(
            r#"app "UnmanagedRole" {{
  layout workspace;
  actor main {{
    state n: number = 0;
    action pick() {{ set n = n + 1; }}
    view {{ <div role="{role}" on:click={{pick()}}>Item</div> }}
  }}
}}"#
        );
        let err = check_strict_wcag(&unmanaged, &["main"])
            .err()
            .unwrap_or_else(|| panic!("unmanaged role={role} must fail"));
        assert_eq!(err.code, "A11Y_CLICKABLE_NON_INTERACTIVE", "role={role}");
        let (ast_d, _) = analyse_ast(&parser::parse(&unmanaged).unwrap(), "en", true);
        assert!(
            ast_d
                .iter()
                .any(|d| d.code == "A11Y_CLICKABLE_NON_INTERACTIVE"),
            "AST must also reject unmanaged role={role}"
        );
    }

    // 6. Changing roving tabindex / selected index alone WITHOUT moving DOM focus -> MUST FAIL (P1-03)!
    let index_only_roving = r#"
app "IndexOnlyRovingMenu" {
  layout workspace;
  actor main {
    state active: number = 0;
    state chosen: number = 0;
    action pick(i: number) { set chosen = i; }
    action on_menu_key(k: text) {
      if (k == "ArrowDown") { set active = 1; }
      if (k == "ArrowUp") { set active = 0; }
      if (k == "Enter" || k == " ") { set chosen = active; }
    }
    view {
      <div role="menu" aria-label="Actions" on:keydown={on_menu_key(event.key)}>
        <div role="menuitem" tabindex={if active == 0 then 0 else -1} on:click={pick(0)}>Open</div>
        <div role="menuitem" tabindex={if active == 1 then 0 else -1} on:click={pick(1)}>Close</div>
      </div>
    }
  }
}
"#;
    assert_eq!(
        check_strict_wcag(index_only_roving, &["main"])
            .expect_err("changing roving tabindex without moving DOM focus must fail P1-03")
            .code,
        "A11Y_CLICKABLE_NON_INTERACTIVE"
    );
    let (ast_idx_only, _) = analyse_ast(&parser::parse(index_only_roving).unwrap(), "en", true);
    assert!(
        ast_idx_only
            .iter()
            .any(|d| d.code == "A11Y_CLICKABLE_NON_INTERACTIVE")
    );

    // 6b. Corrected managed composite menu: moves real DOM focus via `focus_input` on Arrow keys
    //     AND activates `chosen` on Enter/Space -> PASS (IR + AST)!
    let managed_roving_real_focus = r#"
app "ManagedRovingMenuRealFocus" {
  layout workspace;
  type FocusStatus = enum { values: ["focused", "not_mounted", "not_focusable", "blocked_by_modal"]; };
  type FocusError = enum { values: ["denied", "unsupported", "invalid_input", "stale_owner", "stale_handle", "limit_exceeded", "busy", "io_failure", "activation_required", "unknown_completion"]; };
  type FocusRetry = enum { values: ["never", "explicit", "reconcile"]; };
  type FocusMessage = text { max_utf8_bytes: 512; };
  record FocusProblem { code: FocusError; retry: FocusRetry; message: FocusMessage; }
  record FocusInput { target: element_ref<focusable>; prevent_scroll: bool; }
  union FocusReply { Ok(FocusStatus); Error(FocusProblem); }
  capability focus_input mutation(FocusInput) -> FocusReply;
  actor main {
    uses focus_input;
    ref item0: element_ref<focusable>;
    ref item1: element_ref<focusable>;
    state active: number = 0;
    state chosen: number = 0;
    action pick(i: number) { set chosen = i; }
    action on_menu_key(k: text) concurrency latest lifetime actor {
      if (k == "ArrowDown") {
        set active = 1;
        let ok_down = await focus_input(FocusInput { target: item1, prevent_scroll: true });
      }
      if (k == "ArrowUp") {
        set active = 0;
        let ok_up = await focus_input(FocusInput { target: item0, prevent_scroll: true });
      }
      if (k == "Enter" || k == " ") {
        set chosen = active;
      }
    }
    view {
      <div role="menu" aria-label="Actions" on:keydown={on_menu_key(event.key)}>
        <div ref={item0} role="menuitem" tabindex={if active == 0 then 0 else -1} on:click={pick(0)}>Open</div>
        <div ref={item1} role="menuitem" tabindex={if active == 1 then 0 else -1} on:click={pick(1)}>Close</div>
      </div>
    }
  }
}
"#;
    let focus_policy = Policy::from_value(serde_json::json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "scalars": {
            "FocusStatus": { "kind": "enum", "values": ["focused", "not_mounted", "not_focusable", "blocked_by_modal"] },
            "FocusError": { "kind": "enum", "values": ["denied", "unsupported", "invalid_input", "stale_owner", "stale_handle", "limit_exceeded", "busy", "io_failure", "activation_required", "unknown_completion"] },
            "FocusRetry": { "kind": "enum", "values": ["never", "explicit", "reconcile"] },
            "FocusMessage": { "kind": "text", "max_utf8_bytes": 512 }
        },
        "records": {
            "FocusProblem": {
                "code": { "record": "FocusError" },
                "retry": { "record": "FocusRetry" },
                "message": { "record": "FocusMessage" }
            },
            "FocusInput": {
                "target": { "elementref": "focusable" },
                "prevent_scroll": "bool"
            }
        },
        "unions": {
            "FocusReply": {
                "Ok": { "record": "FocusStatus" },
                "Error": { "record": "FocusProblem" }
            }
        },
        "operations": {
            "focus_input": {
                "kind": "mutation",
                "input": { "record": "FocusInput" },
                "output": { "record": "FocusReply" },
                "binding": "focus_host"
            }
        },
        "providers": {
            "focus_host": { "transport": "host", "adapter": "focus", "path": "" }
        },
        "actors": {
            "main": { "reads": [], "uses": ["focus_input"] }
        }
    }))
    .expect("valid focus policy");
    let parsed_rf = parser::parse(managed_roving_real_focus).expect("parse real-focus menu");
    let checked_rf = check_profile_with_options(
        &parsed_rf,
        &focus_policy,
        Profile::Uix1,
        CheckOptions {
            strict_css: false,
            require_wcag_aa: true,
        },
    )
    .expect("managed roving-tabindex menu with real DOM focus movement must pass");
    assert!(checked_rf.a11y_ledger().tier1_static.passed);
    let (ast_rf, _) = analyse_ast(&parsed_rf, "en", true);
    assert!(
        !ast_rf
            .iter()
            .any(|d| d.code == "A11Y_CLICKABLE_NON_INTERACTIVE"),
        "AST must accept managed roving menu with real DOM focus movement: {ast_rf:?}"
    );

    // 7. Keyboard support present in ONLY one reachable branch -> MUST FAIL!
    let branch_missing_key = r#"
app "BranchMissingKey" {
  layout workspace;
  actor main {
    state ready: bool = true;
    state count: number = 0;
    action save() { set count = count + 1; }
    action on_key(k: text) {
      if (k == "Enter" || k == " ") { set count = count + 1; }
    }
    view {
      {#if ready}
        <div role="button" tabindex={0} on:click={save()} on:keydown={on_key(event.key)}>Save</div>
      {:else}
        <div role="button" tabindex={0} on:click={save()}>Save</div>
      {/if}
    }
  }
}
"#;
    assert_eq!(
        check_strict_wcag(branch_missing_key, &["main"])
            .unwrap_err()
            .code,
        "A11Y_CLICKABLE_NON_INTERACTIVE"
    );

    // 8. Negative dynamic `tabindex={-1}` (parsed as `Unary(Negate, 1)`) must NOT count as
    //    Tab-reachable focus in IR or AST (standalone, all-negative roving, and activedescendant).
    let neg_tabindex_standalone = r#"
app "UnreachableNegTabindex" {
  layout workspace;
  actor main {
    state n: number = 0;
    action save() { set n = n + 1; }
    action on_key(k: text) {
      if (k == "Enter" || k == " ") { set n = n + 1; }
    }
    view {
      <div role="button" tabindex={-1} on:click={save()} on:keydown={on_key(event.key)}>Save</div>
    }
  }
}
"#;
    assert_eq!(
        check_strict_wcag(neg_tabindex_standalone, &["main"])
            .expect_err("standalone tabindex={-1} must fail in IR")
            .code,
        "A11Y_CLICKABLE_NON_INTERACTIVE"
    );
    let (ast_neg1, _) = analyse_ast(&parser::parse(neg_tabindex_standalone).unwrap(), "en", true);
    assert!(
        ast_neg1
            .iter()
            .any(|d| d.code == "A11Y_CLICKABLE_NON_INTERACTIVE")
    );

    let neg_tabindex_roving = r#"
app "AllNegativeRovingMenu" {
  layout workspace;
  actor main {
    state active: number = 0;
    state chosen: number = 0;
    action pick(i: number) { set chosen = i; }
    action on_menu_key(k: text) {
      if (k == "ArrowDown") { set active = 1; }
      if (k == "ArrowUp") { set active = 0; }
      if (k == "Enter" || k == " ") { set chosen = active; }
    }
    view {
      <div role="menu" aria-label="Actions" on:keydown={on_menu_key(event.key)}>
        <div role="menuitem" tabindex={-1} on:click={pick(0)}>Open</div>
        <div role="menuitem" tabindex={if active == 1 then -1 else -2} on:click={pick(1)}>Close</div>
      </div>
    }
  }
}
"#;
    assert_eq!(
        check_strict_wcag(neg_tabindex_roving, &["main"])
            .expect_err("composite menu items with only negative tabindex must fail in IR")
            .code,
        "A11Y_CLICKABLE_NON_INTERACTIVE"
    );
    let (ast_neg2, _) = analyse_ast(&parser::parse(neg_tabindex_roving).unwrap(), "en", true);
    assert!(
        ast_neg2
            .iter()
            .any(|d| d.code == "A11Y_CLICKABLE_NON_INTERACTIVE")
    );

    let neg_tabindex_activedescendant = r#"
app "UnreachableActivedescendantListbox" {
  layout workspace;
  actor main {
    ref opt0: element_ref<option>;
    ref opt1: element_ref<option>;
    state active: number = 0;
    state chosen: number = 0;
    action pick(i: number) { set chosen = i; }
    action on_list_key(k: text) {
      if (k == "ArrowDown") { set active = 1; }
      if (k == "ArrowUp") { set active = 0; }
      if (k == "Enter" || k == " ") { set chosen = active; }
    }
    view {
      <div role="listbox" aria-label="Choices" tabindex={-1} aria-activedescendant={if active == 0 then opt0 else opt1} on:keydown={on_list_key(event.key)}>
        <div ref={opt0} role="option" aria-selected={active == 0} on:click={pick(0)}>One</div>
        <div ref={opt1} role="option" aria-selected={active == 1} on:click={pick(1)}>Two</div>
      </div>
    }
  }
}
"#;
    assert_eq!(
        check_strict_wcag(neg_tabindex_activedescendant, &["main"])
            .expect_err("listbox with tabindex={-1} and aria-activedescendant must fail in IR")
            .code,
        "A11Y_CLICKABLE_NON_INTERACTIVE"
    );
    let (ast_neg3, _) = analyse_ast(
        &parser::parse(neg_tabindex_activedescendant).unwrap(),
        "en",
        true,
    );
    assert!(
        ast_neg3
            .iter()
            .any(|d| d.code == "A11Y_CLICKABLE_NON_INTERACTIVE")
    );

    // 9. User helper function called from on:keydown (`ir::ExprKind::UserCall`) must pass
    //    equally in both IR and AST.
    let helper_fn_keydown = r#"
app "HelperFnKeydown" {
  layout workspace;
  fn is_activate_key(k: text) -> bool = k == "Enter" || k == " ";
  actor main {
    state n: number = 0;
    action save() { set n = n + 1; }
    action on_key(k: text) {
      if (is_activate_key(k)) { set n = n + 1; }
    }
    view {
      <div role="button" tabindex={0} on:click={save()} on:keydown={on_key(event.key)}>Save</div>
    }
  }
}
"#;
    assert!(
        check_strict_wcag(helper_fn_keydown, &["main"])
            .expect("helper-delegating on:keydown must pass in IR")
            .tier1_static
            .passed
    );
    let (ast_helper, _) = analyse_ast(&parser::parse(helper_fn_keydown).unwrap(), "en", true);
    assert!(
        !ast_helper
            .iter()
            .any(|d| d.code == "A11Y_CLICKABLE_NON_INTERACTIVE"),
        "helper-delegating on:keydown must pass in AST: {ast_helper:?}"
    );
}

#[test]
fn p2_04_label_content_required_for_explicit_and_wrapping_labels() {
    // 1. Empty explicit <label for={el}></label> -> FAIL (IR + AST)
    let empty_explicit = r#"
app "EmptyExplicitLabel" {
  layout workspace;
  actor main {
    ref el: element_ref<text_input>;
    state v: text = "";
    view {
      <label for={el}></label>
      <input ref={el} type="text" bind:value={v}>
    }
  }
}
"#;
    assert_eq!(
        check_strict_wcag(empty_explicit, &["main"])
            .unwrap_err()
            .code,
        "A11Y_CONTROL_LABEL"
    );
    let (ast_d1, _) = analyse_ast(&parser::parse(empty_explicit).unwrap(), "en", true);
    assert!(ast_d1.iter().any(|d| d.code == "A11Y_CONTROL_LABEL"));

    // 2. Empty wrapping <label><input ...></label> (even with placeholder/value!) -> FAIL (IR + AST)
    let empty_wrap = r#"
app "EmptyWrapLabel" {
  layout workspace;
  actor main {
    state v: text = "Email";
    view {
      <label><input type="text" placeholder="Email" bind:value={v}></label>
    }
  }
}
"#;
    assert_eq!(
        check_strict_wcag(empty_wrap, &["main"]).unwrap_err().code,
        "A11Y_CONTROL_LABEL"
    );
    let (ast_d2, _) = analyse_ast(&parser::parse(empty_wrap).unwrap(), "en", true);
    assert!(ast_d2.iter().any(|d| d.code == "A11Y_CONTROL_LABEL"));

    // 3. Whitespace-only label -> FAIL
    let ws_label = r#"
app "WhitespaceLabel" {
  layout workspace;
  actor main {
    ref el: element_ref<text_input>;
    state v: text = "";
    view {
      <label for={el}>   </label>
      <input ref={el} type="text" bind:value={v}>
    }
  }
}
"#;
    assert_eq!(
        check_strict_wcag(ws_label, &["main"]).unwrap_err().code,
        "A11Y_CONTROL_LABEL"
    );

    // 4. Decorative/hidden-only label (`aria-hidden="true"` / `hidden`) -> FAIL
    let hidden_label = r#"
app "HiddenOnlyLabel" {
  layout workspace;
  actor main {
    ref el: element_ref<text_input>;
    state v: text = "";
    view {
      <label for={el}><span aria-hidden="true">*</span><span hidden="true">Hidden</span></label>
      <input ref={el} type="text" bind:value={v}>
    }
  }
}
"#;
    assert_eq!(
        check_strict_wcag(hidden_label, &["main"]).unwrap_err().code,
        "A11Y_CONTROL_LABEL"
    );

    // 5. Label empty in one reachable branch -> FAIL
    let branch_empty_label = r#"
app "BranchEmptyLabel" {
  layout workspace;
  actor main {
    ref el: element_ref<text_input>;
    state show: bool = true;
    state v: text = "";
    view {
      <label for={el}>{#if show}Email{/if}</label>
      <input ref={el} type="text" bind:value={v}>
    }
  }
}
"#;
    assert_eq!(
        check_strict_wcag(branch_empty_label, &["main"])
            .unwrap_err()
            .code,
        "A11Y_CONTROL_LABEL"
    );

    // 6. Valid nested text label, multiple labels with one meaningful, and empty label + independent aria-label -> PASS!
    let valid_labels = r#"
app "ValidLabels" {
  layout workspace;
  actor main {
    ref r1: element_ref<text_input>;
    ref r2: element_ref<text_input>;
    ref r3: element_ref<text_input>;
    state v: text = "";
    view {
      <label for={r1}><span>Email Address</span></label>
      <input ref={r1} type="text" bind:value={v}>
      <label for={r2}></label>
      <label for={r2}><span>Work Phone</span></label>
      <input ref={r2} type="text" bind:value={v}>
      <label for={r3}></label>
      <input ref={r3} type="text" aria-label="Fallback Label" bind:value={v}>
      <label><span>Nested Wrap</span><input type="text" bind:value={v}></label>
    }
  }
}
"#;
    assert!(
        check_strict_wcag(valid_labels, &["main"])
            .expect("valid nested, multi-label, and aria-label controls must pass")
            .tier1_static
            .passed
    );
}

#[test]
fn p2_05_composed_layout_slot_heading_order_and_loop_iterations() {
    // 1. Exact prompt example: layout h1 -> slot details h2 -> layout h3 PASSES with ordered, deduplicated headings!
    let composed_ok = r#"
app "ComposedHeadingsOk" {
  layout workspace {
    <main>
      <h1>Workspace</h1>
      <actor-slot name="details" />
      <h3>Activity</h3>
    </main>
  }
  actor details_actor {
    view in details {
      <h2>Details</h2>
    }
  }
}
"#;
    let ledger_ok = check_strict_wcag(composed_ok, &["details_actor"])
        .expect("layout h1 -> slot h2 -> layout h3 must pass");
    assert!(ledger_ok.tier1_static.passed);
    let levels: Vec<u8> = ledger_ok
        .tier3_human_review
        .headings
        .iter()
        .map(|h| h.level)
        .collect();
    assert_eq!(
        levels,
        vec![1, 2, 3],
        "headings must appear in composed document order without duplicates"
    );

    // 2. Layout h1 -> slot h4 FAILS!
    let slot_skip = r#"
app "ComposedSlotSkip" {
  layout workspace {
    <main>
      <h1>Workspace</h1>
      <actor-slot name="details" />
    </main>
  }
  actor details_actor {
    view in details { <h4>Skipped</h4> }
  }
}
"#;
    assert_eq!(
        check_strict_wcag(slot_skip, &["details_actor"])
            .unwrap_err()
            .code,
        "A11Y_HEADING_ORDER"
    );

    // 3. Layout h1 -> conditionally empty slot h2 -> layout h3 FAILS on empty path!
    let cond_empty_slot = r#"
app "CondEmptySlot" {
  layout workspace {
    <main>
      <h1>Workspace</h1>
      <actor-slot name="details" />
      <h3>Activity</h3>
    </main>
  }
  actor details_actor {
    state show: bool = true;
    view in details {
      {#if show}
        <h2>Details</h2>
      {/if}
    }
  }
}
"#;
    assert_eq!(
        check_strict_wcag(cond_empty_slot, &["details_actor"])
            .unwrap_err()
            .code,
        "A11Y_HEADING_ORDER"
    );

    // 4. Consecutive slots with actor declaration order differing from layout order -> PASS!
    let reordered_slots = r#"
app "ReorderedSlots" {
  layout workspace {
    <main>
      <actor-slot name="slot_a" />
      <actor-slot name="slot_b" />
    </main>
  }
  actor second {
    view in slot_b { <h2>Second</h2> }
  }
  actor first {
    view in slot_a { <h1>First</h1> }
  }
}
"#;
    let ledger_reord = check_strict_wcag(reordered_slots, &["second", "first"])
        .expect("layout slot order must take precedence over actor declaration order");
    assert_eq!(
        ledger_reord
            .tier3_human_review
            .headings
            .iter()
            .map(|h| h.level)
            .collect::<Vec<_>>(),
        vec![1, 2]
    );

    // 5. Consecutive slots with invalid heading transition (h1 -> h3) -> FAIL!
    let bad_consecutive = r#"
app "BadConsecutiveSlots" {
  layout workspace {
    <main>
      <actor-slot name="slot_a" />
      <actor-slot name="slot_b" />
    </main>
  }
  actor first { view in slot_a { <h1>First</h1> } }
  actor second { view in slot_b { <h3>Skip</h3> } }
}
"#;
    assert_eq!(
        check_strict_wcag(bad_consecutive, &["first", "second"])
            .unwrap_err()
            .code,
        "A11Y_HEADING_ORDER"
    );

    // 6. Multi-surface actor interleaved with layout headings -> PASS with zero duplicates!
    let multi_surface = r#"
app "MultiSurfaceHeadings" {
  layout workspace {
    <main>
      <actor-slot name="top_slot" />
      <actor-slot name="mid_slot" />
      <h3>Summary</h3>
    </main>
  }
  actor main {
    view in top_slot { <h1>Top</h1> }
    view in mid_slot { <h2>Mid</h2> }
  }
}
"#;
    let ledger_ms = check_strict_wcag(multi_surface, &["main"])
        .expect("multi-surface actor heading order must compose cleanly");
    assert_eq!(
        ledger_ms
            .tier3_human_review
            .headings
            .iter()
            .map(|h| h.level)
            .collect::<Vec<_>>(),
        vec![1, 2, 3]
    );

    // 7. Repeated #each iteration heading transition (iteration 1 ends at h2, iteration 2 starts at h4 -> skip!)
    let loop_iter_skip = r#"
app "LoopIterSkip" {
  layout workspace;
  actor main {
    state items: list<text> = ["a", "b"];
    view {
      <h1>Root</h1>
      {#each items as item key item}
        {#if item == "a"}
          <h2>Section</h2>
        {:else}
          <h4>SkipAfterH2</h4>
        {/if}
      {/each}
    }
  }
}
"#;
    let (_, ledger_loop) = check_default(loop_iter_skip, &["main"]);
    assert_eq!(
        ledger_loop
            .tier1_static
            .diagnostics
            .iter()
            .filter(|d| d.code == "A11Y_HEADING_ORDER")
            .count(),
        1,
        "must detect cross-iteration heading skip exactly once without duplicates"
    );
}

#[test]
fn p2_07_strict_cli_reports_emit_error_severity_and_preserve_parity() {
    use std::process::Command;

    let tmp = std::env::temp_dir().join(format!("wodget_p2_07_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();

    let pol_path = tmp.join("policy.json");
    std::fs::write(
        &pol_path,
        r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#,
    )
    .unwrap();
    let bin = env!("CARGO_BIN_EXE_wodget");

    // A. App with genuine violation (heading skip):
    let bad_app = tmp.join("bad.wodget");
    std::fs::write(
        &bad_app,
        r#"app "BadCli" { layout workspace; actor main { view { <h1>A</h1><h4>Skip</h4> } } }"#,
    )
    .unwrap();

    // 1. Default mode with --a11y-report: exits 0, severity == "warning", require_wcag_aa == false.
    let warn_rep = tmp.join("warn.json");
    let out_warn = Command::new(bin)
        .args([
            "check",
            "--a11y-report",
            warn_rep.to_str().unwrap(),
            bad_app.to_str().unwrap(),
            pol_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(out_warn.status.success());
    let l_warn: WcagLedger =
        serde_json::from_str(&std::fs::read_to_string(&warn_rep).unwrap()).unwrap();
    assert!(!l_warn.require_wcag_aa);
    assert_eq!(l_warn.tier1_static.violation_count, 1);
    assert_eq!(l_warn.tier1_static.diagnostics[0].severity, "warning");

    // 2. Strict mode WITHOUT report: exits non-zero.
    let out_strict_no_rep = Command::new(bin)
        .args([
            "check",
            "--require-wcag-aa",
            bad_app.to_str().unwrap(),
            pol_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!out_strict_no_rep.status.success());

    // 3. Strict mode WITH report across ALL CLI build/check commands:
    //    exits non-zero, writes report with `severity == "error"`, and publishes NO output dir!
    for subcmd in [
        "check",
        "compile",
        "compile-web",
        "compile-wasm",
        "compile-wasm-embed",
    ] {
        let rep = tmp.join(format!("strict-{subcmd}.json"));
        let out_dir = tmp.join(format!("strict-out-{subcmd}"));
        let mut cmd = Command::new(bin);
        cmd.args([
            subcmd,
            "--require-wcag-aa",
            "--a11y-report",
            rep.to_str().unwrap(),
            bad_app.to_str().unwrap(),
            pol_path.to_str().unwrap(),
        ]);
        if subcmd != "check" {
            cmd.arg(out_dir.to_str().unwrap());
        }
        let res = cmd.output().unwrap();
        assert!(
            !res.status.success(),
            "{subcmd} --require-wcag-aa --a11y-report must exit non-zero"
        );
        assert!(rep.is_file(), "{subcmd} must write report before failing");
        if subcmd != "check" {
            assert!(
                !out_dir.exists(),
                "{subcmd} must not publish output directory on WCAG failure"
            );
        }
        let l: WcagLedger = serde_json::from_str(&std::fs::read_to_string(&rep).unwrap()).unwrap();
        assert!(l.require_wcag_aa, "{subcmd}: require_wcag_aa must be true");
        assert_eq!(l.tier1_static.violation_count, 1);
        assert_eq!(
            l.tier1_static.diagnostics[0].severity, "error",
            "{subcmd}: strict report diagnostic must have error severity, not warning!"
        );
    }

    // B. Strict mode with BOTH unresolved contrast AND a genuine violation:
    let mixed_app = tmp.join("mixed.wodget");
    std::fs::write(
        &mixed_app,
        r#"app "MixedCli" {
  layout workspace;
  tokens {
    light { --text: #111111; --bg: #ffffff; }
    dark { --text: currentColor; }
  }
  actor main { view { <h1>A</h1><h4>Skip</h4> } }
}"#,
    )
    .unwrap();
    let mixed_rep = tmp.join("mixed.json");
    let res_mixed = Command::new(bin)
        .args([
            "check",
            "--require-wcag-aa",
            "--a11y-report",
            mixed_rep.to_str().unwrap(),
            mixed_app.to_str().unwrap(),
            pol_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!res_mixed.status.success());
    let l_mixed: WcagLedger =
        serde_json::from_str(&std::fs::read_to_string(&mixed_rep).unwrap()).unwrap();
    assert!(l_mixed.require_wcag_aa);
    assert_eq!(l_mixed.tier1_static.violation_count, 1);
    assert_eq!(l_mixed.tier1_static.diagnostics[0].severity, "error");
    assert!(!l_mixed.tier3_human_review.unresolved_contrast.is_empty());

    // C. Clean passing app under strict mode + report:
    let good_app = tmp.join("good.wodget");
    std::fs::write(
        &good_app,
        r#"app "GoodCli" { layout workspace; actor main { view { <h1>Ok</h1><h2>Sub</h2> } } }"#,
    )
    .unwrap();
    let good_rep = tmp.join("good.json");
    let res_good = Command::new(bin)
        .args([
            "check",
            "--require-wcag-aa",
            "--a11y-report",
            good_rep.to_str().unwrap(),
            good_app.to_str().unwrap(),
            pol_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(res_good.status.success());
    let l_good: WcagLedger =
        serde_json::from_str(&std::fs::read_to_string(&good_rep).unwrap()).unwrap();
    assert!(l_good.require_wcag_aa);
    assert!(l_good.tier1_static.passed);
    assert_eq!(l_good.tier1_static.violation_count, 0);

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn r2_p1_01_utf8_safe_css_variable_parsing_no_panic() {
    // 1. Minimal exact P1-01 repro: valid non-color quoted Unicode typography token with
    //    NO color pairs at all (`"abé"`, multi-byte `é` crossing byte index 4) must compile
    //    unchanged under default and strict compilation without panicking!
    let minimal_non_color = r#"
app "UnicodeNonColorTokenOnly" {
  layout workspace;
  tokens {
    --font: "abé";
    --font-a: "aé";
    --font-b: "é";
    --font-c: "αβγ";
    --font-e: "日本語";
  }
  actor main { view { <p>Hello</p> } }
}
"#;
    let (_, ledger_min) = check_default(minimal_non_color, &["main"]);
    assert!(ledger_min.tier1_static.passed);
    let ledger_min_strict = check_strict_wcag(minimal_non_color, &["main"])
        .expect("strict WCAG compilation must succeed on valid non-color Unicode tokens");
    assert!(ledger_min_strict.tier1_static.passed);

    // 2. Quoted Unicode strings at multiple byte boundaries in tokens, ordinary custom
    //    properties, aliases, and fallbacks, preserving `--ink` vs `--Ink` case sensitivity.
    let valid_unicode_tokens = r#"
app "UnicodeTokens" {
  layout workspace;
  tokens {
    --font: "abé";
    --font-a: "aé";
    --font-b: "é";
    --font-c: "αβγ";
    --font-d: "abü";
    --font-e: "日本語";
    --font-alias: var(--font);
    --ink: #111111;
    --Ink: #eeeeee;
    --paper: #ffffff;
  }
  style {
    .copy {
      --local-font: "abé";
      --local-alt: var(--font, "abé");
      font-family: var(--font-alias, "aé"), sans-serif;
      color: var(--ink);
      background: var(--paper);
    }
  }
  actor main { view { <div class="copy">Unicode typography</div> } }
}
"#;
    let (_, ledger_def) = check_default(valid_unicode_tokens, &["main"]);
    assert!(
        ledger_def.tier1_static.passed,
        "valid non-color Unicode tokens + high-contrast --ink (distinct from --Ink) must pass: {ledger_def:?}"
    );
    let ledger_strict = check_strict_wcag(valid_unicode_tokens, &["main"])
        .expect("strict WCAG compilation must succeed without UTF-8 panic");
    assert!(ledger_strict.tier1_static.passed);
    let (ast_diags, ast_ledger) =
        analyse_ast(&parser::parse(valid_unicode_tokens).unwrap(), "en", true);
    assert!(ast_diags.is_empty(), "AST must pass cleanly: {ast_diags:?}");
    assert!(ast_ledger.tier1_static.passed);

    // 3. Non-color quoted Unicode value or fallback used directly in a `color` property
    //    follows the normal unresolved path without panicking (IR + AST).
    let unicode_color_value = r#"
app "UnicodeColorFallback" {
  layout workspace;
  tokens {
    --bad-color: "abé";
    --paper: #ffffff;
  }
  style {
    .bad {
      color: var(--bad-color, "aé");
      background: var(--paper);
    }
  }
  actor main { view { <div class="bad">Fallback</div> } }
}
"#;
    let (_, ledger_fb) = check_default(unicode_color_value, &["main"]);
    assert!(!ledger_fb.tier1_static.passed);
    assert!(
        !ledger_fb.tier3_human_review.unresolved_contrast.is_empty(),
        "non-color Unicode value in color must record unresolved without panicking"
    );
    let (_, ast_fb) = analyse_ast(&parser::parse(unicode_color_value).unwrap(), "en", false);
    assert!(!ast_fb.tier3_human_review.unresolved_contrast.is_empty());

    // 4. Undefined variable with quoted Unicode fallback via AST (before STYLE_VALUE check).
    let unicode_undef_fb = r#"
app "UnicodeUndefFallback" {
  layout workspace;
  tokens { --paper: #ffffff; }
  style {
    .bad { color: var(--missing, "abé"); background: var(--paper); }
  }
  actor main { view { <div class="bad">Fallback</div> } }
}
"#;
    let (_, ast_undef) = analyse_ast(&parser::parse(unicode_undef_fb).unwrap(), "en", false);
    assert!(!ast_undef.tier3_human_review.unresolved_contrast.is_empty());
}

#[test]
fn r2_p1_02_real_css_scope_specificity_inheritance_and_split_rules() {
    // 1. Defect 1: global `.card { --ink: #eeeeee; }` overrides tokens on a component's
    //    scoped `.card { color: var(--ink); background: var(--paper); }` because BOTH
    //    selectors match the stamped element `<div class="card" data-w-s="s...">`.
    let global_overrides_scoped = r#"
app "GlobalOverridesScopedCard" {
  layout workspace;
  tokens {
    --ink: #111111;
    --paper: #ffffff;
  }
  style {
    .card { --ink: #eeeeee; }
  }
  component Card {
    scoped style {
      .card {
        color: var(--ink);
        background: var(--paper);
      }
    }
    view { <div class="card">Global override on scoped card</div> }
  }
  actor main {
    view { <Card></Card> }
  }
}
"#;
    let err1 = check_strict_wcag(global_overrides_scoped, &["main"])
        .expect_err("global .card --ink override must apply to scoped .card element");
    assert_eq!(err1.code, "A11Y_TOKEN_CONTRAST");
    assert!(
        err1.message.contains("#eeeeee") && err1.message.contains("#ffffff"),
        "expected #eeeeee on #ffffff diagnostic, got: {}",
        err1.message
    );
    let (ast_d1, _) = analyse_ast(&parser::parse(global_overrides_scoped).unwrap(), "en", true);
    assert!(
        ast_d1.iter().any(|d| d.code == "A11Y_TOKEN_CONTRAST"),
        "AST must also detect global override on scoped component: {ast_d1:?}"
    );

    // 2. Defect 2: `body { --ink: #111111; }` must NOT collapse into `:root`!
    //    `:root` computes `--alias: var(--ink)` -> `#eeeeee`, which descendants inherit
    //    unchanged even when `body` overrides `--ink: #111111` (whereas `var(--ink)` on a
    //    descendant inherits `body`'s `#111111` and passes!).
    let body_vs_root_alias = r#"
app "BodyVsRootInheritance" {
  layout workspace;
  tokens {
    --ink: #eeeeee;
    --alias: var(--ink);
    --paper: #ffffff;
  }
  style {
    body { --ink: #111111; }
    .uses-alias { color: var(--alias); background: var(--paper); }
    .uses-direct { color: var(--ink); background: var(--paper); }
  }
  actor main {
    view {
      <div class="uses-alias">Retains root #eeeeee</div>
      <div class="uses-direct">Inherits body #111111</div>
    }
  }
}
"#;
    let (_, ledger_body) = check_default(body_vs_root_alias, &["main"]);
    let body_contrast: Vec<_> = ledger_body
        .tier1_static
        .diagnostics
        .iter()
        .filter(|d| d.code == "A11Y_TOKEN_CONTRAST")
        .collect();
    assert_eq!(
        body_contrast.len(),
        1,
        "only `.uses-alias` must fail with #eeeeee on #ffffff; `.uses-direct` must inherit body #111111 and pass: {body_contrast:?}"
    );
    assert!(body_contrast[0].message.contains(".uses-alias"));
    assert!(body_contrast[0].message.contains("#eeeeee"));
    let (ast_d2, _) = analyse_ast(&parser::parse(body_vs_root_alias).unwrap(), "en", true);
    assert!(
        ast_d2
            .iter()
            .any(|d| d.code == "A11Y_TOKEN_CONTRAST" && d.message.contains(".uses-alias")),
        "AST must also keep body separate from :root: {ast_d2:?}"
    );

    // 3. Inherited actor properties flow into child components while remaining isolated
    //    from unrelated sibling actors!
    let actor_inheritance = r#"
app "ActorInheritedIntoChildComponent" {
  layout workspace {
    <main>
      <actor-slot name="a_slot" />
      <actor-slot name="b_slot" />
    </main>
  }
  tokens {
    --ink: #111111;
    --paper: #ffffff;
  }
  component SharedCard {
    scoped style {
      .card { color: var(--ink); background: var(--paper); }
    }
    view { <div class="card">Shared</div> }
  }
  actor bad_actor isolated_style {
    style { .shell { --ink: #eeeeee; } }
    view in a_slot { <div class="shell"><SharedCard></SharedCard></div> }
  }
  actor good_actor isolated_style {
    style { .shell { --ink: #111111; } }
    view in b_slot { <div class="shell"><SharedCard></SharedCard></div> }
  }
}
"#;
    let (_, ledger_act) = check_default(actor_inheritance, &["bad_actor", "good_actor"]);
    let act_diags: Vec<_> = ledger_act
        .tier1_static
        .diagnostics
        .iter()
        .filter(|d| d.code == "A11Y_TOKEN_CONTRAST")
        .collect();
    assert_eq!(
        act_diags.len(),
        1,
        "SharedCard inside bad_actor must fail via inherited --ink: #eeeeee; good_actor must remain isolated and pass: {act_diags:?}"
    );
    assert!(act_diags[0].message.contains("#eeeeee"));

    // 4. More-specific matching selector overrides local definition (`div.card` > `.card`),
    //    while non-matching tag (`<section class="card">`) keeps `.card`'s high contrast!
    let specificity_override = r#"
app "SpecificityOverride" {
  layout workspace;
  tokens {
    --ink: #111111;
    --paper: #ffffff;
  }
  style {
    .card { --ink: #111111; color: var(--ink); background: var(--paper); }
    div.card { --ink: #eeeeee; }
  }
  actor main {
    view {
      <div class="card">Overridden by div.card</div>
      <section class="card">Safe section</section>
    }
  }
}
"#;
    let err_spec = check_strict_wcag(specificity_override, &["main"])
        .expect_err("more-specific div.card must override .card local --ink");
    assert_eq!(err_spec.code, "A11Y_TOKEN_CONTRAST");
    assert!(err_spec.message.contains("#eeeeee"));

    let specificity_non_matching = r#"
app "SpecificityNonMatching" {
  layout workspace;
  tokens {
    --ink: #111111;
    --paper: #ffffff;
  }
  style {
    .card { --ink: #111111; color: var(--ink); background: var(--paper); }
    div.card { --ink: #eeeeee; }
  }
  actor main {
    view { <section class="card">Safe section only</section> }
  }
}
"#;
    assert!(
        check_strict_wcag(specificity_non_matching, &["main"])
            .expect("non-matching div.card must not pollute <section class=card>")
            .tier1_static
            .passed
    );

    // 5. Foreground & background split across matching rules (same element AND parent/child),
    //    across both light & dark themes!
    let split_rules = r#"
app "SplitRulesContrast" {
  layout workspace;
  tokens {
    light { --ink: #111111; --paper: #ffffff; }
    dark { --ink: #222222; --paper: #111111; }
  }
  style {
    .surface { background: var(--paper); }
    .copy { color: var(--ink); }
  }
  actor main {
    view {
      <div class="surface copy">Same element split</div>
      <div class="surface"><span class="copy">Parent bg + child fg</span></div>
    }
  }
}
"#;
    let err_split = check_strict_wcag(split_rules, &["main"])
        .expect_err("split fg/bg rules must diagnose dark theme low contrast");
    assert_eq!(err_split.code, "A11Y_TOKEN_CONTRAST");
    assert!(err_split.message.contains("dark theme"));
    assert!(err_split.message.contains("#222222") && err_split.message.contains("#111111"));
}

#[test]
fn r2_p1_04_memoized_and_budgeted_conditional_alias_resolution() {
    // 1. Shared 10-step alias chain with 4 repeated equivalent conditional definitions per
    //    level (4^10 = 1,048,576 unmemoized paths!) + multiple consumer elements must
    //    complete with bounded work and deterministic memoized cache reuse!
    let mut style_rules = String::new();
    style_rules.push_str(":root { --c0: #111111; --paper: #ffffff; ");
    for i in 1..=10 {
        style_rules.push_str(&format!("--c{i}: var(--c{}); ", i - 1));
    }
    style_rules.push_str("}\n");
    for w in [600, 700, 800, 900] {
        style_rules.push_str(&format!("@media (min-width: {w}px) {{ :root {{ "));
        for i in 1..=10 {
            style_rules.push_str(&format!("--c{i}: var(--c{}); ", i - 1));
        }
        style_rules.push_str("} }\n");
    }
    style_rules.push_str(".item { color: var(--c10); background: var(--paper); }\n");

    let diamond_src = format!(
        r#"app "MemoizedAliasChain" {{
  layout workspace;
  tokens {{ --base-ok: #111111; }}
  style {{ {style_rules} }}
  actor main {{
    view {{
      <div class="item">One</div>
      <div class="item">Two</div>
      <div class="item">Three</div>
      <div class="item">Four</div>
    }}
  }}
}}"#
    );
    let parsed_diamond = parser::parse(&diamond_src).unwrap();
    let policy_diamond = policy_for(&["main"]);
    let checked = check_profile_with_options(
        &parsed_diamond,
        &policy_diamond,
        Profile::Uix1,
        CheckOptions::default(),
    )
    .expect("ordinary default compilation must succeed quickly on shared alias chains");
    let (ledger_ok, stats_ok) = wodget::analysis::a11y::analyse_checked_with_contrast_budget(
        &checked,
        "en",
        true,
        wodget::analysis::a11y::DEFAULT_CONTRAST_WORK_BUDGET,
    );
    assert!(ledger_ok.tier1_static.passed, "{ledger_ok:?}");
    assert!(!stats_ok.budget_exhausted);
    assert!(
        stats_ok.cache_hits > 0,
        "memoization must record cache hits on shared alias chain + consumers: {stats_ok:?}"
    );
    assert!(
        stats_ok.resolution_steps + stats_ok.candidate_steps < 250,
        "memoized + deduplicated chain must stay far below exponential work: {stats_ok:?}"
    );

    // 2. Budget exhaustion on the SAME valid chain with a tight budget must stop cleanly
    //    with explicit Tier 3 unresolved evidence (NEVER reusing stale colors or passing!).
    let (ledger_exhausted, stats_exhausted) =
        wodget::analysis::a11y::analyse_checked_with_contrast_budget(&checked, "en", false, 10);
    assert!(
        stats_exhausted.budget_exhausted,
        "tight budget must trip deterministically: {stats_exhausted:?}"
    );
    assert!(
        !ledger_exhausted.tier1_static.passed,
        "budget exhaustion must NEVER report Tier 1 pass"
    );
    let contrast_rule = ledger_exhausted
        .tier1_static
        .rules
        .iter()
        .find(|r| r.code == "A11Y_TOKEN_CONTRAST")
        .unwrap();
    assert_eq!(contrast_rule.status, "unresolved");
    assert!(
        ledger_exhausted
            .tier3_human_review
            .unresolved_contrast
            .iter()
            .any(|u| u.reason.contains("budget")),
        "Tier 3 must explain budget exhaustion: {:?}",
        ledger_exhausted.tier3_human_review.unresolved_contrast
    );

    // 3. Divergent conditional override -> unresolved (not stale pass).
    let divergent = r#"
app "DivergentCondAlias" {
  layout workspace;
  tokens {
    --base: #111111;
    --mid: var(--base);
    --ink: var(--mid);
    --paper: #ffffff;
  }
  style {
    @media (min-width: 720px) { :root { --mid: #eeeeee; } }
    .card { color: var(--ink); background: var(--paper); }
  }
  actor main { view { <div class="card">Divergent</div> } }
}
"#;
    let (_, ledger_div) = check_default(divergent, &["main"]);
    assert!(!ledger_div.tier1_static.passed);
    assert!(!ledger_div.tier3_human_review.unresolved_contrast.is_empty());

    // 4. Independent light & dark scopes (without cycle) through full IR compilation:
    let independent_schemes = r#"
app "IndependentSchemesContrast" {
  layout workspace;
  tokens {
    light {
      --ink: #111111;
      --paper: #ffffff;
    }
    dark {
      --ink: #222222;
      --paper: #111111;
    }
  }
  style {
    .themed { color: var(--ink); background: var(--paper); }
  }
  actor main {
    view {
      <div class="themed">Pass in light, fail in dark</div>
    }
  }
}
"#;
    let (_, ledger_schemes) = check_default(independent_schemes, &["main"]);
    assert!(
        ledger_schemes
            .tier1_static
            .diagnostics
            .iter()
            .any(|d| d.code == "A11Y_TOKEN_CONTRAST" && d.message.contains("dark theme")),
        "dark theme failure must be evaluated independently from light theme cache: {:?}",
        ledger_schemes.tier1_static.diagnostics
    );
    assert!(
        !ledger_schemes
            .tier1_static
            .diagnostics
            .iter()
            .any(|d| d.code == "A11Y_TOKEN_CONTRAST" && d.message.contains("light theme")),
        "light theme must remain passing: {:?}",
        ledger_schemes.tier1_static.diagnostics
    );

    // 5. Cyclic alias + independent non-cyclic light/dark scopes via AST (before
    //    `styles::validate_with_tokens` rejects cycles): cycles never poison unrelated
    //    scopes or cache incomplete traversals!
    let cyclic_and_schemes = r#"
app "CyclicAndIndependentSchemes" {
  layout workspace;
  tokens {
    light {
      --a: var(--b);
      --b: var(--a);
      --ink: #111111;
      --paper: #ffffff;
    }
    dark {
      --a: #eeeeee;
      --ink: #222222;
      --paper: #111111;
    }
  }
  style {
    .cyc { color: var(--a); background: var(--paper); }
    .themed { color: var(--ink); background: var(--paper); }
  }
  actor main {
    view {
      <div class="cyc">Cycle in light, concrete in dark</div>
      <div class="themed">Pass in light, fail in dark</div>
    }
  }
}
"#;
    let (_, ledger_cyc) = analyse_ast(&parser::parse(cyclic_and_schemes).unwrap(), "en", false);
    assert!(
        ledger_cyc
            .tier3_human_review
            .unresolved_contrast
            .iter()
            .any(|u| u.scheme == "light" && u.reason.contains("cyclic")),
        "light cyclic alias must record cyclic unresolved: {:?}",
        ledger_cyc.tier3_human_review.unresolved_contrast
    );
    assert!(
        ledger_cyc
            .tier1_static
            .diagnostics
            .iter()
            .any(|d| d.code == "A11Y_TOKEN_CONTRAST" && d.message.contains("dark theme")),
        "dark theme failure must be evaluated independently from light theme cache: {:?}",
        ledger_cyc.tier1_static.diagnostics
    );

    // 6. Depth exhaustion (exceeding css_variable_depth = 32) via AST -> unresolved cleanly!
    let mut deep_tokens = String::from("--d0: #111111; --paper: #ffffff; ");
    for i in 1..=36 {
        deep_tokens.push_str(&format!("--d{i}: var(--d{}); ", i - 1));
    }
    let deep_src = format!(
        r#"app "DeepAliasDepth" {{
  layout workspace;
  tokens {{ {deep_tokens} }}
  style {{ .deep {{ color: var(--d36); background: var(--paper); }} }}
  actor main {{ view {{ <div class="deep">Too deep</div> }} }}
}}"#
    );
    let (_, ledger_deep) = analyse_ast(&parser::parse(&deep_src).unwrap(), "en", false);
    assert!(!ledger_deep.tier1_static.passed);
    assert!(
        ledger_deep
            .tier3_human_review
            .unresolved_contrast
            .iter()
            .any(|u| u.reason.contains("depth")),
        "depth exhaustion must record unresolved: {:?}",
        ledger_deep.tier3_human_review.unresolved_contrast
    );
}

#[test]
fn r2_p1_03_polarity_effect_and_focus_aware_keyboard_operability() {
    // 1. Exact P1-03 prompt repro: negated key condition (`k != "Enter" && k != " "`) MUST FAIL!
    let negated_keys = r#"
app "NegatedKeyHandler" {
  layout workspace;
  actor main {
    state n: number = 0;
    action save() { set n = n + 1; }
    action on_key(k: text) {
      if (k != "Enter" && k != " ") {
        set n = n + 1;
      }
    }
    view {
      <div role="button" tabindex={0} on:click={save()} on:keydown={on_key(event.key)}>Save</div>
    }
  }
}
"#;
    assert_eq!(
        check_strict_wcag(negated_keys, &["main"])
            .expect_err("negated key condition must fail A11Y_CLICKABLE_NON_INTERACTIVE")
            .code,
        "A11Y_CLICKABLE_NON_INTERACTIVE"
    );
    let (ast_neg, _) = analyse_ast(&parser::parse(negated_keys).unwrap(), "en", true);
    assert!(
        ast_neg
            .iter()
            .any(|d| d.code == "A11Y_CLICKABLE_NON_INTERACTIVE")
    );

    // 2. Else-branch activation under negated guard (`if (k != "Enter" && k != " ") {} else { set n = n + 1; }`) -> PASS!
    let else_activates = r#"
app "ElseBranchActivates" {
  layout workspace;
  actor main {
    state n: number = 0;
    action save() { set n = n + 1; }
    action on_key(k: text) {
      if (k != "Enter" && k != " ") {
      } else {
        set n = n + 1;
      }
    }
    view {
      <div role="button" tabindex={0} on:click={save()} on:keydown={on_key(event.key)}>Save</div>
    }
  }
}
"#;
    assert!(
        check_strict_wcag(else_activates, &["main"])
            .expect("else-branch activation for Enter/Space must pass")
            .tier1_static
            .passed
    );

    // 3. Key literal in unrelated data / unconditioned effect -> MUST FAIL and record Tier 3 review!
    let unrelated_data = r#"
app "UnrelatedDataKeyLiteral" {
  layout workspace;
  actor main {
    state n: number = 0;
    state label: text = "";
    state flag: bool = true;
    action save() { set n = n + 1; }
    action on_key(k: text) {
      if (flag) {
        set label = "Enter";
        set n = n + 1;
      }
    }
    view {
      <div role="button" tabindex={0} on:click={save()} on:keydown={on_key(event.key)}>Save</div>
    }
  }
}
"#;
    assert_eq!(
        check_strict_wcag(unrelated_data, &["main"])
            .expect_err("unconditioned handler ignoring event.key must fail")
            .code,
        "A11Y_CLICKABLE_NON_INTERACTIVE"
    );
    let (_, ledger_unc) = check_default(unrelated_data, &["main"]);
    assert!(
        ledger_unc
            .tier3_human_review
            .composite_widgets
            .iter()
            .any(|w| w.label.contains("uncertain keyboard handler")),
        "uncertain handler must remain visible in Tier 3 checklist: {:?}",
        ledger_unc.tier3_human_review.composite_widgets
    );

    // 4. Positive Enter/Space check that mutates UNRELATED state (not click's state `n`) -> MUST FAIL!
    let unrelated_effect = r#"
app "UnrelatedEffectKeyHandler" {
  layout workspace;
  actor main {
    state n: number = 0;
    state hover_count: number = 0;
    action save() { set n = n + 1; }
    action on_key(k: text) {
      if (k == "Enter" || k == " ") {
        set hover_count = hover_count + 1;
      }
    }
    view {
      <div role="button" tabindex={0} on:click={save()} on:keydown={on_key(event.key)}>Save</div>
    }
  }
}
"#;
    assert_eq!(
        check_strict_wcag(unrelated_effect, &["main"])
            .expect_err("keydown modifying unrelated state must fail")
            .code,
        "A11Y_CLICKABLE_NON_INTERACTIVE"
    );
    let (ast_unrel, _) = analyse_ast(&parser::parse(unrelated_effect).unwrap(), "en", true);
    assert!(
        ast_unrel
            .iter()
            .any(|d| d.code == "A11Y_CLICKABLE_NON_INTERACTIVE")
    );

    // 5. Negated helper function (`!(k == "Enter" || k == " ")`) -> MUST FAIL!
    let negated_helper = r#"
app "NegatedHelperKeyHandler" {
  layout workspace;
  fn not_activate(k: text) -> bool = !(k == "Enter" || k == " ");
  actor main {
    state n: number = 0;
    action save() { set n = n + 1; }
    action on_key(k: text) {
      if (not_activate(k)) { set n = n + 1; }
    }
    view {
      <div role="button" tabindex={0} on:click={save()} on:keydown={on_key(event.key)}>Save</div>
    }
  }
}
"#;
    assert_eq!(
        check_strict_wcag(negated_helper, &["main"])
            .expect_err("negated helper function must fail")
            .code,
        "A11Y_CLICKABLE_NON_INTERACTIVE"
    );

    // 6. No-op handler -> MUST FAIL!
    let noop_handler = r#"
app "NoopKeyHandler" {
  layout workspace;
  actor main {
    state n: number = 0;
    action save() { set n = n + 1; }
    action on_key(k: text) {
      if (k == "Enter" || k == " ") {}
    }
    view {
      <div role="button" tabindex={0} on:click={save()} on:keydown={on_key(event.key)}>Save</div>
    }
  }
}
"#;
    assert_eq!(
        check_strict_wcag(noop_handler, &["main"])
            .expect_err("no-op keydown handler must fail")
            .code,
        "A11Y_CLICKABLE_NON_INTERACTIVE"
    );

    // 7. Genuine dynamic aria-activedescendant listbox (updates `active` referenced by
    //    `aria-activedescendant` on Arrow keys AND activates `chosen` on Enter/Space) -> PASS!
    let valid_activedescendant = r#"
app "ValidActivedescendantListbox" {
  layout workspace;
  actor main {
    ref opt0: element_ref<option>;
    ref opt1: element_ref<option>;
    state active: number = 0;
    state chosen: number = 0;
    action pick(i: number) { set chosen = i; }
    action on_list_key(k: text) {
      if (k == "ArrowDown") { set active = 1; }
      if (k == "ArrowUp") { set active = 0; }
      if (k == "Enter" || k == " ") { set chosen = active; }
    }
    view {
      <div role="listbox" aria-label="Choices" tabindex={0} aria-activedescendant={if active == 0 then opt0 else opt1} on:keydown={on_list_key(event.key)}>
        <div ref={opt0} role="option" aria-selected={active == 0} on:click={pick(0)}>One</div>
        <div ref={opt1} role="option" aria-selected={active == 1} on:click={pick(1)}>Two</div>
      </div>
    }
  }
}
"#;
    assert!(
        check_strict_wcag(valid_activedescendant, &["main"])
            .expect("genuine dynamic aria-activedescendant listbox must pass")
            .tier1_static
            .passed
    );

    // 8. Fake aria-activedescendant listbox whose Arrow handler mutates an UNRELATED state -> FAIL!
    let fake_activedescendant = r#"
app "FakeActivedescendantListbox" {
  layout workspace;
  actor main {
    ref opt0: element_ref<option>;
    ref opt1: element_ref<option>;
    state active: number = 0;
    state unrelated: number = 0;
    state chosen: number = 0;
    action pick(i: number) { set chosen = i; }
    action on_list_key(k: text) {
      if (k == "ArrowDown") { set unrelated = 1; }
      if (k == "ArrowUp") { set unrelated = 0; }
      if (k == "Enter" || k == " ") { set chosen = active; }
    }
    view {
      <div role="listbox" aria-label="Choices" tabindex={0} aria-activedescendant={if active == 0 then opt0 else opt1} on:keydown={on_list_key(event.key)}>
        <div ref={opt0} role="option" aria-selected={active == 0} on:click={pick(0)}>One</div>
        <div ref={opt1} role="option" aria-selected={active == 1} on:click={pick(1)}>Two</div>
      </div>
    }
  }
}
"#;
    assert_eq!(
        check_strict_wcag(fake_activedescendant, &["main"])
            .expect_err(
                "listbox whose Arrow keys never update aria-activedescendant state must fail"
            )
            .code,
        "A11Y_CLICKABLE_NON_INTERACTIVE"
    );
}

#[test]
fn r2_p2_01_three_way_accessible_names_and_scoped_aria_labelledby() {
    // 1. Caption initialized to empty string `""` -> known reachable empty name MUST FAIL (IR + AST)!
    let empty_init_caption = r#"
app "EmptyInitCaption" {
  layout workspace;
  actor main {
    state caption: text = "";
    action go() {}
    view { <button type="button" on:click={go()}>{caption}</button> }
  }
}
"#;
    assert_eq!(
        check_strict_wcag(empty_init_caption, &["main"])
            .expect_err("state caption initialized to empty string must fail A11Y_INTERACTIVE_NAME")
            .code,
        "A11Y_INTERACTIVE_NAME"
    );
    let (ast_empty_cap, _) = analyse_ast(&parser::parse(empty_init_caption).unwrap(), "en", true);
    assert!(
        ast_empty_cap
            .iter()
            .any(|d| d.code == "A11Y_INTERACTIVE_NAME"),
        "AST must also reject state caption initialized to empty string"
    );

    // 2. Unknown runtime caption (initialized non-empty, mutated by runtime input) -> MUST NOT
    //    violate and MUST NOT silently pass; must report `"unresolved"` in Tier 1 + Tier 3 checklist!
    let unknown_runtime_caption = r#"
app "UnknownRuntimeCaption" {
  layout workspace;
  actor main {
    state caption: text = "Save";
    action set_caption(next: text) { set caption = next; }
    action go() {}
    view { <button type="button" on:click={go()}>{caption}</button> }
  }
}
"#;
    let (_, ledger_unk) = check_default(unknown_runtime_caption, &["main"]);
    assert_eq!(
        ledger_unk.tier1_static.violation_count, 0,
        "unknown runtime caption must not emit a false violation"
    );
    assert!(
        !ledger_unk.tier1_static.passed,
        "aggregate tier1_static.passed must NEVER silently pass unresolved names"
    );
    let name_rule = ledger_unk
        .tier1_static
        .rules
        .iter()
        .find(|r| r.code == "A11Y_INTERACTIVE_NAME")
        .unwrap();
    assert_eq!(name_rule.status, "unresolved");
    assert_eq!(ledger_unk.tier3_human_review.unresolved_names.len(), 1);
    let u = &ledger_unk.tier3_human_review.unresolved_names[0];
    assert_eq!(u.code, "A11Y_INTERACTIVE_NAME");
    assert_eq!(u.actor, "main");
    assert_eq!(u.branch, "view");
    assert_eq!(u.tag, "button");
    assert!(u.line > 0);
    assert!(!u.reason.is_empty());

    // Strict mode (--require-wcag-aa) does not treat unresolved-only runtime names as hard violations,
    // while keeping tier1_static.passed == false and rule status == "unresolved" (CLI parity).
    let strict_unk = check_strict_wcag(unknown_runtime_caption, &["main"])
        .expect("unresolved-only runtime name must not emit a hard false-positive violation");
    assert_eq!(strict_unk.tier1_static.violation_count, 0);
    assert!(!strict_unk.tier1_static.passed);
    assert_eq!(
        strict_unk
            .tier1_static
            .rules
            .iter()
            .find(|r| r.code == "A11Y_INTERACTIVE_NAME")
            .unwrap()
            .status,
        "unresolved"
    );
    assert_eq!(strict_unk.tier3_human_review.unresolved_names.len(), 1);

    let (_, ast_unk_ledger) = analyse_ast(
        &parser::parse(unknown_runtime_caption).unwrap(),
        "en",
        false,
    );
    assert!(!ast_unk_ledger.tier1_static.passed);
    assert!(
        !ast_unk_ledger
            .tier3_human_review
            .unresolved_names
            .is_empty()
    );

    // Backwards-compatible ledger deserialization: older JSON without `unresolved_names` parses cleanly.
    let mut raw_val: serde_json::Value = serde_json::to_value(&ledger_unk).unwrap();
    raw_val["tier3_human_review"]
        .as_object_mut()
        .unwrap()
        .remove("unresolved_names");
    let decoded_old: WcagLedger = serde_json::from_value(raw_val).unwrap();
    assert!(decoded_old.tier3_human_review.unresolved_names.is_empty());

    // 3. Non-empty `aria-labelledby` reference list pointing to empty text -> MUST FAIL (IR + AST)!
    let empty_labelledby_ref = r#"
app "EmptyLabelledByRef" {
  layout workspace;
  actor main {
    ref empty_lbl: element_ref<element>;
    action go() {}
    view {
      <span ref={empty_lbl}></span>
      <button type="button" aria-labelledby={[empty_lbl]} on:click={go()}></button>
    }
  }
}
"#;
    assert_eq!(
        check_strict_wcag(empty_labelledby_ref, &["main"])
            .expect_err("aria-labelledby pointing only to empty target must fail")
            .code,
        "A11Y_INTERACTIVE_NAME"
    );
    let (ast_lb_empty, _) = analyse_ast(&parser::parse(empty_labelledby_ref).unwrap(), "en", true);
    assert!(
        ast_lb_empty
            .iter()
            .any(|d| d.code == "A11Y_INTERACTIVE_NAME")
    );

    // 4. Multiple `aria-labelledby` targets with meaningful combined text -> PASS!
    let multi_labelledby_ok = r#"
app "MultiLabelledByCombined" {
  layout workspace;
  actor main {
    ref empty_lbl: element_ref<element>;
    ref good_lbl: element_ref<element>;
    action go() {}
    view {
      <span ref={empty_lbl}></span>
      <span ref={good_lbl}>Confirm Order</span>
      <button type="button" aria-labelledby={[empty_lbl, good_lbl]} on:click={go()}></button>
      <span id="empty-static">   </span>
      <span id="good-static">Submit Form</span>
      <button type="button" aria-labelledby="empty-static good-static" on:click={go()}></button>
    }
  }
}
"#;
    assert!(
        check_strict_wcag(multi_labelledby_ok, &["main"])
            .expect("multiple aria-labelledby targets with meaningful combined text must pass")
            .tier1_static
            .passed
    );

    // 5. Conditionally absent `aria-labelledby` target -> MUST FAIL!
    let cond_absent_target = r#"
app "CondAbsentLabelledBy" {
  layout workspace;
  actor main {
    state show: bool = true;
    action go() {}
    view {
      {#if show}<span id="maybe-lbl">Publish</span>{/if}
      <button type="button" aria-labelledby="maybe-lbl" on:click={go()}></button>
    }
  }
}
"#;
    assert_eq!(
        check_strict_wcag(cond_absent_target, &["main"])
            .expect_err("conditionally absent aria-labelledby target must fail")
            .code,
        "A11Y_INTERACTIVE_NAME"
    );

    // 6. Cyclic `aria-labelledby` targets -> must terminate cleanly and FAIL!
    let cyclic_labelledby = r#"
app "CyclicLabelledBy" {
  layout workspace;
  actor main {
    action go() {}
    view {
      <span id="lbl-a" aria-labelledby="lbl-b"></span>
      <span id="lbl-b" aria-labelledby="lbl-a"></span>
      <button type="button" aria-labelledby="lbl-a" on:click={go()}></button>
    }
  }
}
"#;
    assert_eq!(
        check_strict_wcag(cyclic_labelledby, &["main"])
            .expect_err("cyclic empty aria-labelledby must terminate and fail")
            .code,
        "A11Y_INTERACTIVE_NAME"
    );

    // 7. Valid independent fallback (`aria-label`) rescues empty `aria-labelledby` / empty `<label>`!
    let independent_fallback = r#"
app "IndependentFallbackLabel" {
  layout workspace;
  actor main {
    state v: text = "";
    action go() {}
    view {
      <span id="empty-lb"></span>
      <button type="button" aria-labelledby="empty-lb" aria-label="Fallback Action" on:click={go()}></button>
      <label for="fld"></label>
      <input id="fld" type="text" aria-label="Independent Email" bind:value={v}>
    }
  }
}
"#;
    assert!(
        check_strict_wcag(independent_fallback, &["main"])
            .expect("valid independent aria-label fallback must pass")
            .tier1_static
            .passed
    );
}

#[test]
fn r2_p2_02_component_scoped_static_label_ids_match_emitted_dom() {
    // 1. Two sibling components both using local `id="email"`, only one labeled —
    //    unlabeled input MUST be diagnosed regardless of sibling order!
    let sibling_order_ab = r#"
app "SiblingLocalIdsAB" {
  layout workspace;
  component LabeledEmail {
    state v: text = "";
    action edit(next: text) { set v = next; }
    view {
      <div>
        <label for="email">Work Email</label>
        <input id="email" type="text" value={v} on:input={edit(event.value)}>
      </div>
    }
  }
  component UnlabeledEmail {
    state v: text = "";
    action edit(next: text) { set v = next; }
    view {
      <div>
        <input id="email" type="text" value={v} on:input={edit(event.value)}>
      </div>
    }
  }
  actor main {
    view {
      <LabeledEmail></LabeledEmail>
      <UnlabeledEmail></UnlabeledEmail>
    }
  }
}
"#;
    assert_eq!(
        check_strict_wcag(sibling_order_ab, &["main"])
            .expect_err(
                "sibling component static label id must NOT satisfy UnlabeledEmail (A then B)"
            )
            .code,
        "A11Y_CONTROL_LABEL"
    );

    let sibling_order_ba = sibling_order_ab.replace(
        "<LabeledEmail></LabeledEmail>\n      <UnlabeledEmail></UnlabeledEmail>",
        "<UnlabeledEmail></UnlabeledEmail>\n      <LabeledEmail></LabeledEmail>",
    );
    assert_eq!(
        check_strict_wcag(&sibling_order_ba, &["main"])
            .expect_err(
                "sibling component static label id must NOT satisfy UnlabeledEmail (B then A)"
            )
            .code,
        "A11Y_CONTROL_LABEL"
    );

    // 2. Parent/child static ID collision (both directions) MUST FAIL!
    //    Parent has its own valid `<label for="email">` + `<input id="email">` (so DOM_REFERENCE passes),
    //    while ChildField has an unlabeled `<input id="email">`: parent's label MUST NOT satisfy child!
    let parent_label_child_input = r#"
app "ParentLabelChildInput" {
  layout workspace;
  component ChildField {
    state v: text = "";
    action edit(next: text) { set v = next; }
    view { <input id="email" type="text" value={v} on:input={edit(event.value)}> }
  }
  actor main {
    state pv: text = "";
    view {
      <label for="email">Parent Email</label>
      <input id="email" type="text" bind:value={pv}>
      <ChildField></ChildField>
    }
  }
}
"#;
    assert_eq!(
        check_strict_wcag(parent_label_child_input, &["main"])
            .expect_err("parent static <label for=email> cannot cross component scopeId into child")
            .code,
        "A11Y_CONTROL_LABEL"
    );

    let child_label_parent_input = r#"
app "ChildLabelParentInput" {
  layout workspace;
  component ChildLabel {
    state cv: text = "";
    action edit(next: text) { set cv = next; }
    view {
      <div>
        <label for="email">Child Email</label>
        <input id="email" type="text" value={cv} on:input={edit(event.value)}>
      </div>
    }
  }
  actor main {
    state v: text = "";
    view {
      <ChildLabel></ChildLabel>
      <input id="email" type="text" bind:value={v}>
    }
  }
}
"#;
    assert_eq!(
        check_strict_wcag(child_label_parent_input, &["main"])
            .expect_err(
                "child static <label for=email> cannot leak out of component scopeId to parent"
            )
            .code,
        "A11Y_CONTROL_LABEL"
    );

    // 3. Repeated instances of the same component (one labeled, one unlabeled) -> MUST FAIL!
    let repeated_instances = r#"
app "RepeatedComponentStaticIds" {
  layout workspace;
  component EmailField {
    prop with_label: bool;
    state v: text = "";
    action edit(next: text) { set v = next; }
    view {
      <div>
        {#if with_label}<label for="email">Email</label>{/if}
        <input id="email" type="text" value={v} on:input={edit(event.value)}>
      </div>
    }
  }
  actor main {
    view {
      <EmailField with_label={true}></EmailField>
      <EmailField with_label={false}></EmailField>
    }
  }
}
"#;
    assert_eq!(
        check_strict_wcag(repeated_instances, &["main"])
            .expect_err(
                "second instance without label must fail despite first instance having id=email"
            )
            .code,
        "A11Y_CONTROL_LABEL"
    );

    // 4. Keyed rows (`#each`): outer static `<label for="row-val">` CANNOT cross into `#each` row
    //    (each row allocates fresh `scopeId`), while row-local `<label for="row-val">` and keyed refs PASS!
    let outer_label_each_row = r#"
app "OuterLabelEachRow" {
  layout workspace;
  record Row { id: text; }
  actor main {
    state rows: list<Row> = [{ id: "r1" }];
    state ov: text = "";
    state v: text = "";
    view {
      <label for="row-val">Outer Row</label>
      <input id="row-val" type="text" bind:value={ov}>
      {#each rows as row key row.id}
        <input id="row-val" type="text" bind:value={v}>
      {/each}
    }
  }
}
"#;
    assert_eq!(
        check_strict_wcag(outer_label_each_row, &["main"])
            .expect_err("outer static label for=row-val cannot cross into #each row scopeId")
            .code,
        "A11Y_CONTROL_LABEL"
    );

    let row_local_and_exported_ref = r#"
app "ValidLocalRowAndExportedRef" {
  layout workspace;
  record Row { id: text; }
  component ExportedInput {
    ref input_el: element_ref<text_input>;
    export ref input_el;
    state v: text = "";
    action edit(next: text) { set v = next; }
    view { <input ref={input_el} type="text" value={v} on:input={edit(event.value)}> }
  }
  component WrappedChildInput {
    state v: text = "";
    action edit(next: text) { set v = next; }
    view { <input type="text" value={v} on:input={edit(event.value)}> }
  }
  actor main {
    ref exp: element_ref<text_input>;
    refs row_inputs: element_ref<text_input> keyed text;
    state rows: list<Row> = [{ id: "r1" }];
    state v: text = "";
    view {
      <label for="local-field">Local Field</label>
      <input id="local-field" type="text" bind:value={v}>
      {#each rows as row key row.id}
        <div>
          <label for="row-val">Row Value</label>
          <input id="row-val" type="text" bind:value={v}>
          <label for={row_inputs[row.id]}>Keyed Row</label>
          <input ref={row_inputs[row.id]} type="text" bind:value={v}>
        </div>
      {/each}
      <label for={exp}>Exported Input</label>
      <ExportedInput ref:input_el={exp}></ExportedInput>
      <label>Wrapped Label <WrappedChildInput></WrappedChildInput></label>
    }
  }
}
"#;
    assert!(
        check_strict_wcag(row_local_and_exported_ref, &["main"])
            .expect(
                "valid local pair, row-local pair, keyed-ref row, exported ref, and wrapping label must pass"
            )
            .tier1_static
            .passed
    );
}

#[test]
fn r2_review_r5_regressions_contrast_memo_nested_if_and_tier2_upsert() {
    // 1. P1-02: Split ancestor `background` + inherited `color` on descendant text MUST FAIL!
    let split_ancestor_bg_inherited_color = r#"
app "SplitAncestorBgInheritedColor" {
  layout workspace;
  tokens {
    light {
      --ink: #eeeeee;
      --paper: #ffffff;
    }
  }
  style {
    body { color: var(--ink); background: #000000; }
    .card { background: var(--paper); }
  }
  actor main {
    view {
      <div class="card"><p>Low contrast inherited text</p></div>
    }
  }
}
"#;
    assert_eq!(
        check_strict_wcag(split_ancestor_bg_inherited_color, &["main"])
            .expect_err(
                "ancestor .card background + inherited body color on <p> must fail contrast"
            )
            .code,
        "A11Y_TOKEN_CONTRAST"
    );
    let (ast_split_diags, _) = analyse_ast(
        &parser::parse(split_ancestor_bg_inherited_color).unwrap(),
        "en",
        true,
    );
    assert!(
        ast_split_diags
            .iter()
            .any(|d| d.code == "A11Y_TOKEN_CONTRAST"),
        "AST must also diagnose split ancestor background + inherited color on descendant text"
    );

    // 2. P1-02: Unconditional `background: transparent` must NOT skip conditional `@media` bg overrides!
    let transparent_base_with_cond_bg = r#"
app "TransparentBaseCondBg" {
  layout workspace;
  tokens {
    light {
      --ink: #111111;
      --paper: #ffffff;
      --bad-bg: #181818;
    }
  }
  style {
    body { background: var(--paper); color: var(--ink); }
    .chip { background: transparent; color: var(--ink); }
    @media (min-width: 600px) {
      .chip { background: var(--bad-bg); }
    }
  }
  actor main {
    view { <span class="chip">Conditional bg chip</span> }
  }
}
"#;
    let (_, ledger_trans) = check_default(transparent_base_with_cond_bg, &["main"]);
    assert!(
        !ledger_trans.tier1_static.passed,
        "conditional background override after `background: transparent` must not silently pass"
    );
    assert!(
        !ledger_trans
            .tier3_human_review
            .unresolved_contrast
            .is_empty(),
        "conditional background override after `background: transparent` must record Tier 3 unresolved contrast"
    );

    // 3. P1-04: Depth-limit exhaustion must NEVER poison `var_memo` for shorter chains, AND depth
    //    is incremented once per hop (so a 24-hop chain resolves cleanly while a 35-hop chain hits limit)!
    let mut chain_decls = String::from("      --d0: #eeeeee;\n      --paper: #ffffff;\n");
    for i in 1..=35 {
        chain_decls.push_str(&format!("      --d{i}: var(--d{});\n", i - 1));
    }
    let depth_memo_src = format!(
        r#"
app "DepthLimitNoMemoPoison" {{
  layout workspace;
  tokens {{
    light {{
{chain_decls}    }}
  }}
  style {{
    .too-deep {{ color: var(--d35); background: var(--paper); }}
    .mid-ok-depth {{ color: var(--d24); background: var(--paper); }}
    .short-bad {{ color: var(--d10); background: var(--paper); }}
  }}
  actor main {{
    view {{
      <div class="too-deep">Exceeds 32 hops</div>
      <div class="mid-ok-depth">24 hops resolves to #eeeeee</div>
      <div class="short-bad">10 hops must not see poisoned cache</div>
    }}
  }}
}}
"#
    );
    let (diags_depth, ledger_depth) =
        analyse_ast(&parser::parse(&depth_memo_src).unwrap(), "en", true);
    assert!(
        diags_depth.iter().any(|d| d.code == "A11Y_TOKEN_CONTRAST"),
        "short chain --d10 and 24-hop --d24 must still diagnose #eeeeee on #ffffff after --d35 hits depth limit: {diags_depth:?}"
    );
    assert!(
        ledger_depth
            .tier3_human_review
            .unresolved_contrast
            .iter()
            .any(|u| u.reason.contains("depth limit")),
        "35-hop --d35 must still record depth-limit unresolved reason in Tier 3"
    );

    // 4. P2-01: Nested `#if` `aria-labelledby` targets must NOT be falsely promoted to `always_present = true`!
    //    (Test both dynamic `ref` in IR+AST and static `id` in AST.)
    let nested_if_ref_labelledby = r#"
app "NestedIfRefLabelledBy" {
  layout workspace;
  actor main {
    ref lbl: element_ref<element>;
    state a: bool = true;
    state b: bool = false;
    action go() {}
    view {
      {#if a}
        {#if b}<span ref={lbl}>Yes</span>{/if}
      {:else}
        <span ref={lbl}>No</span>
      {/if}
      <button type="button" aria-labelledby={[lbl]} on:click={go()}></button>
    }
  }
}
"#;
    assert_eq!(
        check_strict_wcag(nested_if_ref_labelledby, &["main"])
            .expect_err(
                "nested #if where `a && !b` omits ref={lbl} must fail A11Y_INTERACTIVE_NAME"
            )
            .code,
        "A11Y_INTERACTIVE_NAME"
    );
    let (ast_nested_ref_diags, _) = analyse_ast(
        &parser::parse(nested_if_ref_labelledby).unwrap(),
        "en",
        true,
    );
    assert!(
        ast_nested_ref_diags
            .iter()
            .any(|d| d.code == "A11Y_INTERACTIVE_NAME"),
        "AST must also reject nested #if conditionally-absent ref aria-labelledby target"
    );

    let nested_if_static_labelledby = r#"
app "NestedIfStaticLabelledBy" {
  layout workspace;
  actor main {
    state a: bool = true;
    state b: bool = false;
    action go() {}
    view {
      {#if a}
        {#if b}<span id="lbl">Yes</span>{/if}
      {:else}
        <span id="lbl">No</span>
      {/if}
      <button type="button" aria-labelledby="lbl" on:click={go()}></button>
    }
  }
}
"#;
    let (ast_nested_diags, _) = analyse_ast(
        &parser::parse(nested_if_static_labelledby).unwrap(),
        "en",
        true,
    );
    assert!(
        ast_nested_diags
            .iter()
            .any(|d| d.code == "A11Y_INTERACTIVE_NAME"),
        "AST must reject nested #if conditionally-absent static id aria-labelledby target"
    );

    // Positive control: both branches unconditionally guarantee ref={lbl} -> PASS!
    let guaranteed_if_labelledby = r#"
app "GuaranteedIfLabelledBy" {
  layout workspace;
  actor main {
    ref lbl: element_ref<element>;
    state a: bool = true;
    action go() {}
    view {
      {#if a}
        <span ref={lbl}>Yes</span>
      {:else}
        <span ref={lbl}>No</span>
      {/if}
      <button type="button" aria-labelledby={[lbl]} on:click={go()}></button>
    }
  }
}
"#;
    assert!(
        check_strict_wcag(guaranteed_if_labelledby, &["main"])
            .expect("both branches unconditionally providing ref={lbl} must pass")
            .tier1_static
            .passed
    );

    // 5. P2-05: `Tier2BrowserReport::record_status` must upsert `WCAG_1_4_4_VIEWPORT_DPR_EMULATION`
    //    (with wcag_sc ["1.4.4"]) and include it in aggregate rollup!
    let mut t2 = Tier2BrowserReport::not_run();
    for id in [
        "WCAG_1_4_4_RESIZE_TEXT_200",
        "WCAG_1_4_10_REFLOW_320",
        "WCAG_1_4_3_COMPUTED_CONTRAST",
        "WCAG_2_4_7_FOCUS_VISIBLE",
        "WCAG_2_4_11_FOCUS_NOT_OBSCURED",
        "WCAG_2_5_8_TARGET_SIZE_24PX",
        "WCAG_4_1_3_STATUS_MESSAGES",
    ] {
        t2.record_status(id, Tier2CheckStatus::Pass, None, None, "ok");
    }
    assert_eq!(t2.status, "pass");
    t2.record_status(
        "WCAG_1_4_4_VIEWPORT_DPR_EMULATION",
        Tier2CheckStatus::Partial,
        Some("640x400@2x emulation".into()),
        Some("viewport/DPR emulation".into()),
        "layout ok; real browser zoom unverified",
    );
    let dpr_entry = t2
        .checks
        .iter()
        .find(|c| c.id == "WCAG_1_4_4_VIEWPORT_DPR_EMULATION")
        .expect("record_status must upsert WCAG_1_4_4_VIEWPORT_DPR_EMULATION");
    assert_eq!(dpr_entry.wcag_sc, vec!["1.4.4".to_owned()]);
    assert_eq!(dpr_entry.status, "partial");
    assert_eq!(
        t2.status, "partial",
        "upserted partial emulation check must roll up into aggregate status"
    );
}
