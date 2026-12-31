//! Unit + real headless Chromium CDP head-to-head benchmark & interactivity suite
//! comparing **Classic JS+SES** (`/classic/<id>/`) vs. **Two-WASM-Module Actors**
//! (`/apps/<id>/`: `actor_wasm_runtime.wasm` + Verus-verified `O(1)`
//! `fetch_broker_wasm.wasm` + ultra-thin `dom-shell.js`, ZERO compiled actor JS
//! and ZERO `ses.js`) across 11 real Wodget applications:
//!   `crm`, `wodget-site`, `interactive-map`, `ui-tabs`, `ui-listbox`,
//!   `ui-combobox`, `ui-menu`, `ui-notices`, `ui-controls`, `crm-board`, `p5-company`.
//!
//! Deterministic unit checks:
//!   cargo test --locked --test wasm_actor_prototype
//!
//! Full real-Chromium CDP head-to-head benchmark + interactivity suite:
//!   cargo test --locked --test wasm_actor_prototype -- --ignored --nocapture

#[path = "../examples/wasm-actor-prototype/compiler.rs"]
mod compiler;
#[path = "../examples/wasm-actor-prototype/gzip.rs"]
mod gzip;
#[path = "../examples/wasm-actor-prototype/server.rs"]
mod server;
#[path = "../examples/wasm-actor-prototype/site_app.rs"]
mod site_app;

use fetch_boundary_checked::{
    authority::{Atom, Owner},
    dispatch::{Field, Request},
    mediation::{Command, Frame, Observation, execute},
};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{Read, Write},
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream},
    path::{Path, PathBuf},
    process::{Command as ProcessCommand, Stdio},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

fn strip_js_comments(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut chars = source.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '/' && chars.peek() == Some(&'/') {
            for next in chars.by_ref() {
                if next == '\n' {
                    out.push('\n');
                    break;
                }
            }
        } else if c == '/' && chars.peek() == Some(&'*') {
            chars.next();
            while let Some(next) = chars.next() {
                if next == '*' && chars.peek() == Some(&'/') {
                    chars.next();
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[test]
fn real_wodget_apps_compile_to_wir_binary_ir_with_zero_actor_js() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let apps =
        compiler::compile_all_wasm_apps(&repo_root).expect("all 11 real Wodget apps must compile");
    assert_eq!(apps.len(), 11);

    for app in &apps {
        assert!(
            app.app_wir.len() > 32,
            "{}: encoded .wir too small ({} bytes)",
            app.spec.id,
            app.app_wir.len()
        );
        assert_eq!(
            &app.app_wir[..4],
            wodget::wasm::WIR_MAGIC,
            "{}: bad WIR1 magic",
            app.spec.id
        );
        let version = u32::from_le_bytes(app.app_wir[4..8].try_into().unwrap());
        assert!(
            matches!(
                version,
                wodget::wasm::WIR_VERSION
                    | wodget::wasm::ir_encode::WIR_PROFILE_VERSION
                    | wodget::wasm::ir_encode::WIR_CONV_VERSION
                    | wodget::wasm::ir_encode::WIR_CAP_TABLE_VERSION
                    | wodget::wasm::ir_encode::WIR_LAYOUT_VERSION
                    | wodget::wasm::ir_encode::WIR_STORE_SCHEMA_VERSION
                    | wodget::wasm::ir_encode::WIR_FORMATTING_VERSION
            ),
            "{}: unexpected WIR version {version}",
            app.spec.id
        );

        let html = String::from_utf8_lossy(&app.index_html);
        assert!(html.contains("/dom-shell.js"));
        assert!(
            !html.contains("app.js"),
            "{}: WASM mode must not load app.js",
            app.spec.id
        );
        assert!(
            !html.contains("ses.js"),
            "{}: WASM mode must not load ses.js",
            app.spec.id
        );
        assert!(
            app.baseline_app_js_bytes > 10_000,
            "{}: expected real baseline app.js bytes",
            app.spec.id
        );
        assert!(
            app.baseline_ses_js_bytes > 100_000,
            "{}: expected real baseline ses.js bytes",
            app.spec.id
        );
        assert!(
            !app.app_css.is_empty(),
            "{}: missing compiled app.css",
            app.spec.id
        );
        assert!(
            !app.classic_app_js.is_empty() && !app.classic_ses_js.is_empty(),
            "{}: missing classic JS+SES artifacts",
            app.spec.id
        );

        // Verify RFC 1952 gzip header and meaningful compression.
        let gz = gzip::compress_gzip(&app.app_wir);
        assert_eq!(&gz[..3], &[0x1F, 0x8B, 0x08]);
        assert!(
            gz.len() < app.app_wir.len(),
            "{}: expected .wir to compress ({} -> {})",
            app.spec.id,
            app.app_wir.len(),
            gz.len()
        );

        // Verify derived fetch-boundary-checked policy & plans when the app declares HTTP routes.
        if !app.broker_plans.is_empty() {
            let grant0 = app.broker_policy.declared[0];
            let plan0 = &app.broker_plans[0];
            let make_req = |origin: usize| Request {
                origin,
                method: plan0.method,
                credentials: plan0.credentials,
                fields: plan0
                    .fields
                    .iter()
                    .map(|r| Field {
                        name: r.name,
                        channel: r.channel,
                        value: r.fixed.clone().unwrap_or_else(|| b"ok".to_vec()),
                    })
                    .collect(),
                has_body: plan0.method != compiler::METHOD_GET,
                body: if plan0.method != compiler::METHOD_GET {
                    b"{}".to_vec()
                } else {
                    vec![]
                },
            };
            let unauth_req = Request {
                origin: plan0.origin,
                method: compiler::METHOD_GET,
                credentials: 0,
                fields: vec![
                    Field {
                        name: 0,
                        channel: compiler::CHANNEL_PATH,
                        value: b"admin".to_vec(),
                    },
                    Field {
                        name: 1,
                        channel: compiler::CHANNEL_PATH,
                        value: b"secret".to_vec(),
                    },
                ],
                has_body: false,
                body: vec![],
            };
            let actor = Owner::Actor {
                actor: compiler::ACTOR_DEFAULT,
                instance: 1,
                generation: 0,
            };
            let adapter0 = Owner::Adapter {
                grant: grant0,
                instance: 1,
                generation: 0,
                invocation: 0,
            };
            let adapter1 = Owner::Adapter {
                grant: grant0,
                instance: 1,
                generation: 0,
                invocation: 1,
            };
            let frames = vec![
                Frame {
                    caller: actor,
                    command: Command::Enter,
                },
                Frame {
                    caller: actor,
                    command: Command::Call {
                        api: 0,
                        grant: grant0,
                        declared_slot: 0,
                        approved_slot: 0,
                        arguments: vec![Atom::Data],
                    },
                },
                Frame {
                    caller: adapter0,
                    command: Command::Issue {
                        handle: 1,
                        invocation: 0,
                        declared_slot: 0,
                        approved_slot: 0,
                        request: make_req(plan0.origin),
                    },
                },
                // Replay of invocation 0 must be Denied.
                Frame {
                    caller: adapter0,
                    command: Command::Issue {
                        handle: 1,
                        invocation: 0,
                        declared_slot: 0,
                        approved_slot: 0,
                        request: make_req(plan0.origin),
                    },
                },
                Frame {
                    caller: adapter0,
                    command: Command::Return {
                        invocation: 0,
                        value: vec![Atom::Data],
                    },
                },
                Frame {
                    caller: actor,
                    command: Command::Call {
                        api: 0,
                        grant: grant0,
                        declared_slot: 0,
                        approved_slot: 0,
                        arguments: vec![Atom::Data],
                    },
                },
                Frame {
                    caller: adapter1,
                    command: Command::Issue {
                        handle: 2,
                        invocation: 1,
                        declared_slot: 0,
                        approved_slot: 0,
                        request: unauth_req,
                    },
                },
                Frame {
                    caller: adapter1,
                    command: Command::Issue {
                        handle: 2,
                        invocation: 1,
                        declared_slot: 0,
                        approved_slot: 0,
                        request: make_req(2),
                    },
                },
            ];
            let report = execute(
                &app.broker_policy,
                &app.broker_plans,
                1,
                0,
                &frames,
                100_000,
            );
            assert!(report.complete);
            assert!(matches!(
                report.observations[2],
                Observation::Dispatch { .. }
            ));
            assert_eq!(report.observations[3], Observation::Denied);
            assert_eq!(report.observations[6], Observation::Denied);
            assert_eq!(report.observations[7], Observation::Denied);
        }
    }

    let crm = apps.iter().find(|a| a.spec.id == "crm").unwrap();
    let site = apps.iter().find(|a| a.spec.id == "wodget-site").unwrap();
    let map = apps
        .iter()
        .find(|a| a.spec.id == "interactive-map")
        .unwrap();
    let board = apps.iter().find(|a| a.spec.id == "crm-board").unwrap();
    let p5 = apps.iter().find(|a| a.spec.id == "p5-company").unwrap();
    let ui = apps.iter().find(|a| a.spec.id == "ui-controls").unwrap();

    assert_eq!(crm.actor_count, 11);
    assert!(
        crm.broker_plans.len() >= 30,
        "CRM must derive full Fixture route set"
    );
    assert!(
        crm.allowed_http_paths
            .contains("/demo-api/p7_list_companies")
    );
    assert!(
        crm.allowed_http_paths
            .contains("/demo-api/p7_create_company")
    );

    assert_eq!(site.broker_plans.len(), 3);
    assert!(
        site.allowed_http_paths
            .contains("/site-api/compile_program")
    );
    assert!(site.allowed_http_paths.contains("/site-api/run_program"));
    assert!(
        site.allowed_http_paths
            .contains("/site-api/describe_contract")
    );
    assert!(
        !site.binary_files.is_empty(),
        "wodget-site must bundle Outfit fonts"
    );

    assert_eq!(map.broker_plans.len(), 1);
    assert!(map.allowed_http_paths.contains("/demo-api/p5_companies"));

    assert_eq!(board.broker_plans.len(), 3);
    assert_eq!(p5.broker_plans.len(), 7);
    assert_eq!(ui.broker_plans.len(), 0);
}

#[test]
fn dom_shell_js_is_ultra_thin_and_contains_zero_actor_logic_or_ses() {
    let total_lines = compiler::DOM_SHELL_JS.lines().count();
    let non_empty_lines = compiler::DOM_SHELL_JS
        .lines()
        .filter(|l| !l.trim().is_empty())
        .count();
    assert!(
        total_lines <= 800 && non_empty_lines <= 760,
        "dom-shell.js must stay lean (total={total_lines}, non_empty={non_empty_lines})"
    );

    let code = strip_js_comments(compiler::DOM_SHELL_JS);
    for forbidden in [
        "ses.js",
        "eval(",
        "new Function",
        "innerHTML",
        "outerHTML",
        "document.write",
        "p8_page",
        "p8_move",
        "p5_companies",
        "p7_list_companies",
        "Aster Labs",
        "relocate",
        "filter_by",
    ] {
        assert!(
            !code.contains(forbidden),
            "dom-shell.js must NOT contain `{forbidden}`"
        );
    }

    assert!(
        code.contains("WebAssembly.instantiate("),
        "dom-shell.js must instantiate both WASM modules directly"
    );
    let dispatch_gate = code
        .find("if (!m.ok || m.obs.t !== 4)")
        .expect("missing Observation::Dispatch gate");
    let runtime_fetch = code[dispatch_gate..]
        .find("nativeFetch(route.path")
        .expect("missing gated runtime nativeFetch");
    assert!(
        runtime_fetch > 0,
        "runtime nativeFetch must occur strictly after Observation::Dispatch gate"
    );
    assert!(
        !compiler::HUD_CSS.contains("data-selected"),
        "UIX-1 host HUD stylesheet must never reference data-selected"
    );
}

#[test]
fn showcase_router_serves_wasm_and_classic_and_site_api_and_blocks_unauthorized() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let apps = compiler::compile_all_wasm_apps(&repo_root).unwrap();
    let fake_actor_wasm = vec![0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x01];
    let fake_broker_wasm = vec![0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x02];
    let router = server::ActorShowcaseRouter::with_repo_root(
        apps,
        fake_actor_wasm.clone(),
        fake_broker_wasm.clone(),
        Some(&repo_root),
    );

    let send = |raw: &str| -> (String, Vec<u8>) {
        let resp = router.handle_raw(raw.as_bytes()).unwrap();
        let split = resp.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        (
            String::from_utf8_lossy(&resp[..split]).into_owned(),
            resp[split + 4..].to_vec(),
        )
    };

    let (h_a, b_a) = send("GET /actor_wasm_runtime.wasm HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
    assert!(h_a.starts_with("HTTP/1.1 200 OK"));
    assert!(h_a.contains("Content-Type: application/wasm"));
    assert_eq!(b_a, fake_actor_wasm);

    let (h_b, b_b) = send("GET /fetch_broker_wasm.wasm HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
    assert!(h_b.starts_with("HTTP/1.1 200 OK"));
    assert_eq!(b_b, fake_broker_wasm);

    // Check WASM + Classic routes across key apps + SPA fallbacks + site assets.
    for path in [
        "/apps/crm/",
        "/apps/crm/companies",
        "/apps/crm/app.wir",
        "/apps/crm/config.json",
        "/classic/crm/",
        "/classic/crm/companies",
        "/classic/crm/app.js",
        "/classic/crm/ses.js",
        "/apps/wodget-site/",
        "/apps/wodget-site/playground",
        "/apps/wodget-site/components",
        "/classic/wodget-site/",
        "/classic/wodget-site/app.js",
        "/site-assets/host.css",
        "/site-assets/chrome.css",
        "/site-assets/fonts/Outfit-Regular.ttf",
        "/apps/interactive-map/",
        "/classic/interactive-map/",
        "/apps/ui-tabs/",
        "/apps/ui-listbox/",
        "/apps/ui-combobox/",
        "/apps/ui-menu/",
        "/apps/ui-notices/",
        "/apps/ui-controls/",
        "/apps/crm-board/",
        "/apps/p5-company/",
    ] {
        let (h, _) = send(&format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"));
        assert!(h.starts_with("HTTP/1.1 200 OK"), "{path} -> {h}");
    }

    // Real Fixture endpoint works.
    let body = br#"{"stage":"new","name":null,"cursor":null,"page_size":2,"sort":"name_asc"}"#;
    let (h_api, b_api) = send(&format!(
        "POST /demo-api/p8_page HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
        body.len(),
        std::str::from_utf8(body).unwrap()
    ));
    assert!(h_api.starts_with("HTTP/1.1 200 OK"), "{h_api}");
    let parsed: Value = serde_json::from_slice(&b_api).unwrap();
    assert!(parsed["items"].as_array().is_some_and(|a| !a.is_empty()));

    // Real /site-api/compile_program and /site-api/describe_contract endpoints work!
    let hello_src = fs::read_to_string(repo_root.join("examples/hello-world/app.wodget")).unwrap();
    let hello_pol = fs::read_to_string(repo_root.join("examples/hello-world/policy.json")).unwrap();
    let hello_con =
        fs::read_to_string(repo_root.join("examples/hello-world/flow.contract.json")).unwrap();
    let compile_body = serde_json::to_string(&json!({
        "source": hello_src,
        "policy": hello_pol,
        "contract": hello_con,
        "modules": []
    }))
    .unwrap();
    let (h_site, b_site) = send(&format!(
        "POST /site-api/compile_program HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
        compile_body.len(),
        compile_body
    ));
    assert!(h_site.starts_with("HTTP/1.1 200 OK"), "{h_site}");
    let comp_val: Value = serde_json::from_slice(&b_site).unwrap();
    assert_eq!(comp_val["ok"], true, "hello-world must compile: {comp_val}");
    assert_eq!(comp_val["flow_status"], "checked");

    let desc_body = serde_json::to_string(&json!({
        "source": hello_src,
        "contract": hello_con,
        "modules": []
    }))
    .unwrap();
    let (h_desc, b_desc) = send(&format!(
        "POST /site-api/describe_contract HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
        desc_body.len(),
        desc_body
    ));
    assert!(h_desc.starts_with("HTTP/1.1 200 OK"), "{h_desc}");
    let desc_val: Value = serde_json::from_slice(&b_desc).unwrap();
    assert_eq!(desc_val["ok"], true, "describe_contract failed: {desc_val}");
    assert!(
        desc_val["sources"]
            .as_array()
            .is_some_and(|a| !a.is_empty())
    );
    assert!(router.unauthorized_requests().is_empty());

    // app.js, ses.js under `/apps/*`, and /admin/secret must NEVER be served.
    for blocked in [
        "/apps/crm/app.js",
        "/apps/crm/ses.js",
        "/apps/wodget-site/app.js",
        "/apps/crm-board/app.js",
        "/apps/crm-board/ses.js",
        "/admin/secret",
    ] {
        let (h, _) = send(&format!(
            "GET {blocked} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"
        ));
        assert!(h.starts_with("HTTP/1.1 403 Forbidden"), "{blocked} -> {h}");
    }
    assert_eq!(router.unauthorized_requests().len(), 6);
}

#[derive(Clone, Debug)]
struct ModeLoadTiming {
    dcl_ms: f64,
    ready_ms: f64,
}

fn measure_mode_loads(
    cdp: &mut CdpClient,
    srv: &server::ActorShowcaseServer,
    url: &str,
    is_wasm: bool,
    ready_expr: &str,
    runs: usize,
) -> Result<(f64, f64), Box<dyn std::error::Error>> {
    let mut samples: Vec<ModeLoadTiming> = Vec::with_capacity(runs);
    for _ in 0..runs {
        srv.reset_fixture();
        cdp.call("Page.navigate", json!({ "url": "about:blank" }))?;
        thread::sleep(Duration::from_millis(40));
        let t0 = Instant::now();
        cdp.call("Page.navigate", json!({ "url": url }))?;
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let probe = if is_wasm {
                cdp.eval_json(&format!(
                    r#"(() => {{
                      const ready = document.documentElement.dataset.ready || '';
                      const st = window.__WODGET_ACTOR_SHELL__?.getStats() || null;
                      const domainOk = (() => {{ try {{ return Boolean({ready_expr}); }} catch {{ return false; }} }})();
                      const nav = performance.getEntriesByType('navigation')[0];
                      return {{ ready, shellReady: Boolean(st?.ready), inFlight: st?.inFlight ?? 1, err: st?.error || null, domainOk, dcl: nav ? nav.domContentLoadedEventEnd : 0, now: performance.now() }};
                    }})()"#
                ))?
            } else {
                cdp.eval_json(&format!(
                    r#"(() => {{
                      const ready = document.documentElement.dataset.ready || '';
                      const domainOk = (() => {{ try {{ return Boolean({ready_expr}); }} catch {{ return false; }} }})();
                      const nav = performance.getEntriesByType('navigation')[0];
                      return {{ ready, shellReady: true, inFlight: 0, err: null, domainOk, dcl: nav ? nav.domContentLoadedEventEnd : 0, now: performance.now() }};
                    }})()"#
                ))?
            };
            if let Some(err) = probe["err"].as_str() {
                return Err(format!("load failed for {url}: {err}").into());
            }
            if probe["ready"] == "false" {
                let body = cdp.eval_json("document.body.innerText.slice(0, 400)")?;
                return Err(format!("startup rejected for {url}: {body}").into());
            }
            if probe["ready"] == "true"
                && probe["shellReady"] == true
                && probe["inFlight"] == 0
                && probe["domainOk"] == true
                && probe["dcl"].as_f64().unwrap_or(0.0) > 0.0
            {
                let dcl_ms = probe["dcl"].as_f64().unwrap_or(0.0);
                let ready_ms = probe["now"]
                    .as_f64()
                    .unwrap_or(t0.elapsed().as_secs_f64() * 1000.0);
                samples.push(ModeLoadTiming { dcl_ms, ready_ms });
                break;
            }
            if Instant::now() > deadline {
                let body = cdp.eval_json("document.body.innerText.slice(0, 400)")?;
                return Err(
                    format!("timed out benchmarking {url} (probe={probe}, body={body})").into(),
                );
            }
            thread::sleep(Duration::from_millis(15));
        }
    }
    let avg_dcl = samples.iter().map(|s| s.dcl_ms).sum::<f64>() / (samples.len() as f64);
    let avg_ready = samples.iter().map(|s| s.ready_ms).sum::<f64>() / (samples.len() as f64);
    Ok((avg_dcl, avg_ready))
}

#[test]
#[ignore = "requires real Chromium and built actor_wasm_runtime.wasm + fetch_broker_wasm.wasm"]
fn real_chromium_two_wasm_modules_run_real_wodget_apps_with_zero_actor_js() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let (actor_wasm, actor_wasm_path) = compiler::load_actor_wasm_bytes(&repo_root)
        .expect("build crates/actor-wasm-runtime or set WODGET_ACTOR_WASM");
    let (broker_wasm, broker_wasm_path) = compiler::load_broker_wasm_bytes(&repo_root)
        .expect("build crates/fetch-broker-wasm or set WODGET_BROKER_WASM");
    let actor_wasm_size = actor_wasm.len();
    let actor_wasm_gz = gzip::gzip_size(&actor_wasm);
    let broker_wasm_size = broker_wasm.len();
    let broker_wasm_gz = gzip::gzip_size(&broker_wasm);
    let shell_js_raw = compiler::DOM_SHELL_JS.len();
    let shell_js_gz = gzip::gzip_size(compiler::DOM_SHELL_JS.as_bytes());

    let apps =
        compiler::compile_all_wasm_apps(&repo_root).expect("compile all 11 real Wodget apps");
    let bundle_meta: Vec<(String, String, compiler::BundleSizes)> = apps
        .iter()
        .map(|a| {
            (
                a.spec.id.to_owned(),
                a.spec.label.to_owned(),
                a.sizes.clone(),
            )
        })
        .collect();

    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
    let srv = server::ActorShowcaseServer::start_with_repo_root(
        addr,
        apps,
        actor_wasm,
        broker_wasm,
        Some(&repo_root),
    )
    .unwrap();
    let origin = srv.origin();
    let screenshot_dir = env::var_os("WODGET_ACTOR_SCREENSHOT_DIR").map(PathBuf::from);
    let bench_runs: usize = env::var("WODGET_BENCH_RUNS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(3);

    let browser_bin = find_browser();
    let run_id = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let work_dir = env::temp_dir().join(format!("wodget-wasm-actor-{run_id}"));
    let profile_dir = work_dir.join("profile");
    fs::create_dir_all(&profile_dir).unwrap();

    let mut child = ProcessCommand::new(&browser_bin)
        .args([
            "--headless=new",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-networking",
            "--disable-background-mode",
            "--disable-component-update",
            "--disable-sync",
            "--disable-extensions",
            "--disable-breakpad",
            "--window-size=1280,860",
            "--remote-debugging-port=0",
        ])
        .arg(format!("--user-data-dir={}", profile_dir.display()))
        .arg("about:blank")
        .stdout(Stdio::null())
        .stderr(Stdio::from(
            fs::File::create(work_dir.join("browser.stderr.log")).unwrap(),
        ))
        .spawn()
        .expect("failed to launch Chromium");

    let active_port_file = profile_dir.join("DevToolsActivePort");
    let result = (|| -> Result<(), Box<dyn std::error::Error>> {
        let mut cdp = CdpClient::connect_when_ready(&active_port_file, Duration::from_secs(15))?;
        cdp.call("Runtime.enable", json!({}))?;
        cdp.call(
            "Emulation.setFocusEmulationEnabled",
            json!({ "enabled": true }),
        )?;
        cdp.call(
            "Emulation.setDeviceMetricsOverride",
            json!({ "width": 1280, "height": 860, "deviceScaleFactor": 1, "mobile": false }),
        )?;

        println!("=== TWO-WASM-MODULE ACTOR vs. CLASSIC JS+SES HEAD-TO-HEAD BENCHMARK ===");
        println!(
            "SHARED_RUNTIME: actor_wasm={} ({} B raw / {} B gz) broker_wasm={} ({} B raw / {} B gz) dom_shell_js={} B raw / {} B gz ({} lines)",
            actor_wasm_path.display(),
            actor_wasm_size,
            actor_wasm_gz,
            broker_wasm_path.display(),
            broker_wasm_size,
            broker_wasm_gz,
            shell_js_raw,
            shell_js_gz,
            compiler::DOM_SHELL_JS.lines().count()
        );

        // Domain-ready expressions used symmetrically for BOTH Classic JS+SES and WASM-Actor timing.
        let ready_checks: [(&str, &str); 11] = [
            (
                "crm",
                "document.querySelectorAll('#app table tbody tr').length >= 1 && document.body.innerText.includes('Wodget CRM')",
            ),
            (
                "wodget-site",
                "document.body.innerText.includes('Let agents build the UI') && document.querySelectorAll('#app [role=\"tab\"]').length >= 3",
            ),
            (
                "interactive-map",
                "document.querySelector('#app canvas') !== null && document.querySelectorAll('#app .account-row').length >= 1",
            ),
            (
                "ui-tabs",
                "document.querySelectorAll('#app .paper [role=\"tab\"]').length === 4",
            ),
            (
                "ui-listbox",
                "document.querySelectorAll('#app .paper [role=\"option\"]').length === 5",
            ),
            (
                "ui-combobox",
                "document.querySelector('#app .paper input[role=\"combobox\"]') !== null",
            ),
            (
                "ui-menu",
                "document.querySelector('#app .paper .ui-menu-trigger') !== null",
            ),
            (
                "ui-notices",
                "document.querySelectorAll('#app .paper .ui-notice').length >= 2",
            ),
            (
                "ui-controls",
                "document.body.innerText.includes('Reusable controls') && document.querySelectorAll('#app input').length >= 2",
            ),
            (
                "crm-board",
                "document.querySelectorAll('#app .column').length === 6 && document.querySelectorAll('#app .card').length >= 6 && !document.querySelector('#app .handle')?.disabled",
            ),
            (
                "p5-company",
                "document.body.innerText.includes('Aster Labs') && document.querySelectorAll('#app .column').length === 6",
            ),
        ];

        // =====================================================================
        // PART A: HEAD-TO-HEAD LOAD-TIME & BUNDLE-SIZE BENCHMARK (11 APPS)
        // =====================================================================
        for (app_id, ready_expr) in &ready_checks {
            let (_, _, sizes) = bundle_meta.iter().find(|(id, _, _)| id == app_id).unwrap();
            let classic_url = format!("{origin}/classic/{app_id}/");
            let wasm_url = format!("{origin}/apps/{app_id}/");
            let (c_dcl, c_ready) =
                measure_mode_loads(&mut cdp, &srv, &classic_url, false, ready_expr, bench_runs)?;
            let (w_dcl, w_ready) =
                measure_mode_loads(&mut cdp, &srv, &wasm_url, true, ready_expr, bench_runs)?;

            let classic_total_raw =
                sizes.classic_app_js_raw + sizes.classic_ses_js_raw + sizes.classic_css_raw;
            let classic_total_gz =
                sizes.classic_app_js_gz + sizes.classic_ses_js_gz + sizes.classic_css_gz;
            let wasm_marginal_raw = sizes.wasm_wir_raw + sizes.wasm_css_raw;
            let wasm_marginal_gz = sizes.wasm_wir_gz + sizes.wasm_css_gz;
            let wasm_cold_raw =
                wasm_marginal_raw + shell_js_raw + actor_wasm_size + broker_wasm_size;
            let wasm_cold_gz = wasm_marginal_gz + shell_js_gz + actor_wasm_gz + broker_wasm_gz;
            println!(
                "BENCH {app_id:<16} classic_raw={classic_total_raw}B classic_gz={classic_total_gz}B wasm_cold_raw={wasm_cold_raw}B wasm_cold_gz={wasm_cold_gz}B wasm_warm_raw={wasm_marginal_raw}B wasm_warm_gz={wasm_marginal_gz}B wir_raw={}B wir_gz={}B classic_dcl={c_dcl:.1}ms classic_ready={c_ready:.1}ms wasm_dcl={w_dcl:.1}ms wasm_ready={w_ready:.1}ms",
                sizes.wasm_wir_raw, sizes.wasm_wir_gz
            );
        }

        // =====================================================================
        // PART B: FULL INTERACTIVITY VERIFICATION ACROSS ALL 11 APPS (WASM MODE)
        // =====================================================================

        // --- 1. CRM Workspace (11 actors, 39 routes, real Fixture CRUD) ---
        srv.reset_fixture();
        srv.clear_recorded_requests();
        cdp.console_errors.clear();
        cdp.call("Page.navigate", json!({ "url": "about:blank" }))?;
        thread::sleep(Duration::from_millis(60));
        cdp.call(
            "Page.navigate",
            json!({ "url": format!("{origin}/apps/crm/") }),
        )?;
        wait_for_actor_ready(
            &mut cdp,
            "crm",
            "document.querySelectorAll('#app table tbody tr').length >= 1 && document.body.innerText.includes('Wodget CRM')",
        )?;
        assert_zero_actor_js_and_ses(&mut cdp, "crm")?;

        // Navigate across People -> Opportunities -> Pipeline -> Tasks -> back to Companies!
        for (label, expected) in [
            ("people", "people"),
            ("Opportunities", "opportunities"),
            ("Pipeline", "Drag a card"),
            ("tasks", "tasks"),
            ("companies", "companies"),
        ] {
            cdp.eval_json(&format!(
                r#"(() => {{
                  const el = Array.from(document.querySelectorAll('#app .sidebar nav a, #app .sidebar nav button'))
                    .find(n => n.textContent.trim().toLowerCase() === '{}'.toLowerCase());
                  if (!el) throw new Error('missing CRM nav item {}');
                  el.click();
                  return true;
                }})()"#,
                label, label
            ))?;
            wait_until(
                &mut cdp,
                &format!(
                    "window.__WODGET_ACTOR_SHELL__.getStats().inFlight === 0 && document.body.innerText.toLowerCase().includes('{}')",
                    expected.to_lowercase()
                ),
                &format!("CRM navigation to {label} did not render {expected}"),
            )?;
        }

        // Global Search modal (via button.open-search) -> type "Aster" -> verify live search results -> close.
        cdp.eval_json(
            r#"(() => {
              const btn = document.querySelector('#app button.open-search');
              if (!btn) throw new Error('missing CRM open-search button');
              btn.click();
              return true;
            })()"#,
        )?;
        wait_until(
            &mut cdp,
            "document.querySelector('#app dialog.search-dialog[open] input.global-search') !== null",
            "CRM Global Search dialog did not open",
        )?;
        cdp.eval_json(
            "document.querySelector('#app dialog.search-dialog input.global-search').focus()",
        )?;
        for ch in "Aster".chars() {
            cdp.dispatch_char(ch)?;
        }
        wait_until(
            &mut cdp,
            "window.__WODGET_ACTOR_SHELL__.getStats().inFlight === 0 && (document.querySelector('#app dialog.search-dialog')?.innerText || '').includes('Aster 1')",
            "CRM Global Search did not return Aster 1",
        )?;
        cdp.eval_json(
            "document.querySelector('#app dialog.search-dialog button.close-search').click()",
        )?;
        wait_until(
            &mut cdp,
            "document.querySelector('#app dialog.search-dialog[open]') === null",
            "CRM Global Search dialog did not close",
        )?;

        // Create a real company via the CRM New form -> verified WASM broker POST /demo-api/p7_create_company!
        let crm_disp_before = cdp
            .eval_json("window.__WODGET_ACTOR_SHELL__.getStats().dispatches")?
            .as_u64()
            .unwrap();
        cdp.eval_json(
            r#"(() => {
              const btn = document.querySelector('#app section.entity button.new');
              if (!btn) throw new Error('missing CRM Companies New button');
              btn.click();
              return true;
            })()"#,
        )?;
        wait_until(
            &mut cdp,
            "document.querySelector('#app form button.save') !== null || document.querySelector('#app .drawer input') !== null",
            "CRM New Company editor did not open",
        )?;
        cdp.eval_json(
            r#"(() => {
              const inp = document.querySelector('#app .drawer input[type="text"], #app form input:not([type="checkbox"])');
              if (!inp) throw new Error('missing CRM company name input');
              inp.focus();
              return true;
            })()"#,
        )?;
        for ch in "Quantum Harbor".chars() {
            cdp.dispatch_char(ch)?;
        }
        cdp.eval_json(
            r#"(() => {
              const save = document.querySelector('#app button.save');
              if (!save) throw new Error('missing CRM Save button');
              save.click();
              return true;
            })()"#,
        )?;
        wait_until(
            &mut cdp,
            &format!(
                "window.__WODGET_ACTOR_SHELL__.getStats().dispatches > {crm_disp_before} && window.__WODGET_ACTOR_SHELL__.getStats().inFlight === 0 && document.body.innerText.includes('Quantum Harbor')"
            ),
            "CRM create_company mutation did not persist Quantum Harbor",
        )?;

        // Adversarial checks on CRM
        assert_eq!(
            cdp.eval_promise(
                "window.__WODGET_ACTOR_SHELL__.testUnauthorizedFetch('/admin/secret')"
            )?["denied"],
            true
        );
        assert_eq!(
            cdp.eval_promise("window.__WODGET_ACTOR_SHELL__.testReplayAttack()")?["denied"],
            true
        );
        assert_eq!(
            cdp.eval_promise("window.__WODGET_ACTOR_SHELL__.testAmbientAttack()")?["denied"],
            true
        );
        assert!(srv.unauthorized_requests().is_empty());
        assert!(
            cdp.console_errors.is_empty(),
            "crm console errors: {:?}",
            cdp.console_errors
        );
        if let Some(dir) = &screenshot_dir {
            save_screenshot(&mut cdp, &dir.join("crm-wasm-actor.png"))?;
        }
        let crm_stats = cdp.eval_json("window.__WODGET_ACTOR_SHELL__.getStats()")?;
        println!(
            "APP crm: wir={}B actor_js=0B ses=0B nodes={} patches={} avg_patch_us={} avg_broker_us={} dispatches={} blocked={} unauth_hits=0",
            crm_stats["wirBytes"],
            crm_stats["vdomNodesLive"],
            crm_stats["patchTotal"],
            crm_stats["avgPatchUs"],
            crm_stats["avgBrokerUs"],
            crm_stats["dispatches"],
            crm_stats["blockedAttacks"],
        );

        // --- 2. wodget.dev Site App (/apps/wodget-site/) ---
        srv.clear_recorded_requests();
        cdp.console_errors.clear();
        cdp.call("Page.navigate", json!({ "url": "about:blank" }))?;
        thread::sleep(Duration::from_millis(60));
        cdp.call(
            "Page.navigate",
            json!({ "url": format!("{origin}/apps/wodget-site/") }),
        )?;
        wait_for_actor_ready(
            &mut cdp,
            "wodget-site",
            "document.body.innerText.includes('Let agents build the UI') && document.querySelectorAll('#app [role=\"tab\"]').length >= 3",
        )?;
        assert_zero_actor_js_and_ses(&mut cdp, "wodget-site")?;

        // Interact with FlowExplorer tabs on Home page!
        cdp.eval_json(
            r#"(() => {
              const tab = Array.from(document.querySelectorAll('#app [role="tab"]')).find(t => t.textContent.includes('Post the SSN'));
              if (!tab) throw new Error('missing FlowExplorer Post the SSN tab');
              tab.click();
              return true;
            })()"#,
        )?;
        wait_until(
            &mut cdp,
            "document.body.innerText.includes('FLOW_CONTRACT_VIOLATION')",
            "wodget-site FlowExplorer did not switch to Post the SSN violation view",
        )?;
        if let Some(dir) = &screenshot_dir {
            save_screenshot(&mut cdp, &dir.join("wodget-site-wasm-actor.png"))?;
        }

        // Navigate to Components -> open Tabs demo -> interact with live component inside site!
        cdp.eval_json(
            r#"(() => {
              const link = Array.from(document.querySelectorAll('.site-header a, #app a')).find(a => a.textContent.trim() === 'Components');
              if (!link) throw new Error('missing Components nav link');
              link.click();
              return true;
            })()"#,
        )?;
        wait_until(
            &mut cdp,
            "document.body.innerText.includes('Component library') && document.querySelectorAll('#app .component-card').length === 12",
            "wodget-site Components view did not render all 12 component cards",
        )?;
        cdp.eval_json(
            r#"(() => {
              const card = Array.from(document.querySelectorAll('#app .component-card')).find(a => a.textContent.includes('Tabs'));
              if (!card) throw new Error('missing Tabs component card');
              card.click();
              return true;
            })()"#,
        )?;
        wait_until(
            &mut cdp,
            "document.querySelector('#app .component-stage [role=\"tablist\"]') !== null",
            "wodget-site Tabs live component demo did not render",
        )?;

        // Navigate to Playground -> click Check (real POST /site-api/compile_program via WASM broker!)
        cdp.eval_json(
            r#"(() => {
              const link = Array.from(document.querySelectorAll('.site-header a')).find(a => a.textContent.trim() === 'Playground');
              if (!link) throw new Error('missing Playground nav link');
              link.click();
              return true;
            })()"#,
        )?;
        wait_until(
            &mut cdp,
            "document.querySelector('#app textarea#source') !== null",
            "wodget-site Playground editors did not render",
        )?;
        cdp.eval_json(
            r#"(() => {
              const btn = Array.from(document.querySelectorAll('#app .toolbar button')).find(b => b.textContent.trim() === 'Check');
              if (!btn) throw new Error('missing Playground Check button');
              btn.click();
              return true;
            })()"#,
        )?;
        wait_until(
            &mut cdp,
            "window.__WODGET_ACTOR_SHELL__.getStats().inFlight === 0 && document.body.innerText.includes('Admitted. The program type-checks')",
            "wodget-site Playground live Check did not return Admitted",
        )?;
        // Switch flow contract editor to Visual tab (real POST /site-api/describe_contract!)
        cdp.eval_json(
            r#"(() => {
              const tab = Array.from(document.querySelectorAll('#app .contract-modes [role="tab"]')).find(t => t.textContent.trim() === 'Visual');
              if (!tab) throw new Error('missing Visual contract tab');
              tab.click();
              return true;
            })()"#,
        )?;
        wait_until(
            &mut cdp,
            "window.__WODGET_ACTOR_SHELL__.getStats().inFlight === 0 && window.__WODGET_ACTOR_SHELL__.getStats().dispatches >= 2",
            "wodget-site describe_contract did not complete",
        )?;
        if let Some(dir) = &screenshot_dir {
            save_screenshot(&mut cdp, &dir.join("wodget-site-playground-wasm-actor.png"))?;
        }
        assert_eq!(
            cdp.eval_promise(
                "window.__WODGET_ACTOR_SHELL__.testUnauthorizedFetch('/admin/secret')"
            )?["denied"],
            true
        );
        assert!(srv.unauthorized_requests().is_empty());
        assert!(
            cdp.console_errors.is_empty(),
            "wodget-site console errors: {:?}",
            cdp.console_errors
        );
        let site_stats = cdp.eval_json("window.__WODGET_ACTOR_SHELL__.getStats()")?;
        println!(
            "APP wodget-site: wir={}B actor_js=0B ses=0B nodes={} patches={} avg_patch_us={} avg_broker_us={} dispatches={} blocked={} unauth_hits=0",
            site_stats["wirBytes"],
            site_stats["vdomNodesLive"],
            site_stats["patchTotal"],
            site_stats["avgPatchUs"],
            site_stats["avgBrokerUs"],
            site_stats["dispatches"],
            site_stats["blockedAttacks"],
        );

        // --- 3. Interactive Map (/apps/interactive-map/) ---
        srv.clear_recorded_requests();
        cdp.console_errors.clear();
        cdp.call("Page.navigate", json!({ "url": "about:blank" }))?;
        thread::sleep(Duration::from_millis(60));
        cdp.call(
            "Page.navigate",
            json!({ "url": format!("{origin}/apps/interactive-map/") }),
        )?;
        wait_for_actor_ready(
            &mut cdp,
            "interactive-map",
            "document.querySelector('#app canvas') !== null && document.querySelectorAll('#app .account-row').length >= 1",
        )?;
        assert_zero_actor_js_and_ses(&mut cdp, "interactive-map")?;

        // Region filter -> Zoom -> Canvas keyboard ArrowRight selection -> Detail panel updates!
        cdp.eval_json("document.querySelector('#app button.filter-region-east').click()")?;
        wait_until(
            &mut cdp,
            "document.querySelector('#app .visible-count')?.textContent.trim() === '2'",
            "interactive-map East filter did not narrow visible sites to 2",
        )?;
        cdp.eval_json("document.querySelector('#app button.filter-region-all').click()")?;
        wait_until(
            &mut cdp,
            "document.querySelector('#app .visible-count')?.textContent.trim() === '8'",
            "interactive-map All filter did not restore 8 sites",
        )?;
        cdp.eval_json("document.querySelector('#app button.zoom-in').click()")?;
        wait_until(
            &mut cdp,
            "document.querySelector('#app .zoom-val')?.textContent.includes('1.5')",
            "interactive-map Zoom + did not update zoom to 1.5x",
        )?;
        cdp.eval_json("(() => { const c = document.querySelector('#app canvas'); c.focus(); return true; })()")?;
        cdp.dispatch_special_key("ArrowRight", "ArrowRight", 39, 0)?;
        wait_until(
            &mut cdp,
            "document.querySelector('#app .detail-name')?.textContent.includes('Glacier Relay')",
            "interactive-map canvas_points ArrowRight did not select Glacier Relay",
        )?;
        // Also verify real pointer click on canvas picks a site via canvas_points!
        cdp.eval_json(
            r#"(() => {
              const c = document.querySelector('#app canvas');
              const r = c.getBoundingClientRect();
              c.dispatchEvent(new MouseEvent('click', { bubbles: true, clientX: r.left + r.width * 0.5, clientY: r.top + r.height * 0.5 }));
              return true;
            })()"#,
        )?;
        wait_until(
            &mut cdp,
            "document.querySelector('#app .detail-name')?.textContent.includes('Bayou Station')",
            "interactive-map canvas_points click did not change selection from Glacier Relay to Bayou Station",
        )?;
        assert_eq!(
            cdp.eval_promise(
                "window.__WODGET_ACTOR_SHELL__.testUnauthorizedFetch('/admin/secret')"
            )?["denied"],
            true
        );
        assert_eq!(
            cdp.eval_promise("window.__WODGET_ACTOR_SHELL__.testReplayAttack()")?["denied"],
            true
        );
        assert!(srv.unauthorized_requests().is_empty());
        assert!(
            cdp.console_errors.is_empty(),
            "interactive-map console errors: {:?}",
            cdp.console_errors
        );
        if let Some(dir) = &screenshot_dir {
            save_screenshot(&mut cdp, &dir.join("interactive-map-wasm-actor.png"))?;
        }
        let map_stats = cdp.eval_json("window.__WODGET_ACTOR_SHELL__.getStats()")?;
        println!(
            "APP interactive-map: wir={}B actor_js=0B ses=0B nodes={} patches={} avg_patch_us={} avg_broker_us={} dispatches={} blocked={} unauth_hits=0",
            map_stats["wirBytes"],
            map_stats["vdomNodesLive"],
            map_stats["patchTotal"],
            map_stats["avgPatchUs"],
            map_stats["avgBrokerUs"],
            map_stats["dispatches"],
            map_stats["blockedAttacks"],
        );

        // --- 4. UI Tabs (/apps/ui-tabs/) ---
        cdp.console_errors.clear();
        cdp.call("Page.navigate", json!({ "url": "about:blank" }))?;
        thread::sleep(Duration::from_millis(50));
        cdp.call(
            "Page.navigate",
            json!({ "url": format!("{origin}/apps/ui-tabs/") }),
        )?;
        wait_for_actor_ready(
            &mut cdp,
            "ui-tabs",
            "document.querySelectorAll('#app .paper [role=\"tab\"]').length === 4",
        )?;
        assert_zero_actor_js_and_ses(&mut cdp, "ui-tabs")?;
        cdp.eval_json(
            "document.querySelector('#app .paper [role=\"tab\"][tabindex=\"0\"]').focus()",
        )?;
        cdp.dispatch_special_key("ArrowRight", "ArrowRight", 39, 0)?;
        cdp.dispatch_special_key("Enter", "Enter", 13, 0)?;
        wait_until(
            &mut cdp,
            "document.querySelector('#app .result')?.textContent.trim() === 'c'",
            "ui-tabs ArrowRight+Enter did not skip disabled tab b and activate tab c",
        )?;
        cdp.dispatch_special_key("End", "End", 35, 0)?;
        cdp.dispatch_special_key("Enter", "Enter", 13, 0)?;
        wait_until(
            &mut cdp,
            "document.querySelector('#app .result')?.textContent.trim() === 'd'",
            "ui-tabs End+Enter did not activate History (d)",
        )?;
        cdp.dispatch_special_key("Home", "Home", 36, 0)?;
        cdp.dispatch_special_key("Enter", "Enter", 13, 0)?;
        wait_until(
            &mut cdp,
            "document.querySelector('#app .result')?.textContent.trim() === 'a'",
            "ui-tabs Home+Enter did not activate Overview (a)",
        )?;
        assert!(
            cdp.console_errors.is_empty(),
            "ui-tabs console errors: {:?}",
            cdp.console_errors
        );
        if let Some(dir) = &screenshot_dir {
            save_screenshot(&mut cdp, &dir.join("ui-tabs-wasm-actor.png"))?;
        }
        let s = cdp.eval_json("window.__WODGET_ACTOR_SHELL__.getStats()")?;
        println!(
            "APP ui-tabs: wir={}B actor_js=0B ses=0B nodes={} patches={} avg_patch_us={} avg_broker_us={} dispatches={} blocked={} unauth_hits=0",
            s["wirBytes"],
            s["vdomNodesLive"],
            s["patchTotal"],
            s["avgPatchUs"],
            s["avgBrokerUs"],
            s["dispatches"],
            s["blockedAttacks"]
        );

        // --- 5. UI Listbox (/apps/ui-listbox/) ---
        cdp.console_errors.clear();
        cdp.call("Page.navigate", json!({ "url": "about:blank" }))?;
        thread::sleep(Duration::from_millis(50));
        cdp.call(
            "Page.navigate",
            json!({ "url": format!("{origin}/apps/ui-listbox/") }),
        )?;
        wait_for_actor_ready(
            &mut cdp,
            "ui-listbox",
            "document.querySelectorAll('#app .paper [role=\"option\"]').length === 5",
        )?;
        assert_zero_actor_js_and_ses(&mut cdp, "ui-listbox")?;
        cdp.eval_json("document.querySelector('#app .paper [role=\"listbox\"]').focus()")?;
        cdp.dispatch_special_key("ArrowDown", "ArrowDown", 40, 0)?;
        cdp.dispatch_special_key("Enter", "Enter", 13, 0)?;
        wait_until(
            &mut cdp,
            "Number(document.querySelector('#app .changes')?.textContent.trim()) >= 1 && Boolean(document.querySelector('#app .paper [role=\"listbox\"]')?.getAttribute('aria-activedescendant'))",
            "ui-listbox ArrowDown+Enter did not update selection & aria-activedescendant",
        )?;
        assert!(
            cdp.console_errors.is_empty(),
            "ui-listbox console errors: {:?}",
            cdp.console_errors
        );
        if let Some(dir) = &screenshot_dir {
            save_screenshot(&mut cdp, &dir.join("ui-listbox-wasm-actor.png"))?;
        }
        let s = cdp.eval_json("window.__WODGET_ACTOR_SHELL__.getStats()")?;
        println!(
            "APP ui-listbox: wir={}B actor_js=0B ses=0B nodes={} patches={} avg_patch_us={} avg_broker_us={} dispatches={} blocked={} unauth_hits=0",
            s["wirBytes"],
            s["vdomNodesLive"],
            s["patchTotal"],
            s["avgPatchUs"],
            s["avgBrokerUs"],
            s["dispatches"],
            s["blockedAttacks"]
        );

        // --- 6. UI Combobox (/apps/ui-combobox/) ---
        cdp.console_errors.clear();
        cdp.call("Page.navigate", json!({ "url": "about:blank" }))?;
        thread::sleep(Duration::from_millis(50));
        cdp.call(
            "Page.navigate",
            json!({ "url": format!("{origin}/apps/ui-combobox/") }),
        )?;
        wait_for_actor_ready(
            &mut cdp,
            "ui-combobox",
            "document.querySelector('#app .paper input[role=\"combobox\"]') !== null",
        )?;
        assert_zero_actor_js_and_ses(&mut cdp, "ui-combobox")?;
        cdp.eval_json("document.querySelector('#app .paper input[role=\"combobox\"]').focus()")?;
        cdp.dispatch_char('C')?;
        cdp.dispatch_char('h')?;
        wait_until(
            &mut cdp,
            "(() => { const i = document.querySelector('#app .paper input[role=\"combobox\"]'); return i.value === 'Ch' && i.selectionStart === 2 && document.querySelectorAll('#app .paper [role=\"option\"]').length === 1; })()",
            "ui-combobox typing 'Ch' did not preserve caret or filter popup to Cherry",
        )?;
        if let Some(dir) = &screenshot_dir {
            save_screenshot(&mut cdp, &dir.join("ui-combobox-wasm-actor.png"))?;
        }
        cdp.dispatch_special_key("ArrowDown", "ArrowDown", 40, 0)?;
        cdp.dispatch_special_key("Enter", "Enter", 13, 0)?;
        wait_until(
            &mut cdp,
            "document.querySelector('#app .result')?.textContent.trim() === 'chosen:c'",
            "ui-combobox ArrowDown+Enter did not choose Cherry (c)",
        )?;
        assert!(
            cdp.console_errors.is_empty(),
            "ui-combobox console errors: {:?}",
            cdp.console_errors
        );
        let s = cdp.eval_json("window.__WODGET_ACTOR_SHELL__.getStats()")?;
        println!(
            "APP ui-combobox: wir={}B actor_js=0B ses=0B nodes={} patches={} avg_patch_us={} avg_broker_us={} dispatches={} blocked={} unauth_hits=0",
            s["wirBytes"],
            s["vdomNodesLive"],
            s["patchTotal"],
            s["avgPatchUs"],
            s["avgBrokerUs"],
            s["dispatches"],
            s["blockedAttacks"]
        );

        // --- 7. UI Menu (/apps/ui-menu/) ---
        cdp.console_errors.clear();
        cdp.call("Page.navigate", json!({ "url": "about:blank" }))?;
        thread::sleep(Duration::from_millis(50));
        cdp.call(
            "Page.navigate",
            json!({ "url": format!("{origin}/apps/ui-menu/") }),
        )?;
        wait_for_actor_ready(
            &mut cdp,
            "ui-menu",
            "document.querySelector('#app .paper .ui-menu-trigger') !== null",
        )?;
        assert_zero_actor_js_and_ses(&mut cdp, "ui-menu")?;
        cdp.eval_json("document.querySelector('#app .paper .ui-menu-trigger').click()")?;
        wait_until(
            &mut cdp,
            "document.querySelector('#app .paper .ui-menu-trigger')?.getAttribute('aria-expanded') === 'true'",
            "ui-menu trigger click did not open popover menu",
        )?;
        if let Some(dir) = &screenshot_dir {
            save_screenshot(&mut cdp, &dir.join("ui-menu-wasm-actor.png"))?;
        }
        cdp.dispatch_special_key("ArrowDown", "ArrowDown", 40, 0)?;
        cdp.dispatch_special_key("Escape", "Escape", 27, 0)?;
        wait_until(
            &mut cdp,
            "document.querySelector('#app .paper .ui-menu-trigger')?.getAttribute('aria-expanded') === 'false'",
            "ui-menu Escape did not close popover menu",
        )?;
        assert!(
            cdp.console_errors.is_empty(),
            "ui-menu console errors: {:?}",
            cdp.console_errors
        );
        let s = cdp.eval_json("window.__WODGET_ACTOR_SHELL__.getStats()")?;
        println!(
            "APP ui-menu: wir={}B actor_js=0B ses=0B nodes={} patches={} avg_patch_us={} avg_broker_us={} dispatches={} blocked={} unauth_hits=0",
            s["wirBytes"],
            s["vdomNodesLive"],
            s["patchTotal"],
            s["avgPatchUs"],
            s["avgBrokerUs"],
            s["dispatches"],
            s["blockedAttacks"]
        );

        // --- 8. UI Notices (/apps/ui-notices/) ---
        cdp.console_errors.clear();
        cdp.call("Page.navigate", json!({ "url": "about:blank" }))?;
        thread::sleep(Duration::from_millis(50));
        cdp.call(
            "Page.navigate",
            json!({ "url": format!("{origin}/apps/ui-notices/") }),
        )?;
        wait_for_actor_ready(
            &mut cdp,
            "ui-notices",
            "document.querySelectorAll('#app .paper .ui-notice').length >= 2",
        )?;
        assert_zero_actor_js_and_ses(&mut cdp, "ui-notices")?;
        cdp.eval_json("document.querySelector('#app button.timed').click()")?;
        wait_until(
            &mut cdp,
            "document.body.innerText.includes('Timed Undo')",
            "ui-notices timed notice did not render",
        )?;
        if let Some(dir) = &screenshot_dir {
            save_screenshot(&mut cdp, &dir.join("ui-notices-wasm-actor.png"))?;
        }
        wait_until(
            &mut cdp,
            "document.querySelector('#app .result')?.textContent.trim() === 'expired:timed'",
            "ui-notices timer_countdown did not expire timed notice",
        )?;
        assert!(
            cdp.console_errors.is_empty(),
            "ui-notices console errors: {:?}",
            cdp.console_errors
        );
        let s = cdp.eval_json("window.__WODGET_ACTOR_SHELL__.getStats()")?;
        println!(
            "APP ui-notices: wir={}B actor_js=0B ses=0B nodes={} patches={} avg_patch_us={} avg_broker_us={} dispatches={} blocked={} unauth_hits=0",
            s["wirBytes"],
            s["vdomNodesLive"],
            s["patchTotal"],
            s["avgPatchUs"],
            s["avgBrokerUs"],
            s["dispatches"],
            s["blockedAttacks"]
        );

        // --- 9. UI Controls (/apps/ui-controls/) ---
        cdp.console_errors.clear();
        cdp.call("Page.navigate", json!({ "url": "about:blank" }))?;
        thread::sleep(Duration::from_millis(50));
        cdp.call(
            "Page.navigate",
            json!({ "url": format!("{origin}/apps/ui-controls/") }),
        )?;
        wait_for_actor_ready(
            &mut cdp,
            "ui-controls",
            "document.body.innerText.includes('Reusable controls') && document.querySelectorAll('#app input').length >= 2",
        )?;
        assert_zero_actor_js_and_ses(&mut cdp, "ui-controls")?;
        let ui_writes_before = cdp
            .eval_json("window.__WODGET_ACTOR_SHELL__.getStats().controlledInputWrites")?
            .as_u64()
            .unwrap();
        cdp.eval_json(
            r#"(() => {
              const inp = document.querySelector('#app .unstyled input');
              inp.focus();
              inp.setSelectionRange(2, 2);
              return inp.value;
            })()"#,
        )?;
        cdp.dispatch_char('X')?;
        cdp.dispatch_char('Y')?;
        let ui_caret = cdp.eval_json(
            r#"(() => {
              const inp = document.querySelector('#app .unstyled input');
              const mirror = document.querySelector('#app .theme-paper input');
              return { value: inp.value, mirror: mirror ? mirror.value : null, start: inp.selectionStart, end: inp.selectionEnd, counts: document.querySelector('#app .counts')?.textContent || '', writes: window.__WODGET_ACTOR_SHELL__.getStats().controlledInputWrites };
            })()"#,
        )?;
        assert_eq!(ui_caret["value"], "AlXYpha");
        assert_eq!(ui_caret["mirror"], "AlXYpha");
        assert_eq!(ui_caret["start"], 4);
        assert_eq!(ui_caret["end"], 4);
        assert_eq!(ui_caret["writes"].as_u64().unwrap(), ui_writes_before + 2);
        cdp.eval_json("document.querySelector('#app button.toggle-invalid').click()")?;
        wait_until(
            &mut cdp,
            "document.body.innerText.includes('A name is required')",
            "UI Controls validation error did not render",
        )?;
        // Also verify Disclosure toggle (aria-expanded true -> false -> true)!
        cdp.eval_json(
            "document.querySelector('#app .theme-paper .ui-disclosure-trigger').click()",
        )?;
        wait_until(
            &mut cdp,
            "document.querySelector('#app .theme-paper .ui-disclosure-trigger')?.getAttribute('aria-expanded') === 'false'",
            "UI Controls Disclosure did not collapse",
        )?;
        cdp.eval_json(
            "document.querySelector('#app .theme-paper .ui-disclosure-trigger').click()",
        )?;
        wait_until(
            &mut cdp,
            "document.querySelector('#app .theme-paper .ui-disclosure-trigger')?.getAttribute('aria-expanded') === 'true'",
            "UI Controls Disclosure did not re-expand",
        )?;
        assert!(
            cdp.console_errors.is_empty(),
            "ui-controls console errors: {:?}",
            cdp.console_errors
        );
        if let Some(dir) = &screenshot_dir {
            save_screenshot(&mut cdp, &dir.join("ui-controls-wasm-actor.png"))?;
        }
        let s = cdp.eval_json("window.__WODGET_ACTOR_SHELL__.getStats()")?;
        println!(
            "APP ui-controls: wir={}B actor_js=0B ses=0B nodes={} patches={} avg_patch_us={} avg_broker_us={} dispatches={} blocked={} unauth_hits=0",
            s["wirBytes"],
            s["vdomNodesLive"],
            s["patchTotal"],
            s["avgPatchUs"],
            s["avgBrokerUs"],
            s["dispatches"],
            s["blockedAttacks"]
        );

        // --- 10. CRM Board (/apps/crm-board/) ---
        srv.reset_fixture();
        srv.clear_recorded_requests();
        cdp.console_errors.clear();
        cdp.call("Page.navigate", json!({ "url": "about:blank" }))?;
        thread::sleep(Duration::from_millis(50));
        cdp.call(
            "Page.navigate",
            json!({ "url": format!("{origin}/apps/crm-board/") }),
        )?;
        wait_for_actor_ready(
            &mut cdp,
            "crm-board",
            "document.querySelectorAll('#app .column').length === 6 && document.querySelectorAll('#app .card').length >= 6 && !document.querySelector('#app .handle')?.disabled",
        )?;
        assert_zero_actor_js_and_ses(&mut cdp, "crm-board")?;
        let dispatches_before_move = cdp
            .eval_json("window.__WODGET_ACTOR_SHELL__.getStats().dispatches")?
            .as_u64()
            .unwrap();
        cdp.eval_json("document.querySelector('#app .column .handle:not([disabled])').focus()")?;
        cdp.dispatch_special_key(" ", "Space", 32, 0)?;
        cdp.dispatch_special_key("ArrowDown", "ArrowDown", 40, 0)?;
        cdp.dispatch_special_key("Enter", "Enter", 13, 0)?;
        wait_until(
            &mut cdp,
            &format!(
                "window.__WODGET_ACTOR_SHELL__.getStats().dispatches > {dispatches_before_move} && window.__WODGET_ACTOR_SHELL__.getStats().inFlight === 0 && document.querySelector('#app .notice')?.textContent.includes('Stage saved')"
            ),
            "CRM Board p8_move mutation did not complete via WASM actor + broker",
        )?;
        assert_eq!(
            cdp.eval_promise(
                "window.__WODGET_ACTOR_SHELL__.testUnauthorizedFetch('/admin/secret')"
            )?["denied"],
            true
        );
        assert_eq!(
            cdp.eval_promise("window.__WODGET_ACTOR_SHELL__.testReplayAttack()")?["denied"],
            true
        );
        assert!(srv.unauthorized_requests().is_empty());
        assert!(
            cdp.console_errors.is_empty(),
            "crm-board console errors: {:?}",
            cdp.console_errors
        );
        let s = cdp.eval_json("window.__WODGET_ACTOR_SHELL__.getStats()")?;
        println!(
            "APP crm-board: wir={}B actor_js=0B ses=0B nodes={} patches={} avg_patch_us={} avg_broker_us={} dispatches={} blocked={} unauth_hits=0",
            s["wirBytes"],
            s["vdomNodesLive"],
            s["patchTotal"],
            s["avgPatchUs"],
            s["avgBrokerUs"],
            s["dispatches"],
            s["blockedAttacks"]
        );

        // --- 11. CRM Queries (/apps/p5-company/) ---
        srv.clear_recorded_requests();
        cdp.console_errors.clear();
        cdp.call("Page.navigate", json!({ "url": "about:blank" }))?;
        thread::sleep(Duration::from_millis(50));
        cdp.call(
            "Page.navigate",
            json!({ "url": format!("{origin}/apps/p5-company/") }),
        )?;
        wait_for_actor_ready(
            &mut cdp,
            "p5-company",
            "document.body.innerText.includes('Aster Labs') && document.querySelectorAll('#app .column').length === 6",
        )?;
        assert_zero_actor_js_and_ses(&mut cdp, "p5-company")?;
        let p5_disp_before = cdp
            .eval_json("window.__WODGET_ACTOR_SHELL__.getStats().dispatches")?
            .as_u64()
            .unwrap();
        cdp.eval_json("document.querySelector('#app button.choose-beacon').click()")?;
        wait_until(
            &mut cdp,
            &format!(
                "window.__WODGET_ACTOR_SHELL__.getStats().dispatches > {p5_disp_before} && window.__WODGET_ACTOR_SHELL__.getStats().inFlight === 0 && document.body.innerText.includes('Selected company: Beacon Works')"
            ),
            "p5-company did not switch selected company to Beacon Works",
        )?;
        assert_eq!(
            cdp.eval_promise(
                "window.__WODGET_ACTOR_SHELL__.testUnauthorizedFetch('/demo-api/p8_move')"
            )?["denied"],
            true
        );
        assert!(srv.unauthorized_requests().is_empty());
        assert!(
            cdp.console_errors.is_empty(),
            "p5-company console errors: {:?}",
            cdp.console_errors
        );
        let s = cdp.eval_json("window.__WODGET_ACTOR_SHELL__.getStats()")?;
        println!(
            "APP p5-company: wir={}B actor_js=0B ses=0B nodes={} patches={} avg_patch_us={} avg_broker_us={} dispatches={} blocked={} unauth_hits=0",
            s["wirBytes"],
            s["vdomNodesLive"],
            s["patchTotal"],
            s["avgPatchUs"],
            s["avgBrokerUs"],
            s["dispatches"],
            s["blockedAttacks"]
        );

        let _ = cdp.call("Browser.close", json!({}));
        Ok(())
    })();

    let _ = child.kill();
    let _ = child.wait();
    let stderr_log = fs::read_to_string(work_dir.join("browser.stderr.log")).unwrap_or_default();
    let _ = fs::remove_dir_all(&work_dir);

    if let Err(err) = result {
        panic!(
            "real Chromium WASM actor showcase verification failed: {err}\n--- browser.stderr.log ---\n{stderr_log}"
        );
    }
}

fn assert_zero_actor_js_and_ses(
    cdp: &mut CdpClient,
    app_id: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let resources = cdp.eval_json(
        r#"performance.getEntriesByType('resource').map(e => new URL(e.name).pathname)"#,
    )?;
    let paths: Vec<String> = resources
        .as_array()
        .ok_or("resource entries not array")?
        .iter()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect();
    assert!(
        !paths.iter().any(|p| p.ends_with("/app.js")),
        "{app_id}: loaded forbidden app.js: {paths:?}"
    );
    assert!(
        !paths.iter().any(|p| p.ends_with("/ses.js")),
        "{app_id}: loaded forbidden ses.js: {paths:?}"
    );
    let js_files: Vec<&String> = paths.iter().filter(|p| p.ends_with(".js")).collect();
    assert_eq!(
        js_files,
        vec!["/dom-shell.js"],
        "{app_id}: ONLY /dom-shell.js may be loaded as JS, found {js_files:?}"
    );
    assert!(
        paths.iter().any(|p| p == "/actor_wasm_runtime.wasm"),
        "{app_id}: missing actor_wasm_runtime.wasm in resource list: {paths:?}"
    );
    assert!(
        paths.iter().any(|p| p == "/fetch_broker_wasm.wasm"),
        "{app_id}: missing fetch_broker_wasm.wasm in resource list: {paths:?}"
    );
    Ok(())
}

fn wait_for_actor_ready(
    cdp: &mut CdpClient,
    app_id: &str,
    domain_check_js: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let probe = cdp.eval_json(&format!(
            r#"(() => {{
              const ready = document.documentElement.dataset.ready || '';
              const st = window.__WODGET_ACTOR_SHELL__?.getStats() || null;
              const domainOk = (() => {{ try {{ return Boolean({domain_check_js}); }} catch {{ return false; }} }})();
              return {{ ready, shellReady: Boolean(st?.ready), inFlight: st?.inFlight ?? 1, err: st?.error || null, domainOk }};
            }})()"#
        ))?;
        if let Some(err) = probe["err"].as_str() {
            return Err(format!("{app_id}: WASM actor shell error: {err}").into());
        }
        if probe["ready"] == "false" {
            let body = cdp.eval_json("document.body.innerText.slice(0, 400)")?;
            return Err(format!("{app_id}: startup failed: {body}").into());
        }
        if probe["ready"] == "true"
            && probe["shellReady"] == true
            && probe["inFlight"] == 0
            && probe["domainOk"] == true
        {
            return Ok(());
        }
        if Instant::now() > deadline {
            let body = cdp.eval_json("document.body.innerText.slice(0, 500)")?;
            return Err(format!(
                "{app_id}: timed out waiting for ready+domain (probe={probe}, body={body})"
            )
            .into());
        }
        thread::sleep(Duration::from_millis(50));
    }
}

fn wait_until(
    cdp: &mut CdpClient,
    expr: &str,
    msg: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        if cdp.eval_json(&format!("Boolean({expr})"))? == true {
            return Ok(());
        }
        if Instant::now() > deadline {
            return Err(msg.into());
        }
        thread::sleep(Duration::from_millis(40));
    }
}

fn save_screenshot(cdp: &mut CdpClient, path: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let shot = cdp.call(
        "Page.captureScreenshot",
        json!({ "format": "png", "captureBeyondViewport": false }),
    )?;
    let png = decode_base64(shot["data"].as_str().ok_or("missing screenshot data")?)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, png)?;
    println!("Saved screenshot: {}", path.display());
    Ok(())
}

// ---- Minimal Loopback CDP Helpers (Zero External Dependencies) ----

fn find_browser() -> PathBuf {
    if let Some(path) = env::var_os("BROWSER_BIN") {
        return PathBuf::from(path);
    }
    for candidate in [
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        "/usr/bin/chromium",
        "/usr/bin/google-chrome",
    ] {
        let p = PathBuf::from(candidate);
        if p.is_file() {
            return p;
        }
    }
    panic!("Set BROWSER_BIN to a Chromium executable.");
}

struct CdpClient {
    stream: TcpStream,
    next_id: u64,
    console_errors: Vec<String>,
}

impl CdpClient {
    fn connect_when_ready(
        active_port_file: &Path,
        timeout: Duration,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let start = Instant::now();
        loop {
            if start.elapsed() > timeout {
                return Err("timed out waiting for Chromium DevToolsActivePort".into());
            }
            if let Ok(text) = fs::read_to_string(active_port_file)
                && let Some(port) = text.lines().next().and_then(|l| l.parse::<u16>().ok())
                && let Ok(targets) = Self::list_targets(port)
                && let Some(ws_url) = targets
                    .as_array()
                    .and_then(|arr| arr.iter().find(|t| t["type"] == "page"))
                    .and_then(|t| t["webSocketDebuggerUrl"].as_str())
            {
                return Self::connect_ws(ws_url);
            }
            thread::sleep(Duration::from_millis(25));
        }
    }

    fn list_targets(port: u16) -> Result<Value, Box<dyn std::error::Error>> {
        let mut stream = TcpStream::connect(("127.0.0.1", port))?;
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        write!(
            stream,
            "GET /json/list HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        )?;
        let mut header = Vec::new();
        let mut byte = [0u8; 1];
        while !header.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte)?;
            header.push(byte[0]);
            if header.len() > 8192 {
                return Err("debugger headers too large".into());
            }
        }
        let header_str = String::from_utf8(header)?;
        let length: usize = header_str
            .lines()
            .filter_map(|l| l.split_once(':'))
            .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
            .ok_or("missing debugger content-length")?
            .1
            .trim()
            .parse()?;
        if length > 1_000_000 {
            return Err("debugger targets too large".into());
        }
        let mut body = vec![0u8; length];
        stream.read_exact(&mut body)?;
        Ok(serde_json::from_slice(&body)?)
    }

    fn connect_ws(url: &str) -> Result<Self, Box<dyn std::error::Error>> {
        let rest = url
            .strip_prefix("ws://127.0.0.1:")
            .ok_or("non-loopback debugger URL")?;
        let (port_str, path) = rest.split_once('/').ok_or("invalid debugger URL")?;
        let port: u16 = port_str.parse()?;
        let mut stream = TcpStream::connect(("127.0.0.1", port))?;
        stream.set_read_timeout(Some(Duration::from_secs(15)))?;
        stream.set_write_timeout(Some(Duration::from_secs(5)))?;
        write!(
            stream,
            "GET /{path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
        )?;
        let mut header = Vec::new();
        let mut byte = [0u8; 1];
        while !header.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte)?;
            header.push(byte[0]);
            if header.len() > 8192 {
                return Err("websocket handshake too large".into());
            }
        }
        if !header.starts_with(b"HTTP/1.1 101 ") {
            return Err("websocket upgrade rejected".into());
        }
        Ok(Self {
            stream,
            next_id: 0,
            console_errors: Vec::new(),
        })
    }

    fn send_frame(&mut self, payload: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
        let mut header = vec![0x81];
        if payload.len() < 126 {
            header.push(0x80 | payload.len() as u8);
        } else if payload.len() <= 65_535 {
            header.push(0x80 | 126);
            header.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        } else {
            header.push(0x80 | 127);
            header.extend_from_slice(&(payload.len() as u64).to_be_bytes());
        }
        let mask = [0x13, 0x47, 0x29, 0x81];
        header.extend_from_slice(&mask);
        self.stream.write_all(&header)?;
        let masked: Vec<u8> = payload
            .iter()
            .enumerate()
            .map(|(i, b)| b ^ mask[i % 4])
            .collect();
        self.stream.write_all(&masked)?;
        Ok(())
    }

    fn recv_frame(&mut self) -> Result<Value, Box<dyn std::error::Error>> {
        let mut message = Vec::new();
        loop {
            let mut h = [0u8; 2];
            self.stream.read_exact(&mut h)?;
            let mut len = (h[1] & 0x7f) as u64;
            if len == 126 {
                let mut b = [0u8; 2];
                self.stream.read_exact(&mut b)?;
                len = u16::from_be_bytes(b) as u64;
            } else if len == 127 {
                let mut b = [0u8; 8];
                self.stream.read_exact(&mut b)?;
                len = u64::from_be_bytes(b);
            }
            if len > 16_000_000 {
                return Err("CDP frame exceeds 16 MiB".into());
            }
            let mut body = vec![0u8; len as usize];
            self.stream.read_exact(&mut body)?;
            let opcode = h[0] & 0x0f;
            if opcode == 8 {
                return Err("CDP socket closed".into());
            }
            if !matches!(opcode, 0 | 1) {
                continue;
            }
            message.extend_from_slice(&body);
            if h[0] & 0x80 != 0 {
                return Ok(serde_json::from_slice(&message)?);
            }
        }
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value, Box<dyn std::error::Error>> {
        self.next_id += 1;
        let id = self.next_id;
        let wire = serde_json::to_vec(&json!({ "id": id, "method": method, "params": params }))?;
        self.send_frame(&wire)?;
        loop {
            let msg = self.recv_frame()?;
            if msg["id"] == id {
                if !msg["error"].is_null() {
                    return Err(format!("CDP {method} error: {}", msg["error"]).into());
                }
                return Ok(msg["result"].clone());
            }
            if msg["method"] == "Runtime.exceptionThrown" {
                self.console_errors
                    .push(format!("exceptionThrown: {}", msg["params"]));
            } else if msg["method"] == "Runtime.consoleAPICalled"
                && msg["params"]["type"] == "error"
            {
                self.console_errors
                    .push(format!("console.error: {}", msg["params"]["args"]));
            }
        }
    }

    fn eval_json(&mut self, expr: &str) -> Result<Value, Box<dyn std::error::Error>> {
        let res = self.call(
            "Runtime.evaluate",
            json!({ "expression": expr, "returnByValue": true }),
        )?;
        if !res["exceptionDetails"].is_null() {
            return Err(format!("JS exception in `{expr}`: {}", res["exceptionDetails"]).into());
        }
        Ok(res["result"]["value"].clone())
    }

    fn eval_promise(&mut self, expr: &str) -> Result<Value, Box<dyn std::error::Error>> {
        let res = self.call(
            "Runtime.evaluate",
            json!({ "expression": expr, "awaitPromise": true, "returnByValue": true }),
        )?;
        if !res["exceptionDetails"].is_null() {
            return Err(format!(
                "JS async exception in `{expr}`: {}",
                res["exceptionDetails"]
            )
            .into());
        }
        Ok(res["result"]["value"].clone())
    }

    fn dispatch_char(&mut self, ch: char) -> Result<(), Box<dyn std::error::Error>> {
        let text = ch.to_string();
        let (code, vk) = if ch.is_ascii_alphabetic() {
            let upper = ch.to_ascii_uppercase();
            (format!("Key{upper}"), upper as u32)
        } else if ch == ' ' {
            ("Space".to_owned(), 32u32)
        } else if ch == '.' {
            ("Period".to_owned(), 190u32)
        } else {
            ("Unidentified".to_owned(), 0u32)
        };
        self.call(
            "Input.dispatchKeyEvent",
            json!({
                "type": "keyDown",
                "key": text,
                "code": code,
                "text": text,
                "unmodifiedText": text,
                "windowsVirtualKeyCode": vk,
                "nativeVirtualKeyCode": vk,
            }),
        )?;
        self.call(
            "Input.dispatchKeyEvent",
            json!({
                "type": "keyUp",
                "key": text,
                "code": code,
                "windowsVirtualKeyCode": vk,
                "nativeVirtualKeyCode": vk,
            }),
        )?;
        Ok(())
    }

    fn dispatch_special_key(
        &mut self,
        key: &str,
        code: &str,
        vk: u32,
        modifiers: u32,
    ) -> Result<(), Box<dyn std::error::Error>> {
        for kind in ["keyDown", "keyUp"] {
            let mut payload = json!({
                "type": kind,
                "key": key,
                "code": code,
                "windowsVirtualKeyCode": vk,
                "nativeVirtualKeyCode": vk,
                "modifiers": modifiers,
            });
            if kind == "keyDown" && key == "Enter" {
                payload["text"] = json!("\r");
                payload["unmodifiedText"] = json!("\r");
            }
            self.call("Input.dispatchKeyEvent", payload)?;
        }
        Ok(())
    }
}

fn decode_base64(input: &str) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let mut bits = 0u32;
    let mut count = 0;
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    for c in input.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b'\r' | b'\n' => continue,
            _ => return Err("invalid base64 byte".into()),
        };
        bits = (bits << 6) | u32::from(v);
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
        }
    }
    Ok(out)
}
