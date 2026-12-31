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
    let modes = MODES
        .into_iter()
        .flat_map(|m| [(Some(m), false), (Some(m), true)]);
    for (mode, ssr) in [(None, false), (None, true)].into_iter().chain(modes) {
        let static_target = mode.is_none() && ssr;
        let ssr = ssr && !static_target;
        eprintln!("locale {mode:?} ssr={ssr} static={static_target}");
        let server = StaticServer::start(if static_target {
            static_web(SOURCE, POLICY)
        } else {
            routes(SOURCE, POLICY, mode, ssr, Settings::Default)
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
                    browser
                        .cdp
                        .eval_promise("document.querySelector('.change').click()")
                        .unwrap();
                }
                let args = json!({"snapshot":snapshot,"hydrated":ssr&&!snapshot,"update":update});
                let actual = browser
                    .cdp
                    .eval_promise(&format!("{}({args})", include_str!("locale.js")))
                    .unwrap();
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
