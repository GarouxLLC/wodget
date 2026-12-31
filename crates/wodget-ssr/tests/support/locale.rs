use super::*;

const SOURCE: &str = include_str!("../../../../fixtures/language/workflows/locale.wodget");
const POLICY: &str = include_str!("../../../../examples/uix-formatting-policy.json");

fn static_web(source: &str, policy: &str) -> Routes {
    let app = wodget::parser::parse(source).unwrap();
    let policy = wodget::check::Policy::from_json(policy).unwrap();
    let checked =
        wodget::check::check_profile(&app, &policy, wodget::web::profile::Profile::Uix1).unwrap();
    let mut files = wodget::web::static_execution::emit_at(&checked, None, &Default::default())
        .unwrap()
        .files;
    let mut routes = Routes::new();
    serve_files(&mut routes, &mut files, false);
    routes
}

#[test]
fn parse_only_zone_names_and_wire_versions() {
    use actor_wasm_runtime::{
        ir_bin::{WIR_FORMATTING_VERSION, decode_program},
        value::ScalarSpec,
    };
    let source = r#"app "Zones" { layout workspace; actor main { state input:text="Europe/London"; view { <p>{has_value(Zone(input))}</p> } } }"#;
    let plain = source.replace("has_value(Zone(input))", "input");
    for mode in MODES {
        let base = wasm(&plain, POLICY, mode, false, Settings::Default);
        assert!(base.manifest.wir_version < WIR_FORMATTING_VERSION);
        for named in [false, true] {
            let policy = if named {
                POLICY.to_owned()
            } else {
                POLICY.replace(r#""America/New_York", "Europe/London""#, "")
            };
            let bundle = wasm(source, &policy, mode, false, Settings::Default);
            assert_eq!(bundle.manifest.wir_version, WIR_FORMATTING_VERSION);
            let bytes = bundle
                .app_wir
                .as_ref()
                .unwrap_or_else(|| &bundle.binary_files["actor-0.wir"]);
            let program = decode_program(bytes).unwrap();
            assert!(program.zone_tables.is_empty());
            assert!(program.scalars.iter().any(|(name, spec)| name == "Zone"
                && matches!(spec, ScalarSpec::Zone { .. })
                && spec.normalize("Europe/London").is_some() == named));
        }
    }
}

#[test]
#[ignore = "requires Chromium"]
fn locale_matrix() {
    let mut browser = BrowserSession::launch();
    browser.cdp.call("Accessibility.enable", json!({})).unwrap();
    browser
        .cdp
        .call(
            "Emulation.setDeviceMetricsOverride",
            json!({"width":320,"height":720,"deviceScaleFactor":1,"mobile":false}),
        )
        .unwrap();
    for (language, direction, change, again) in [
        ("en-US", "ltr", "Change", "Repeat"),
        ("ar", "rtl", "تغيير", "تكرار"),
    ] {
        let mut policy: Value = serde_json::from_str(POLICY).unwrap();
        policy["document"] = json!({"language":language,"direction":direction});
        let policy = policy.to_string();
        let source = if direction == "rtl" {
            SOURCE
                .replace("Invoice", "فاتورة")
                .replace("Total:", "المجموع:")
                .replace("Change", change)
                .replace("Repeat", again)
        } else {
            SOURCE.to_owned()
        };
        let modes = MODES
            .into_iter()
            .flat_map(|m| [(Some(m), false), (Some(m), true)]);
        for (mode, ssr) in [(None, false), (None, true)].into_iter().chain(modes) {
            let static_target = mode.is_none() && ssr;
            let ssr = ssr && !static_target;
            eprintln!("locale {language} {mode:?} ssr={ssr} static={static_target}");
            let server = StaticServer::start(if static_target {
                static_web(&source, &policy)
            } else {
                routes(&source, &policy, mode, ssr, Settings::Default)
            });
            for snapshot in [true, false] {
                if snapshot && !ssr {
                    continue;
                }
                browser.navigate(&format!(
                    "{}/{}",
                    server.base_url,
                    if snapshot { "static" } else { "" }
                ));
                for update in [false, true] {
                    if update {
                        if snapshot {
                            break;
                        }
                        tab_to(&mut browser, ".change");
                        press(&mut browser, "Enter", 13);
                    }
                    let args = json!({"snapshot":snapshot,"hydrated":ssr&&!snapshot,"update":update,"language":language,"direction":direction});
                    let actual = browser
                        .cdp
                        .eval_promise(&format!("{}({args})", include_str!("locale.js")))
                        .unwrap();
                    require_names(&mut browser, &[("button", change), ("button", again)]);
                    if update {
                        press(&mut browser, "Tab", 9);
                        let args = json!({"focus":".again"});
                        assert_eq!(
                            browser
                                .cdp
                                .eval_promise(&format!(
                                    "{}({args})",
                                    include_str!("accessibility.js")
                                ))
                                .unwrap(),
                            true
                        );
                    }
                    let expected = if update {
                        json!([
                            "KWD 2.757",
                            "KRW 3",
                            "EUR 3",
                            "$2.76",
                            "JPY 3",
                            "CLF 2.7567",
                            "XXX 2.8",
                            "KWD 1.235",
                            "true",
                            "true"
                        ])
                    } else {
                        json!([
                            "KWD 1.235",
                            "KRW 1",
                            "EUR 1",
                            "$1.23",
                            "JPY 1",
                            "CLF 1.2345",
                            "XXX 1.2",
                            "KWD 1.235",
                            "false",
                            "false"
                        ])
                    };
                    assert_eq!(
                        actual, expected,
                        "{mode:?} ssr={ssr} snapshot={snapshot} update={update}"
                    );
                }
            }
        }
    }
}
