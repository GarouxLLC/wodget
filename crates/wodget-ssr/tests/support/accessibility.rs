//! Real browser input, accessible names and scoped layout on each retained path.
use super::*;

#[path = "locale.rs"]
mod locale;

const SCOPED: &str = include_str!("../../../../fixtures/language/workflows/scoped.wodget");

#[test]
#[ignore = "requires Chromium"]
fn staged_live_writes_only_publish_final_values() {
    let mut browser = BrowserSession::launch();
    let script = concat!(
        "(() => {\n",
        include_str!("../../../../src/backends/wasm/dom_shell/assets/core/stage_listeners.mjs"),
        "\n",
        include_str!("../../../../src/backends/wasm/dom_shell/assets/staged/apply.mjs"),
        "\n",
        include_str!("live-writes.js"),
        "\n})()"
    );
    assert_eq!(browser.cdp.eval_promise(script).unwrap(), true);
}
const POLICY_SCOPED: &str = r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"orders":{"reads":[],"uses":[]},"review":{"reads":[],"uses":[]}}}"#;

#[test]
fn strict_overlay_requires_explicit_layout_grant() {
    use wodget::{
        check::{CheckOptions, Policy, check_profile_with_options},
        web::profile::Profile,
    };
    let policy = Policy::from_json(POLICY_SCOPED).unwrap();
    for granted in [true, false] {
        let source = if granted {
            SCOPED.into()
        } else {
            SCOPED.replace(" overlay=\"true\"", "")
        };
        let app = wodget::parser::parse(&source).unwrap();
        let result = check_profile_with_options(
            &app,
            &policy,
            Profile::Uix1,
            CheckOptions {
                strict_css: true,
                require_wcag_aa: true,
            },
        );
        if granted {
            result.unwrap();
        } else {
            assert_eq!(result.err().unwrap().code, "STRICT_CSS_POSITION_FIXED");
        }
    }
}

fn press(browser: &mut BrowserSession, key: &str, code: u8) {
    for event in ["keyDown", "keyUp"] {
        let text = if key == "Enter" && event == "keyDown" {
            "\r"
        } else {
            ""
        };
        browser
            .cdp
            .call(
                "Input.dispatchKeyEvent",
                json!({"type":event,"key":key,"code":key,"text":text,"windowsVirtualKeyCode":code}),
            )
            .unwrap();
    }
}

fn tab_to(browser: &mut BrowserSession, selector: &str) {
    let args = json!({"focus":selector});
    for _ in 0..12 {
        press(browser, "Tab", 9);
        if browser
            .cdp
            .eval_promise(&format!("{}({args})", include_str!("accessibility.js")))
            .unwrap()
            == true
        {
            return;
        }
    }
    panic!("keyboard could not reach {selector}");
}

fn wait_text(browser: &mut BrowserSession, selector: &str, value: &str) {
    let args = json!({"expect":[selector,value]});
    browser
        .cdp
        .eval_promise(&format!("{}({args})", include_str!("accessibility.js")))
        .unwrap();
}

// Web and WASM can split a label across several adjacent static text nodes.
// Inspect only the requested subtree so unrelated text cannot satisfy the check.
fn require_text(browser: &mut BrowserSession, selector: &str, expected: &str) {
    let doc = browser.cdp.call("DOM.getDocument", json!({})).unwrap();
    let el = browser
        .cdp
        .call(
            "DOM.querySelector",
            json!({"nodeId":doc["root"]["nodeId"],"selector":selector}),
        )
        .unwrap();
    let target = browser
        .cdp
        .call("DOM.describeNode", json!({"nodeId":el["nodeId"],"depth":1}))
        .unwrap();
    let tree = browser
        .cdp
        .call("Accessibility.getFullAXTree", json!({}))
        .unwrap();
    let nodes = tree["nodes"].as_array().unwrap();
    let mut text = String::new();
    for child in target["node"]["children"].as_array().unwrap() {
        if child["nodeType"] != 3 {
            continue;
        }
        if let Some(node) = nodes.iter().find(|n| {
            n["backendDOMNodeId"] == child["backendNodeId"]
                && n["ignored"] == false
                && n["role"]["value"] == "StaticText"
        }) {
            text.push_str(node["name"]["value"].as_str().unwrap());
        }
    }
    assert_eq!(text.trim(), expected, "{selector} {target}");
}

fn require_names(browser: &mut BrowserSession, names: &[(&str, &str)]) {
    let tree = browser
        .cdp
        .call("Accessibility.getFullAXTree", json!({}))
        .unwrap();
    let nodes = tree["nodes"].as_array().unwrap();
    for &(role, name) in names {
        assert!(
            nodes.iter().any(|n| n["ignored"] == false
                && n["role"]["value"] == role
                && n["name"]["value"] == name),
            "missing {role} named {name}"
        );
    }
}

#[test]
#[ignore = "requires Chromium and both runtime pairs"]
fn keyboard_accessibility_and_scoped_overlay_matrix() {
    let mut browser = BrowserSession::launch();
    browser.cdp.call("Accessibility.enable", json!({})).unwrap();
    browser
        .cdp
        .call(
            "Emulation.setDeviceMetricsOverride",
            json!({"width":320,"height":640,"deviceScaleFactor":1,"mobile":false}),
        )
        .unwrap();
    for (source, policy, scoped) in [
        (SCOPED, POLICY_SCOPED, true),
        (WORKFLOW, SALES_POLICY, false),
    ] {
        let modes = MODES
            .into_iter()
            .flat_map(|m| [(Some(m), false), (Some(m), true)]);
        for (mode, ssr) in std::iter::once((None, false)).chain(modes) {
            eprintln!("accessibility {mode:?} ssr={ssr} scoped={scoped}");
            let server = StaticServer::start(routes(source, policy, mode, ssr, Settings::Default));
            for (snapshot, enlarged) in [(true, false), (false, false), (false, true)] {
                if snapshot && !ssr {
                    continue;
                }
                browser.navigate(&format!(
                    "{}/{}",
                    server.base_url,
                    if snapshot { "static" } else { "" }
                ));
                let args = json!({"scoped":scoped,"hydrated":ssr&&!snapshot,"snapshot":snapshot,"enlarged":enlarged});
                let res = browser
                    .cdp
                    .eval_promise(&format!("{}({args})", include_str!("accessibility.js")))
                    .unwrap();
                if scoped {
                    // Both known white-on-dark pairs exceed the normal text baseline.
                    assert_eq!(
                        res,
                        json!([
                            ["rgb(255, 255, 255)", "rgb(16, 48, 96)", 16],
                            ["rgb(255, 255, 255)", "rgb(112, 16, 32)", 16]
                        ])
                    );
                }
                if snapshot {
                    continue;
                }
                let expected = if scoped {
                    require_names(&mut browser, &[("button", "Approve")]);
                    tab_to(&mut browser, ".approve");
                    browser
                        .cdp
                        .call("Emulation.setPageScaleFactor", json!({"pageScaleFactor":2}))
                        .unwrap();
                    let scale = browser
                        .cdp
                        .call("Page.getLayoutMetrics", json!({}))
                        .unwrap();
                    assert_eq!(scale["cssVisualViewport"]["scale"].as_f64(), Some(2.0));
                    let probe = include_str!("accessibility.js");
                    assert_eq!(
                        browser
                            .cdp
                            .eval_promise(&format!(r#"{probe}({{focus:".approve"}})"#))
                            .unwrap(),
                        true
                    );
                    ".count"
                } else {
                    require_names(
                        &mut browser,
                        &[
                            ("textbox", "Find by name"),
                            ("button", "Mark Aster won"),
                            ("textbox", "Due date (YYYY-MM-DD)"),
                            ("textbox", "Amount (USD)"),
                            ("button", "Save invoice"),
                        ],
                    );
                    tab_to(&mut browser, ".search");
                    browser
                        .cdp
                        .call("Input.insertText", json!({"text":"Aster"}))
                        .unwrap();
                    wait_text(&mut browser, ".matches", "1 match");
                    require_text(&mut browser, ".matches", "1 match");
                    tab_to(&mut browser, ".win");
                    press(&mut browser, "Enter", 13);
                    wait_text(&mut browser, ".reopen", "Reopen Aster");
                    wait_text(&mut browser, ".total", "Won 2");
                    require_names(
                        &mut browser,
                        &[
                            ("button", "Reopen Aster"),
                            ("heading", "Pipeline across all deals"),
                        ],
                    );
                    require_text(&mut browser, ".total", "Won 2");
                    tab_to(&mut browser, ".due");
                    tab_to(&mut browser, ".amount");
                    tab_to(&mut browser, ".save");
                    ".submissions"
                };
                press(&mut browser, "Enter", 13);
                wait_text(&mut browser, expected, "1");
                if scoped {
                    browser
                        .cdp
                        .call("Emulation.setPageScaleFactor", json!({"pageScaleFactor":1}))
                        .unwrap();
                } else {
                    wait_text(&mut browser, ".saved", "2028-02-29 USD 19.50");
                    require_text(&mut browser, ".saved", "2028-02-29 USD 19.50");
                }
                assert!(
                    browser.cdp.console_errors.is_empty(),
                    "{:?}",
                    browser.cdp.console_errors
                );
            }
        }
    }
}
