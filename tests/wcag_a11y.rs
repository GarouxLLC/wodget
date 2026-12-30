use std::collections::BTreeMap;
use wodget::{
    Severity,
    analysis::a11y::{ALL_RULES, WcagLedger, analyse_ast},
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
