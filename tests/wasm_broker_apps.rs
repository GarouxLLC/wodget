//! Unit + real headless Chromium CDP integration tests for the real compiled
//! Wodget transactional example apps (`crm`, `crm-board`, `plan-review`)
//! mediated by the verified `fetch-broker-wasm` WebAssembly security broker.
//!
//! Deterministic unit checks:
//!   cargo test --locked --test wasm_broker_apps
//!
//! Full real-Chromium CDP + loopback server + real `fetch_broker_wasm.wasm` check:
//!   cargo test --locked --test wasm_broker_apps -- --ignored --nocapture

#[path = "../examples/wasm-broker-apps/compiler.rs"]
mod compiler;
#[path = "../examples/wasm-broker-apps/server.rs"]
mod server;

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
fn all_three_real_apps_compile_and_derive_valid_broker_plans() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let apps = compiler::compile_all_apps(&repo_root).expect("all 3 real Wodget apps must compile");
    assert_eq!(apps.len(), 3);

    for app in &apps {
        assert!(
            app.files.contains_key("index.html"),
            "{} missing index.html",
            app.spec.id
        );
        assert!(
            app.files.contains_key("app.js"),
            "{} missing app.js",
            app.spec.id
        );
        assert!(
            app.files.contains_key("app.css"),
            "{} missing app.css",
            app.spec.id
        );
        assert!(
            app.files.contains_key("ses.js"),
            "{} missing ses.js",
            app.spec.id
        );
        assert!(
            app.files.contains_key("broker-config.js"),
            "{} missing broker-config.js",
            app.spec.id
        );
        let html = String::from_utf8_lossy(&app.files["index.html"]);
        let interceptor_pos = html
            .find("/wasm-broker-interceptor.js")
            .expect("injected interceptor tag");
        let ses_pos = html.find("ses.js").expect("ses.js tag");
        let app_pos = html.find("app.js").expect("app.js tag");
        assert!(
            interceptor_pos < ses_pos && ses_pos < app_pos,
            "{}: interceptor must load strictly before ses.js and app.js",
            app.spec.id
        );
        assert!(
            !app.broker_plans.is_empty(),
            "{}: must derive >= 1 verified HTTP plan",
            app.spec.id
        );
        assert_eq!(
            app.broker_policy.declared.len(),
            app.broker_plans.len(),
            "{}: 1:1 grants and plans",
            app.spec.id
        );

        // Execute a real verified mediation trace against every app's derived Policy + Plan[0].
        let grant0 = app.broker_policy.declared[0];
        let plan0 = &app.broker_plans[0];
        let make_valid_req = |origin: usize| Request {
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
            has_body: true,
            body: b"{}".to_vec(),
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
        let cross_origin_req = make_valid_req(2);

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
                    request: make_valid_req(plan0.origin),
                },
            },
            // Replay of already-issued invocation 0 must be Denied.
            Frame {
                caller: adapter0,
                command: Command::Issue {
                    handle: 1,
                    invocation: 0,
                    declared_slot: 0,
                    approved_slot: 0,
                    request: make_valid_req(plan0.origin),
                },
            },
            Frame {
                caller: adapter0,
                command: Command::Return {
                    invocation: 0,
                    value: vec![Atom::Data],
                },
            },
            // Open invocation 1 and submit unauthorized /admin/secret & cross-origin requests.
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
                    request: cross_origin_req,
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
        assert!(
            report.complete,
            "{}: mediation trace incomplete",
            app.spec.id
        );
        assert!(matches!(report.observations[0], Observation::Value { .. }));
        assert!(matches!(report.observations[1], Observation::Opened { .. }));
        assert!(matches!(
            report.observations[2],
            Observation::Dispatch { .. }
        ));
        assert_eq!(report.observations[3], Observation::Denied);
        assert!(matches!(
            report.observations[4],
            Observation::Returned { invocation: 0 }
        ));
        assert!(matches!(report.observations[5], Observation::Opened { .. }));
        assert_eq!(report.observations[6], Observation::Denied);
        assert_eq!(report.observations[7], Observation::Denied);
    }

    let crm = apps.iter().find(|a| a.spec.id == "crm").unwrap();
    let board = apps.iter().find(|a| a.spec.id == "crm-board").unwrap();
    let plan = apps.iter().find(|a| a.spec.id == "plan-review").unwrap();

    assert!(
        crm.broker_plans.len() >= 20,
        "expected >= 20 CRM HTTP routes, got {}",
        crm.broker_plans.len()
    );
    assert!(
        crm.allowed_http_paths
            .contains("/demo-api/p7_list_companies")
    );
    assert!(
        crm.allowed_http_paths
            .contains("/demo-api/p7_create_company")
    );
    assert!(
        !crm.nav_routes.is_empty(),
        "CRM should emit SPA routes.json"
    );

    assert_eq!(board.broker_plans.len(), 3);
    assert!(board.allowed_http_paths.contains("/demo-api/p8_page"));
    assert!(board.allowed_http_paths.contains("/demo-api/p8_move"));
    assert!(board.allowed_http_paths.contains("/demo-api/p8_label"));

    assert_eq!(plan.broker_plans.len(), 1);
    assert!(plan.allowed_http_paths.contains("/demo-api/review_version"));
}

#[test]
fn interceptor_gates_native_fetch_strictly_behind_wasm_dispatch() {
    let code = strip_js_comments(compiler::INTERCEPTOR_JS);
    assert!(
        code.contains("WebAssembly.instantiate("),
        "interceptor must instantiate fetch_broker_wasm.wasm directly"
    );
    let calls: Vec<_> = code.match_indices("nativeFetch(").collect();
    assert_eq!(
        calls.len(),
        2,
        "expected exactly 2 nativeFetch call sites (wasm bootstrap + guarded dispatch), found {}",
        calls.len()
    );
    let dispatch_guard = code
        .find("issueRes.observation.tag !== 'Dispatch'")
        .expect("missing Dispatch observation gate");
    assert!(
        calls[1].0 > dispatch_guard,
        "runtime nativeFetch must occur strictly after WASM Observation::Dispatch gate"
    );
    assert!(
        !compiler::HUD_CSS.contains("data-selected"),
        "UIX-1 host HUD stylesheet must never reference data-selected"
    );
}

#[test]
fn showcase_server_serves_apps_and_blocks_unauthorized_routes() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let apps = compiler::compile_all_apps(&repo_root).unwrap();
    let fake_wasm = vec![0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00];
    let router = server::ShowcaseRouter::new(apps, fake_wasm.clone());

    let send = |raw: &str| -> (String, Vec<u8>) {
        let resp = router.handle_raw(raw.as_bytes()).unwrap();
        let split = resp.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        (
            String::from_utf8_lossy(&resp[..split]).into_owned(),
            resp[split + 4..].to_vec(),
        )
    };

    let (h_wasm, b_wasm) = send("GET /fetch_broker_wasm.wasm HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
    assert!(h_wasm.starts_with("HTTP/1.1 200 OK"));
    assert!(h_wasm.contains("Content-Type: application/wasm"));
    assert_eq!(b_wasm, fake_wasm);

    for path in [
        "/apps/crm/",
        "/apps/crm/companies",
        "/apps/crm-board/",
        "/apps/plan-review/",
    ] {
        let (h, b) = send(&format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"));
        assert!(h.starts_with("HTTP/1.1 200 OK"), "{path} -> {h}");
        let html = String::from_utf8_lossy(&b);
        assert!(html.contains("/wasm-broker-interceptor.js"));
    }

    // Real fixture endpoint responds with seeded data.
    let body = br#"{"stage":"new","name":null,"cursor":null,"page_size":2,"sort":"name_asc"}"#;
    let (h_api, b_api) = send(&format!(
        "POST /demo-api/p8_page HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
        body.len(),
        std::str::from_utf8(body).unwrap()
    ));
    assert!(h_api.starts_with("HTTP/1.1 200 OK"), "{h_api}");
    let parsed: Value = serde_json::from_slice(&b_api).unwrap();
    assert!(parsed["items"].as_array().is_some_and(|a| !a.is_empty()));
    assert!(router.unauthorized_requests().is_empty());

    // Direct unauthorized probe is recorded and rejected with 403.
    let (h_bad, _) = send("GET /admin/secret HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
    assert!(h_bad.starts_with("HTTP/1.1 403 Forbidden"));
    assert_eq!(router.unauthorized_requests().len(), 1);
}

#[test]
#[ignore = "requires real Chromium and built fetch_broker_wasm.wasm; run explicitly"]
fn real_chromium_all_three_wodget_apps_mediated_by_wasm_broker() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let (wasm_bytes, wasm_path) = compiler::load_wasm_bytes(&repo_root).expect(
        "build crates/fetch-broker-wasm or set WODGET_BROKER_WASM before running browser test",
    );
    let wasm_size = wasm_bytes.len();
    let apps = compiler::compile_all_apps(&repo_root).expect("compile all 3 real Wodget apps");

    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
    let srv = server::ShowcaseServer::start(addr, apps, wasm_bytes).unwrap();
    let origin = srv.origin();
    let screenshot_dir = env::var_os("WODGET_APPS_SCREENSHOT_DIR").map(PathBuf::from);

    let browser_bin = find_browser();
    let run_id = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let work_dir = env::temp_dir().join(format!("wodget-wasm-apps-{run_id}"));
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

        println!("=== REAL WODGET APPS + WASM BROKER CHROMIUM VERIFICATION ===");
        println!(
            "wasm_artifact={} ({} bytes)",
            wasm_path.display(),
            wasm_size
        );

        // =====================================================================
        // APP 1: CRM Workspace (/apps/crm/)
        // =====================================================================
        srv.clear_recorded_requests();
        cdp.console_errors.clear();
        cdp.call(
            "Page.navigate",
            json!({ "url": format!("{origin}/apps/crm/") }),
        )?;
        wait_for_app_ready(&mut cdp, "crm", "document.body.innerText.includes('Aster')")?;

        // Open "New company" dialog, type into draft inputs (pure UI -> 0 WASM calls!),
        // then submit a real mutation (`p7_create_company`) through `fetch_broker_wasm.wasm`.
        cdp.eval_json(
            r#"(() => {
              const btn = document.querySelector('#app button.new');
              if (!btn) throw new Error('missing button.new in CRM');
              btn.click();
              return true;
            })()"#,
        )?;
        wait_until(
            &mut cdp,
            "Boolean(document.querySelector('#app form.record-form input.edit-name')) && window.__WODGET_WASM_BROKER__.getStats().inFlightCount === 0",
            "CRM new company form did not open or requests still in flight",
        )?;

        let crm_before_ui = cdp.eval_json("window.__WODGET_WASM_BROKER__.getStats()")?;
        let crm_steps_before_typing = crm_before_ui["wasmStepCount"].as_u64().unwrap();
        let crm_ui_before_typing = crm_before_ui["uiEventsCount"].as_u64().unwrap();

        // Focus company name input and type a new company name via real Chromium key events.
        cdp.eval_json(
            r#"(() => {
              const input = document.querySelector('#app form.record-form input.edit-name');
              if (!input) throw new Error('missing CRM input.edit-name');
              input.focus();
              return true;
            })()"#,
        )?;
        for ch in "Helios Labs".chars() {
            cdp.dispatch_char(ch)?;
        }
        cdp.eval_json(
            r#"(() => {
              const dom = document.querySelector('#app form.record-form input.edit-domain_name');
              if (dom) dom.focus();
              return true;
            })()"#,
        )?;
        for ch in "helios.example".chars() {
            cdp.dispatch_char(ch)?;
        }
        let crm_after_typing = cdp.eval_json("window.__WODGET_WASM_BROKER__.getStats()")?;
        assert_eq!(
            crm_after_typing["wasmStepCount"].as_u64().unwrap(),
            crm_steps_before_typing,
            "CRM typing in form must trigger 0 WASM calls"
        );
        assert!(
            crm_after_typing["uiEventsCount"].as_u64().unwrap() > crm_ui_before_typing,
            "CRM UI event counter should increment during typing"
        );

        // Save new company -> real mutation `POST /demo-api/p7_create_company` through WASM broker.
        let crm_dispatches_before_save = crm_after_typing["wasmDispatches"].as_u64().unwrap();
        cdp.eval_json(
            r#"(() => {
              const save = document.querySelector('#app form.record-form button.save');
              if (!save || save.disabled) throw new Error('missing enabled form.record-form button.save in CRM');
              save.click();
              return true;
            })()"#,
        )?;
        wait_until(
            &mut cdp,
            &format!(
                "window.__WODGET_WASM_BROKER__.getStats().wasmDispatches > {crm_dispatches_before_save} && window.__WODGET_WASM_BROKER__.getStats().inFlightCount === 0 && document.body.innerText.includes('Helios Labs')"
            ),
            "CRM mutation did not persist Helios Labs through WASM broker",
        )?;

        // Close the record dialog if open so the screenshot shows the full CRM table with Helios Labs!
        cdp.eval_json(
            r#"(() => {
              const close = document.querySelector('#app dialog.record-dialog[open] button.close');
              if (close) close.click();
              return true;
            })()"#,
        )?;
        wait_until(
            &mut cdp,
            "!document.querySelector('#app dialog.record-dialog[open]') && window.__WODGET_WASM_BROKER__.getStats().inFlightCount === 0 && document.body.innerText.includes('Helios Labs') && document.body.innerText.includes('Aster')",
            "CRM companies list missing Helios Labs",
        )?;

        // Run live Unauthorized + Replay attack proofs against `fetch_broker_wasm.wasm`.
        let crm_unauth = cdp
            .eval_promise("window.__WODGET_WASM_BROKER__.testUnauthorizedFetch('/admin/secret')")?;
        assert_eq!(
            crm_unauth["denied"], true,
            "CRM unauthorized fetch must be Denied: {crm_unauth}"
        );
        let crm_replay = cdp.eval_promise("window.__WODGET_WASM_BROKER__.testReplayAttack()")?;
        assert_eq!(
            crm_replay["denied"], true,
            "CRM replay attack must be Denied: {crm_replay}"
        );

        let crm_stats = cdp.eval_json("window.__WODGET_WASM_BROKER__.getStats()")?;
        let crm_server_reqs = srv.recorded_requests();
        let crm_unauth_hits = srv.unauthorized_requests();
        assert_eq!(crm_stats["wasmCallsDuringUi"], 0);
        assert!(crm_stats["wasmDispatches"].as_u64().unwrap() >= 3);
        assert!(crm_stats["blockedAttacks"].as_u64().unwrap() >= 2);
        assert!(
            crm_server_reqs
                .iter()
                .any(|r| r.path == "/demo-api/p7_create_company" && r.status == 200),
            "expected real p7_create_company mutation on server"
        );
        assert!(
            crm_unauth_hits.is_empty(),
            "ZERO unauthorized HTTP requests allowed on server for CRM: {crm_unauth_hits:#?}"
        );
        assert!(
            cdp.console_errors.is_empty(),
            "CRM console errors: {:?}",
            cdp.console_errors
        );
        if let Some(dir) = &screenshot_dir {
            save_screenshot(&mut cdp, &dir.join("crm.png"))?;
        }
        println!(
            "APP crm: routes={} actors={} dispatches={} avg_step_us={} ui_events_0_wasm={} blocked_attacks={} server_hits={} unauth_server_hits=0",
            crm_stats["routeCount"],
            crm_stats["actorCount"],
            crm_stats["wasmDispatches"],
            crm_stats["avgStepUs"],
            crm_stats["uiEventsCount"],
            crm_stats["blockedAttacks"],
            crm_server_reqs.len()
        );

        // =====================================================================
        // APP 2: CRM Pipeline Board (/apps/crm-board/)
        // =====================================================================
        cdp.call("Page.navigate", json!({ "url": "about:blank" }))?;
        thread::sleep(Duration::from_millis(80));
        srv.clear_recorded_requests();
        cdp.console_errors.clear();
        cdp.call(
            "Page.navigate",
            json!({ "url": format!("{origin}/apps/crm-board/") }),
        )?;
        wait_for_app_ready(
            &mut cdp,
            "crm-board",
            "document.querySelectorAll('#app .column').length === 6 && document.querySelectorAll('#app .card').length >= 6 && !document.querySelector('#app .handle')?.disabled",
        )?;

        // Pure UI interaction: pick up first card via keyboard drag (Space + ArrowDown),
        // verifying 0 WASM calls during drag pickup & target selection!
        let board_before_ui = cdp.eval_json("window.__WODGET_WASM_BROKER__.getStats()")?;
        let board_steps_before_drag = board_before_ui["wasmStepCount"].as_u64().unwrap();
        let board_ui_before_drag = board_before_ui["uiEventsCount"].as_u64().unwrap();

        cdp.eval_json(
            r#"(() => {
              const handle = document.querySelector('#app .column .handle:not([disabled])');
              if (!handle) throw new Error('missing enabled drag handle in CRM Board');
              handle.focus();
              return handle.getAttribute('aria-label');
            })()"#,
        )?;
        cdp.dispatch_special_key(" ", "Space", 32, 0)?;
        cdp.dispatch_special_key("ArrowDown", "ArrowDown", 40, 0)?;

        let board_mid_drag = cdp.eval_json("window.__WODGET_WASM_BROKER__.getStats()")?;
        assert_eq!(
            board_mid_drag["wasmStepCount"].as_u64().unwrap(),
            board_steps_before_drag,
            "CRM Board keyboard drag pickup/navigation must trigger 0 WASM calls"
        );
        assert!(
            board_mid_drag["uiEventsCount"].as_u64().unwrap() > board_ui_before_drag,
            "CRM Board UI events should increment during keyboard drag"
        );

        // Drop card onto next column (Enter) -> real mutation `POST /demo-api/p8_move` through WASM!
        let board_dispatches_before_drop = board_mid_drag["wasmDispatches"].as_u64().unwrap();
        cdp.dispatch_special_key("Enter", "Enter", 13, 0)?;
        wait_until(
            &mut cdp,
            &format!(
                "window.__WODGET_WASM_BROKER__.getStats().wasmDispatches > {board_dispatches_before_drop} && window.__WODGET_WASM_BROKER__.getStats().inFlightCount === 0 && document.querySelector('#app .notice')?.textContent.includes('Stage saved') && !document.querySelector('#app .handle')?.disabled && document.getAnimations().length === 0"
            ),
            "CRM Board stage move mutation did not complete through WASM broker",
        )?;

        let board_unauth = cdp
            .eval_promise("window.__WODGET_WASM_BROKER__.testUnauthorizedFetch('/admin/secret')")?;
        assert_eq!(board_unauth["denied"], true);
        let board_replay = cdp.eval_promise("window.__WODGET_WASM_BROKER__.testReplayAttack()")?;
        assert_eq!(board_replay["denied"], true);

        let board_stats = cdp.eval_json("window.__WODGET_WASM_BROKER__.getStats()")?;
        let board_server_reqs = srv.recorded_requests();
        let board_unauth_hits = srv.unauthorized_requests();
        assert_eq!(board_stats["wasmCallsDuringUi"], 0);
        assert!(board_stats["wasmDispatches"].as_u64().unwrap() >= 8);
        assert!(board_stats["blockedAttacks"].as_u64().unwrap() >= 2);
        assert!(
            board_server_reqs
                .iter()
                .any(|r| r.path == "/demo-api/p8_move" && r.status == 200),
            "expected real p8_move mutation on server"
        );
        assert!(
            board_unauth_hits.is_empty(),
            "ZERO unauthorized HTTP requests allowed on server for CRM Board: {board_unauth_hits:#?}"
        );
        assert!(
            cdp.console_errors.is_empty(),
            "CRM Board console errors: {:?}",
            cdp.console_errors
        );
        if let Some(dir) = &screenshot_dir {
            save_screenshot(&mut cdp, &dir.join("crm-board.png"))?;
        }
        println!(
            "APP crm-board: routes={} actors={} dispatches={} avg_step_us={} ui_events_0_wasm={} blocked_attacks={} server_hits={} unauth_server_hits=0",
            board_stats["routeCount"],
            board_stats["actorCount"],
            board_stats["wasmDispatches"],
            board_stats["avgStepUs"],
            board_stats["uiEventsCount"],
            board_stats["blockedAttacks"],
            board_server_reqs.len()
        );

        // =====================================================================
        // APP 3: Plan Review — UIX-1 (/apps/plan-review/)
        // =====================================================================
        cdp.call("Page.navigate", json!({ "url": "about:blank" }))?;
        thread::sleep(Duration::from_millis(80));
        srv.clear_recorded_requests();
        cdp.console_errors.clear();
        cdp.call(
            "Page.navigate",
            json!({ "url": format!("{origin}/apps/plan-review/") }),
        )?;
        wait_for_app_ready(
            &mut cdp,
            "plan-review",
            "document.body.innerText.includes('Release plan') && document.body.innerText.includes('Define the requirements')",
        )?;

        // Real version-switch query (`POST /demo-api/review_version` v2) via WASM broker.
        let pr_dispatches_v1 = cdp
            .eval_json("window.__WODGET_WASM_BROKER__.getStats().wasmDispatches")?
            .as_u64()
            .unwrap();
        cdp.eval_json(
            "(() => { document.querySelector('#app button.version-two').click(); return true; })()",
        )?;
        wait_until(
            &mut cdp,
            &format!(
                "window.__WODGET_WASM_BROKER__.getStats().wasmDispatches > {pr_dispatches_v1} && document.body.innerText.includes('validation checklist')"
            ),
            "Plan Review failed to load Version 2 via WASM broker",
        )?;

        // Pure UI interactions (0 WASM calls):
        // Toggle Compare versions, type an overall review comment via real Chromium keys,
        // submit the comment, and click Approve!
        let pr_before_ui = cdp.eval_json("window.__WODGET_WASM_BROKER__.getStats()")?;
        let pr_steps_before_ui = pr_before_ui["wasmStepCount"].as_u64().unwrap();
        let pr_ui_before_ui = pr_before_ui["uiEventsCount"].as_u64().unwrap();

        cdp.eval_json(
            r#"(() => {
              document.querySelector('#app button.compare').click();
              document.querySelector('#app button.overall').click();
              const ta = document.querySelector('#app .review-comments textarea');
              if (!ta) throw new Error('missing Plan Review comment textarea');
              ta.focus();
              return true;
            })()"#,
        )?;
        for ch in "Checklist verified for release.".chars() {
            cdp.dispatch_char(ch)?;
        }
        cdp.eval_json(
            r#"(() => {
              const submit = Array.from(document.querySelectorAll('#app .review-comments button')).find(b => /add|submit|save|post|comment/i.test(b.textContent || '') && !b.classList.contains('overall') && !b.classList.contains('discard') && !b.disabled);
              if (!submit) throw new Error('missing enabled comment submit button');
              submit.click();
              return true;
            })()"#,
        )?;
        wait_until(
            &mut cdp,
            "document.body.innerText.includes('Checklist verified for release.')",
            "Plan Review comment did not render",
        )?;
        cdp.eval_json(
            "(() => { const btn = document.querySelector('#app button.approve'); btn.click(); btn.blur(); return true; })()",
        )?;
        wait_until(
            &mut cdp,
            "document.querySelector('#app output.decision')?.textContent.includes('approved')",
            "Plan Review approval decision did not update",
        )?;

        let pr_after_ui = cdp.eval_json("window.__WODGET_WASM_BROKER__.getStats()")?;
        assert_eq!(
            pr_after_ui["wasmStepCount"].as_u64().unwrap(),
            pr_steps_before_ui,
            "Plan Review compare + typing + comment submit + approve must trigger 0 WASM calls"
        );
        assert!(
            pr_after_ui["uiEventsCount"].as_u64().unwrap() > pr_ui_before_ui,
            "Plan Review UI events should increment"
        );

        // Test unauthorized endpoint, cross-app least-privilege attack (`/demo-api/p8_move`), and replay!
        let pr_unauth1 = cdp
            .eval_promise("window.__WODGET_WASM_BROKER__.testUnauthorizedFetch('/admin/secret')")?;
        assert_eq!(pr_unauth1["denied"], true);
        let pr_unauth2 = cdp.eval_promise(
            "window.__WODGET_WASM_BROKER__.testUnauthorizedFetch('/demo-api/p8_move')",
        )?;
        assert_eq!(
            pr_unauth2["denied"], true,
            "Plan Review must deny CRM Board endpoint /demo-api/p8_move via WASM policy"
        );
        let pr_replay = cdp.eval_promise("window.__WODGET_WASM_BROKER__.testReplayAttack()")?;
        assert_eq!(pr_replay["denied"], true);

        let pr_stats = cdp.eval_json("window.__WODGET_WASM_BROKER__.getStats()")?;
        let pr_server_reqs = srv.recorded_requests();
        let pr_unauth_hits = srv.unauthorized_requests();
        assert_eq!(pr_stats["wasmCallsDuringUi"], 0);
        assert!(pr_stats["wasmDispatches"].as_u64().unwrap() >= 2);
        assert!(pr_stats["blockedAttacks"].as_u64().unwrap() >= 3);
        assert!(
            pr_server_reqs
                .iter()
                .all(|r| r.path == "/demo-api/review_version" && r.status == 200),
            "Plan Review server traffic must ONLY contain /demo-api/review_version: {pr_server_reqs:#?}"
        );
        assert!(
            pr_unauth_hits.is_empty(),
            "ZERO unauthorized HTTP requests allowed on server for Plan Review"
        );
        assert!(
            cdp.console_errors.is_empty(),
            "Plan Review console errors: {:?}",
            cdp.console_errors
        );
        if let Some(dir) = &screenshot_dir {
            save_screenshot(&mut cdp, &dir.join("plan-review.png"))?;
        }
        println!(
            "APP plan-review: routes={} actors={} dispatches={} avg_step_us={} ui_events_0_wasm={} blocked_attacks={} server_hits={} unauth_server_hits=0",
            pr_stats["routeCount"],
            pr_stats["actorCount"],
            pr_stats["wasmDispatches"],
            pr_stats["avgStepUs"],
            pr_stats["uiEventsCount"],
            pr_stats["blockedAttacks"],
            pr_server_reqs.len()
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
            "real Chromium WASM broker apps showcase verification failed: {err}\n--- browser.stderr.log ---\n{stderr_log}"
        );
    }
}

fn wait_for_app_ready(
    cdp: &mut CdpClient,
    app_id: &str,
    domain_check_js: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let probe = cdp.eval_json(&format!(
            r#"(() => {{
              const ready = document.documentElement.dataset.ready || '';
              const broker = window.__WODGET_WASM_BROKER__?.getStats() || null;
              const domainOk = (() => {{ try {{ return Boolean({domain_check_js}); }} catch {{ return false; }} }})();
              return {{ ready, brokerReady: Boolean(broker?.ready), inFlight: broker?.inFlightCount ?? 1, brokerErr: broker?.error || null, domainOk }};
            }})()"#
        ))?;
        if let Some(err) = probe["brokerErr"].as_str() {
            return Err(format!("{app_id}: WASM broker error: {err}").into());
        }
        if probe["ready"] == "false" {
            let status = cdp.eval_json("document.body.innerText.slice(0, 400)")?;
            return Err(format!("{app_id}: Wodget startup rejected: {status}").into());
        }
        if probe["ready"] == "true"
            && probe["brokerReady"] == true
            && probe["inFlight"] == 0
            && probe["domainOk"] == true
        {
            return Ok(());
        }
        if Instant::now() > deadline {
            let body = cdp.eval_json("document.body.innerText.slice(0, 500)")?;
            return Err(format!(
                "{app_id}: timed out waiting for ready+domain data (probe={probe}, body={body})"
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
