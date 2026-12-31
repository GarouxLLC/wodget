use super::chromium::{BrowserSession, StaticServer};
use super::{
    Case, DIFFERENCES, Gate, MODES, Mode, Outcome, POLICY, SALES_POLICY, SETTINGS, Settings,
    WORKFLOW, bounds_app, cases, compare, wasm, web,
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, env, path::PathBuf, sync::Arc};
use wodget::wasm::WasmBundle;
use wodget_ssr::{
    InProcessActorEngine, InProcessBrokerEngine, SsrBundle, SsrHostContext, SsrQueryOutcome,
    SsrQueryRequest, SsrRequest, SsrTransport, stream_page,
};

type Routes = BTreeMap<String, (String, Vec<u8>)>;

#[path = "accessibility.rs"]
mod accessibility;

struct NoQueries;
impl SsrTransport for NoQueries {
    fn execute_query(&self, _: &SsrQueryRequest) -> SsrQueryOutcome {
        panic!("unexpected query from local fixture")
    }
}

fn render(bundle: &WasmBundle) -> String {
    render_report(bundle, None).0
}

fn render_report(
    bundle: &WasmBundle,
    capabilities: Option<Arc<wodget_ssr::SsrCapabilityRegistry>>,
) -> (String, wodget_ssr::SsrStreamReport) {
    let app = SsrBundle::from_wasm_bundle(bundle).unwrap();
    app.validate_http_runnable().unwrap();
    let mut out = Vec::new();
    let report = stream_page(
        &app,
        &SsrRequest {
            path: "/".into(),
            host: Some(SsrHostContext::default()),
            capabilities,
            ssr_deadline_ms: 2000,
            ..Default::default()
        },
        &mut InProcessActorEngine::new(),
        &mut InProcessBrokerEngine::new(),
        Arc::new(NoQueries),
        &mut out,
    )
    .unwrap();
    (String::from_utf8(out).unwrap(), report)
}

fn routes(source: &str, policy: &str, mode: Option<Mode>, ssr: bool, settings: Settings) -> Routes {
    let mut routes = Routes::new();
    let mut files = if let Some(mode) = mode {
        let mut bundle = wasm(source, policy, mode, ssr, settings);
        let key = match mode {
            Mode::Staged => "WODGET_STAGED_RUNTIME_DIR",
            _ => "WODGET_IMMEDIATE_RUNTIME_DIR",
        };
        let dir = PathBuf::from(env::var_os(key).unwrap_or_else(|| panic!("set {key}")));
        bundle.attach_runtime_dir(&dir).unwrap();
        let html = if ssr {
            render(&bundle)
        } else {
            bundle.index_html.take().unwrap()
        };
        bundle_files(bundle, &mut routes, html)
    } else {
        web(source, policy, settings)
    };
    serve_files(&mut routes, &mut files, ssr);
    routes
}

fn bundle_files(bundle: WasmBundle, routes: &mut Routes, html: String) -> BTreeMap<String, String> {
    if let Some(bytes) = bundle.app_wir {
        routes.insert(
            "/app.wir".into(),
            ("application/octet-stream".into(), bytes),
        );
    }
    for (name, bytes) in bundle.binary_files {
        let mime = if name.ends_with(".wasm") {
            "application/wasm"
        } else {
            "application/octet-stream"
        };
        routes.insert(format!("/{name}"), (mime.into(), bytes));
    }
    let mut files = bundle.extra_text_files;
    files.insert("manifest.json".into(), bundle.manifest_json);
    files.insert("app.css".into(), bundle.app_css);
    files.insert("dom-shell.mjs".into(), bundle.dom_shell_mjs);
    files.insert("index.html".into(), html);
    files
}
fn serve_files(routes: &mut Routes, files: &mut BTreeMap<String, String>, ssr: bool) {
    let html = files.remove("index.html").unwrap();
    if ssr {
        let snapshot = html.replace("<script type=\"module\"", "<script type=\"text/plain\"");
        assert_ne!(snapshot, html);
        routes.insert(
            "/static".into(),
            ("text/html; charset=utf-8".into(), snapshot.into_bytes()),
        );
    }
    routes.insert(
        "/".into(),
        ("text/html; charset=utf-8".into(), html.into_bytes()),
    );
    for (name, text) in std::mem::take(files) {
        let mime = match name.rsplit('.').next().unwrap() {
            "js" | "mjs" => "application/javascript",
            "css" => "text/css",
            "json" => "application/json",
            _ => "text/plain",
        };
        routes.insert(
            format!("/{name}"),
            (format!("{mime}; charset=utf-8"), text.into_bytes()),
        );
    }
}

#[test]
#[ignore = "requires Chromium and staged release runtime"]
fn offline_standard_package() {
    use wodget::{check::Policy, language::stdlib, wasm, web::profile::Profile};
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/language/stdlib");
    let app = stdlib::load(
        &root.join("app.wodget"),
        None,
        Policy::from_json(include_str!(
            "../../../../fixtures/language/stdlib/policy.json"
        ))
        .unwrap(),
        include_bytes!("../../../../fixtures/language/stdlib/manifest.json"),
    )
    .unwrap();
    let (inputs, approval) = app.admission.unwrap();
    let mut bundle = wasm::compile_wasm_neutral_linked(
        &app.linked,
        &app.policy,
        Profile::Uix1,
        &inputs,
        &approval,
        &wasm::WasmEmitOptions {
            embed: true,
            staged_isolation: true,
            ..Default::default()
        },
    )
    .unwrap();
    bundle
        .attach_runtime_dir(&PathBuf::from(
            env::var_os("WODGET_STAGED_RUNTIME_DIR").unwrap(),
        ))
        .unwrap();
    let mut routes = Routes::new();
    let mut files = bundle_files(bundle, &mut routes, include_str!("stdlib.html").into());
    serve_files(&mut routes, &mut files, false);
    routes.insert(
        "/markdown.wasm".into(),
        ("application/wasm".into(), stdlib::MARKDOWN_WASM.to_vec()),
    );
    let server = StaticServer::start(routes);
    let mut browser = BrowserSession::launch();
    browser.navigate(&format!("{}/", server.base_url));
    let result = browser.cdp.eval_promise("window.result");
    assert_eq!(
        result.unwrap(),
        json!(["1", true]),
        "{:?}",
        browser.cdp.console_errors
    );
    assert!(
        browser.cdp.console_errors.is_empty(),
        "{:?}",
        browser.cdp.console_errors
    );
}

fn observe(
    browser: &mut BrowserSession,
    url: &str,
    probes: Option<&[&str]>,
    wasm: bool,
    ssr: bool,
    static_page: bool,
) -> Value {
    browser.navigate(url);
    let args = json!({"cases":probes,
        "wasm":wasm,"hydrated":ssr&&!static_page,"staticPage":static_page});
    let js = format!("{}({args})", include_str!("observe-language.js"));
    let result = browser.cdp.eval_promise(&js);
    assert!(
        browser.cdp.console_errors.is_empty(),
        "{:?}",
        browser.cdp.console_errors
    );
    result.unwrap()
}

fn check_actions(
    target: &str,
    cases: &[Case],
    result: Value,
    exceptions: &BTreeMap<String, Outcome>,
) -> Vec<String> {
    let rows = result.as_array().unwrap();
    assert_eq!(rows.len(), cases.len());
    let mut previous = "ready";
    let mut checks = 0;
    let mut actual = Vec::new();
    for (case, row) in cases.iter().zip(rows) {
        assert_eq!(row["before"], previous, "{}", case.id);
        let after = row["after"].as_str().unwrap();
        actual.push(if let Some(error) = row["rejected"].as_str() {
            assert_eq!(after, previous, "{} changed state on rejection", case.id);
            checks += 1;
            assert_eq!(
                row["snapshot"],
                format!("{checks}={previous}"),
                "{target} {} failed recovery",
                case.id
            );
            Outcome::Error(error.into())
        } else {
            let value = after.strip_prefix(&format!("{}=", case.id)).unwrap();
            Outcome::Value(if case.ty == "text" {
                json!(value)
            } else {
                serde_json::from_str(value).unwrap()
            })
        });
        previous = after;
    }
    compare(target, cases, actual, exceptions)
}

fn invoice(due: &str, amount: &str, feedback: &str, saved: &str) -> Value {
    json!({"due":due,"amount":amount,"feedback":feedback,"saved":saved})
}

fn initial() -> Value {
    json!({"matches":"3 matches","groups":["Open 2","Won 1"],"bars":["60","30"],
        "markdown":"## Pipeline\n\n- Open (2)\n- Won (1)","due":"2028-02-29",
        "amount":"19.50","feedback":"Ready to save","saved":"No invoice saved","submissions":"0"})
}

fn check_workflow(target: &str, result: Value) {
    let saved = "2028-02-29 USD 19.50";
    let ready = "Ready to save";
    let expected = json!({
        "initial":initial(),
        "filtered":{"rows":["Cedar Open"],"actions":["Mark Cedar won"]},
        "moved":{"rows":["Cedar Won"],"actions":[],"groups":["Open 1","Won 2"],"bars":["30","60"],
            "markdown":"## Pipeline\n\n- Open (1)\n- Won (2)"},
        "restored":{"rows":["Aster Open","Birch Won","Cedar Won"],"actions":["Mark Aster won"]},
        "oneGroup":{"groups":["Won 3"],"bars":["90"],"markdown":"## Pipeline\n\n- Won (3)"},
        "regrouped":{"groups":["Won 2","Open 1"],"bars":["60","30"],"markdown":"## Pipeline\n\n- Won (2)\n- Open (1)"},
        "submissions":["1","2","3","4"],
        "saved":invoice("2028-02-29","19.50",ready,saved),
        "invalidDay":invoice("2027-02-29","19.50","Enter a valid date",saved),
        "invalidPrice":invoice("2028-03-01","19.999","Enter a valid amount",saved),
        "corrected":invoice("2028-03-01","20.25",ready,saved),
        "resaved":invoice("2028-03-01","20.25",ready,"2028-03-01 USD 20.25")
    });
    for (key, value) in expected.as_object().unwrap() {
        assert_eq!(&result[key], value, "{target} {key}");
    }
}

fn matrix(probes: Option<&[Case]>, settings: Settings, workflow: &str) {
    let ids = probes.map(|rows| rows.iter().map(|c| c.id.as_str()).collect::<Vec<_>>());
    let exceptions = probes
        .map(|rows| Gate::selected().exceptions(rows, DIFFERENCES).unwrap())
        .unwrap_or_default();
    let mut failures = Vec::new();
    let no_exceptions = BTreeMap::new();
    let (source, policy) = match probes {
        Some(rows) => (bounds_app(rows, false, settings), POLICY),
        None => (workflow.to_owned(), SALES_POLICY),
    };
    let mut browser = BrowserSession::launch();
    let modes = MODES
        .into_iter()
        .flat_map(|m| [(Some(m), false), (Some(m), true)]);
    for (mode, ssr) in std::iter::once((None, false)).chain(modes) {
        let target = format!(
            "{} ssr={ssr} {settings:?}",
            mode.map_or("web".into(), |m| format!("{m:?}"))
        );
        eprintln!("checking {target}");
        let server = StaticServer::start(routes(&source, policy, mode, ssr, settings));
        if ssr {
            let snapshot = observe(
                &mut browser,
                &format!("{}/static", server.base_url),
                ids.as_deref(),
                true,
                ssr,
                true,
            );
            assert_eq!(
                snapshot,
                if probes.is_some() {
                    json!("ready")
                } else {
                    initial()
                },
                "{target} static"
            );
        }
        let result = observe(
            &mut browser,
            &format!("{}/", server.base_url),
            ids.as_deref(),
            mode.is_some(),
            ssr,
            false,
        );
        if let Some(rows) = probes {
            failures.extend(check_actions(
                &target,
                rows,
                result,
                if mode.is_some() {
                    &exceptions
                } else {
                    &no_exceptions
                },
            ));
        } else {
            check_workflow(&target, result);
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
#[ignore = "requires Chromium and both release runtime pairs"]
fn collection_actions() {
    // Seed a non-default result before the first rejection. A reset to
    // "ready" would otherwise look like successful rollback.
    for settings in SETTINGS {
        let mut rows = cases(settings);
        let seed = rows
            .iter()
            .position(|case| case.id == "valid_start")
            .unwrap();
        rows.rotate_left(seed);
        matrix(Some(&rows), settings, WORKFLOW);
    }
}

#[test]
#[ignore = "requires Chromium and both release runtime pairs"]
fn sales_workflows() {
    matrix(None, Settings::Default, WORKFLOW);
    let custom = WORKFLOW
        .replace(
            "layout workspace;",
            r#"layout workspace { <main><actor-slot name="sales" /></main> }"#,
        )
        .replace("view {", "view in sales {");
    assert!(custom.contains("view in sales"));
    matrix(None, Settings::Default, &custom);
}

#[test]
#[ignore = "requires Chromium and both release runtime pairs"]
fn invoice_terms() {
    let app = include_str!("../../../../fixtures/language/functional/app.wodget");
    let policy = include_str!("../../../../fixtures/language/functional/policy.json");
    let mut browser = BrowserSession::launch();
    let modes = MODES
        .into_iter()
        .flat_map(|mode| [(Some(mode), false), (Some(mode), true)]);
    for (mode, ssr) in std::iter::once((None, false)).chain(modes) {
        let server = StaticServer::start(routes(app, policy, mode, ssr, Settings::Default));
        for path in if ssr { vec!["/static", "/"] } else { vec!["/"] } {
            let values = observe(
                &mut browser,
                &format!("{}{path}", server.base_url),
                None,
                mode.is_some(),
                ssr,
                path == "/static",
            );
            assert_eq!(
                values,
                json!(["57.75", "INV-123/US", "2024-01-31", "3600"]),
                "{mode:?} {ssr} {path}"
            );
        }
    }
}

#[test]
#[ignore = "requires Chromium and both release runtime pairs"]
fn wasm_render_rejection_rolls_back_even_after_error_history_fills() {
    // A render failure after two writes exercises the actor's transactional
    // event boundary independently of the six pending language rules.
    let source = include_str!("../../../../fixtures/language/bounds/render-rollback.wodget");
    let mut browser = BrowserSession::launch();
    let actions = ["invalidate"; 34];
    for mode in MODES {
        let server = StaticServer::start(routes(
            source,
            include_str!("../../../../fixtures/language/bounds/rollback-policy.json"),
            Some(mode),
            false,
            Settings::Default,
        ));
        let rows = observe(
            &mut browser,
            &format!("{}/", server.base_url),
            Some(&actions),
            true,
            false,
            false,
        );
        let rows = rows.as_array().unwrap();
        assert_eq!(rows.len(), actions.len());
        for (idx, row) in rows.iter().enumerate() {
            assert_eq!(
                row,
                &json!({"before":"ready","after":"ready","rejected":"VALUE_REJECTED",
                "snapshot":format!("{}=ready/1",idx+1)}),
                "{mode:?} attempt {idx}"
            );
        }
    }
}

#[path = "../../../../tests/support/package_examples.rs"]
mod package_examples;
#[path = "package_wasm.rs"]
mod package_wasm;

#[test]
#[ignore = "requires real Chromium and both runtime pairs"]
fn offline_package_examples() {
    use wodget::{language::stdlib, wasm, web::profile::Profile};
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    for (entry, bytes, editor) in [
        ("editor", stdlib::MARKDOWN_WASM, true),
        ("sankey", stdlib::CHARTS_WASM, false),
    ] {
        let registry = Arc::new(package_wasm::registry(editor));
        // Each run gets its own document and local server, as in the workflow matrix.
        let mut browser = BrowserSession::launch();
        let mut expected = None;
        for explicit in [false, true] {
            let app = package_examples::example(&root, editor, explicit);
            let (inputs, approval) = app.admission.unwrap();
            for mode in MODES {
                for (hydrate, replay) in [(false, false), (true, false), (true, true)] {
                    eprintln!(
                        "package {entry} explicit={explicit} {mode:?} hydrate={hydrate} replay={replay}"
                    );
                    let mut bundle = wasm::compile_wasm_neutral_linked(
                        &app.linked,
                        &app.policy,
                        Profile::Uix1,
                        &inputs,
                        &approval,
                        &wasm::WasmEmitOptions {
                            embed: true,
                            enable_ssr: hydrate,
                            value_profile: Some(wasm::ValueProfile::Complete),
                            per_actor_isolation: !matches!(mode, Mode::Shared),
                            staged_isolation: matches!(mode, Mode::Staged),
                            ..Default::default()
                        },
                    )
                    .unwrap();
                    let key = if matches!(mode, Mode::Staged) {
                        "WODGET_STAGED_RUNTIME_DIR"
                    } else {
                        "WODGET_IMMEDIATE_RUNTIME_DIR"
                    };
                    bundle
                        .attach_runtime_dir(&PathBuf::from(env::var_os(key).unwrap()))
                        .unwrap();
                    let mut routes = Routes::new();
                    if hydrate {
                        let (html, report) =
                            render_report(&bundle, replay.then(|| registry.clone()));
                        assert_eq!(report.queries_failed, 0, "{report:?}");
                        assert_eq!(
                            (report.queries_completed, report.queries_deferred),
                            if replay { (1, 0) } else { (0, 1) },
                            "{report:?}"
                        );
                        routes.insert("/snapshot".into(), ("text/html".into(), html.into_bytes()));
                    }
                    let mut files =
                        bundle_files(bundle, &mut routes, include_str!("packages.html").into());
                    serve_files(&mut routes, &mut files, false);
                    routes.insert(
                        "/package.wasm".into(),
                        ("application/wasm".into(), bytes.to_vec()),
                    );
                    let server = StaticServer::start(routes);
                    browser.navigate(&format!(
                        "{}/?{}{}",
                        server.base_url,
                        if editor { "editor" } else { "charts" },
                        if replay {
                            "&hydrate&replay"
                        } else if hydrate {
                            "&hydrate"
                        } else {
                            ""
                        }
                    ));
                    let result = browser
                        .cdp
                        .eval_promise("window.result")
                        .unwrap_or_else(|e| panic!("{e:?} {:?}", browser.cdp.console_errors));
                    assert!(
                        browser.cdp.console_errors.is_empty(),
                        "{:?}",
                        browser.cdp.console_errors
                    );
                    if editor {
                        assert_eq!(result, json!("# Sales report\n\nLocal draft."));
                    } else {
                        assert_eq!(result[2], "Global Energy Grid Flow");
                        for path in [&result[0], &result[1]] {
                            assert!(path.as_str().unwrap().starts_with('M'));
                        }
                        assert_ne!(result[0], result[1]);
                    }
                    assert_eq!(expected.get_or_insert_with(|| result.clone()), &result);
                }
            }
        }
    }
}
