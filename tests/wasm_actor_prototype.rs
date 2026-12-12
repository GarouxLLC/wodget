//! Unit + real headless Chromium CDP integration tests for the Two-WASM-Module
//! Actor Showcase (`actor_wasm_runtime.wasm` + Verus-verified `O(1)` `fetch_broker_wasm.wasm`
//! + ultra-thin `dom-shell.js` with ZERO compiled actor JS and ZERO `ses.js`).
//!
//! Deterministic unit checks:
//!   cargo test --locked --test wasm_actor_prototype
//!
//! Full real-Chromium CDP + loopback server + both `.wasm` modules check:
//!   cargo test --locked --test wasm_actor_prototype -- --ignored --nocapture

#[path = "../examples/wasm-actor-prototype/compiler.rs"]
mod compiler;
#[path = "../examples/wasm-actor-prototype/ir_encoder.rs"]
mod ir_encoder;
#[path = "../examples/wasm-actor-prototype/server.rs"]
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
fn real_wodget_apps_compile_to_wir_binary_ir_with_zero_actor_js() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let apps =
        compiler::compile_all_wasm_apps(&repo_root).expect("all real Wodget apps must compile");
    assert_eq!(apps.len(), 3);

    for app in &apps {
        assert!(
            app.app_wir.len() > 32,
            "{}: encoded .wir too small ({} bytes)",
            app.spec.id,
            app.app_wir.len()
        );
        assert_eq!(
            &app.app_wir[..4],
            ir_encoder::WIR_MAGIC,
            "{}: bad WIR1 magic",
            app.spec.id
        );
        let version = u32::from_le_bytes(app.app_wir[4..8].try_into().unwrap());
        assert_eq!(version, ir_encoder::WIR_VERSION);

        let html = String::from_utf8_lossy(&app.index_html);
        assert!(html.contains("/dom-shell.js"));
        assert!(
            !html.contains("app.js"),
            "{}: must not load app.js",
            app.spec.id
        );
        assert!(
            !html.contains("ses.js"),
            "{}: must not load ses.js",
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

    let board = apps.iter().find(|a| a.spec.id == "crm-board").unwrap();
    let p5 = apps.iter().find(|a| a.spec.id == "p5-company").unwrap();
    let ui = apps.iter().find(|a| a.spec.id == "ui-controls").unwrap();

    assert_eq!(board.broker_plans.len(), 3);
    assert!(board.allowed_http_paths.contains("/demo-api/p8_page"));
    assert!(board.allowed_http_paths.contains("/demo-api/p8_move"));
    assert!(board.allowed_http_paths.contains("/demo-api/p8_label"));

    assert_eq!(p5.broker_plans.len(), 7);
    assert!(p5.allowed_http_paths.contains("/demo-api/p5_companies"));
    assert!(p5.allowed_http_paths.contains("/demo-api/p5_stages"));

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
        total_lines <= 360 && non_empty_lines <= 350,
        "dom-shell.js must stay ultra-thin (total={total_lines}, non_empty={non_empty_lines})"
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
fn showcase_router_serves_only_wasm_and_shell_and_blocks_app_js_and_unauthorized() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let apps = compiler::compile_all_wasm_apps(&repo_root).unwrap();
    let fake_actor_wasm = vec![0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x01];
    let fake_broker_wasm = vec![0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x02];
    let router =
        server::ActorShowcaseRouter::new(apps, fake_actor_wasm.clone(), fake_broker_wasm.clone());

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

    for path in [
        "/apps/crm-board/",
        "/apps/crm-board/app.wir",
        "/apps/crm-board/config.json",
        "/apps/p5-company/",
        "/apps/p5-company/app.wir",
        "/apps/ui-controls/",
        "/apps/ui-controls/app.wir",
    ] {
        let (h, _) = send(&format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"));
        assert!(h.starts_with("HTTP/1.1 200 OK"), "{path} -> {h}");
    }

    // Real Fixture endpoints work.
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

    // app.js, ses.js, and /admin/secret must NEVER be served.
    for blocked in [
        "/apps/crm-board/app.js",
        "/apps/crm-board/ses.js",
        "/admin/secret",
    ] {
        let (h, _) = send(&format!(
            "GET {blocked} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"
        ));
        assert!(h.starts_with("HTTP/1.1 403 Forbidden"), "{blocked} -> {h}");
    }
    assert_eq!(router.unauthorized_requests().len(), 3);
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
    let broker_wasm_size = broker_wasm.len();

    let apps = compiler::compile_all_wasm_apps(&repo_root).expect("compile all real Wodget apps");
    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
    let srv = server::ActorShowcaseServer::start(addr, apps, actor_wasm, broker_wasm).unwrap();
    let origin = srv.origin();
    let screenshot_dir = env::var_os("WODGET_ACTOR_SCREENSHOT_DIR").map(PathBuf::from);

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

        println!("=== TWO-WASM-MODULE ACTOR SHOWCASE CHROMIUM VERIFICATION ===");
        println!(
            "actor_wasm={} ({} bytes) broker_wasm={} ({} bytes) dom_shell_js={} bytes ({} lines)",
            actor_wasm_path.display(),
            actor_wasm_size,
            broker_wasm_path.display(),
            broker_wasm_size,
            compiler::DOM_SHELL_JS.len(),
            compiler::DOM_SHELL_JS.lines().count()
        );

        // =====================================================================
        // APP 1: CRM Pipeline Board (/apps/crm-board/)
        // =====================================================================
        srv.clear_recorded_requests();
        cdp.console_errors.clear();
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

        // Real search filter on `.search` (note crm-board disables `.search` while
        // `busy`, so wait for the query batch to settle after typing).
        cdp.eval_json(
            r#"(() => {
              const inp = document.querySelector('#app input.search');
              if (!inp) throw new Error('missing CRM Board search input');
              inp.focus();
              return true;
            })()"#,
        )?;
        cdp.dispatch_char('A')?;
        wait_until(
            &mut cdp,
            "window.__WODGET_ACTOR_SHELL__.getStats().inFlight === 0 && !document.querySelector('#app input.search').disabled && document.querySelector('#app input.search').value === 'A'",
            "CRM Board search 'A' did not settle",
        )?;
        // Clear search so all 6 columns & cards reload cleanly before drag-drop mutation.
        cdp.eval_json(
            r#"(() => {
              const inp = document.querySelector('#app input.search');
              inp.focus();
              inp.select();
              return true;
            })()"#,
        )?;
        cdp.dispatch_special_key("Backspace", "Backspace", 8, 0)?;
        wait_until(
            &mut cdp,
            "window.__WODGET_ACTOR_SHELL__.getStats().inFlight === 0 && document.querySelectorAll('#app .card').length >= 6 && !document.querySelector('#app .handle')?.disabled",
            "CRM Board cards did not reload after clearing search",
        )?;

        // Real keyboard drag & drop -> real `POST /demo-api/p8_move` mutation via BOTH WASM modules!
        let dispatches_before_move = cdp
            .eval_json("window.__WODGET_ACTOR_SHELL__.getStats().dispatches")?
            .as_u64()
            .unwrap();
        let prevents_before_drag = cdp
            .eval_json("window.__WODGET_ACTOR_SHELL__.getStats().syncPreventCount")?
            .as_u64()
            .unwrap();
        cdp.eval_json(
            r#"(() => {
              const h = document.querySelector('#app .column .handle:not([disabled])');
              if (!h) throw new Error('missing enabled drag handle');
              h.focus();
              return true;
            })()"#,
        )?;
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
        let prevents_after_drag = cdp
            .eval_json("window.__WODGET_ACTOR_SHELL__.getStats().syncPreventCount")?
            .as_u64()
            .unwrap();
        assert!(
            prevents_after_drag >= prevents_before_drag + 3,
            "synchronous preventDefault must fire during Space/ArrowDown/Enter drag"
        );

        // Adversarial attack tests: Unauthorized, Replay, Ambient, and direct globalThis.fetch!
        let unauth = cdp
            .eval_promise("window.__WODGET_ACTOR_SHELL__.testUnauthorizedFetch('/admin/secret')")?;
        assert_eq!(unauth["denied"], true);
        let replay = cdp.eval_promise("window.__WODGET_ACTOR_SHELL__.testReplayAttack()")?;
        assert_eq!(replay["denied"], true);
        let ambient = cdp.eval_promise("window.__WODGET_ACTOR_SHELL__.testAmbientAttack()")?;
        assert_eq!(ambient["denied"], true);
        let direct_blocked = cdp.eval_promise(
            "globalThis.fetch('/admin/secret').then(() => false).catch(() => true)",
        )?;
        assert_eq!(direct_blocked, true);

        let board_stats = cdp.eval_json("window.__WODGET_ACTOR_SHELL__.getStats()")?;
        let board_reqs = srv.recorded_requests();
        assert!(
            board_reqs
                .iter()
                .any(|r| r.path == "/demo-api/p8_move" && r.status == 200),
            "expected real p8_move mutation hitting Fixture server"
        );
        assert!(
            srv.unauthorized_requests().is_empty(),
            "ZERO unauthorized HTTP hits allowed on server: {:#?}",
            srv.unauthorized_requests()
        );
        assert!(
            cdp.console_errors.is_empty(),
            "crm-board console errors: {:?}",
            cdp.console_errors
        );
        if let Some(dir) = &screenshot_dir {
            save_screenshot(&mut cdp, &dir.join("crm-board-wasm-actor.png"))?;
        }
        println!(
            "APP crm-board: wir={}B actor_js=0B ses=0B saved={}B nodes={} patches={} avg_patch_us={} avg_broker_us={} dispatches={} blocked={} unauth_hits=0",
            board_stats["wirBytes"],
            board_stats["baselineAppJsBytes"].as_u64().unwrap()
                + board_stats["baselineSesJsBytes"].as_u64().unwrap(),
            board_stats["vdomNodesLive"],
            board_stats["patchTotal"],
            board_stats["avgPatchUs"],
            board_stats["avgBrokerUs"],
            board_stats["dispatches"],
            board_stats["blockedAttacks"],
        );

        // =====================================================================
        // APP 2: CRM Query Resources (/apps/p5-company/)
        // =====================================================================
        cdp.call("Page.navigate", json!({ "url": "about:blank" }))?;
        thread::sleep(Duration::from_millis(80));
        srv.clear_recorded_requests();
        cdp.console_errors.clear();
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

        // Click Beacon Works to trigger dependent company/notes/tasks queries through WASM broker!
        let p5_disp_before = cdp
            .eval_json("window.__WODGET_ACTOR_SHELL__.getStats().dispatches")?
            .as_u64()
            .unwrap();
        cdp.eval_json(
            r#"(() => {
              const btn = document.querySelector('#app button.choose-beacon');
              if (!btn) throw new Error('missing button.choose-beacon');
              btn.click();
              return true;
            })()"#,
        )?;
        wait_until(
            &mut cdp,
            &format!(
                "window.__WODGET_ACTOR_SHELL__.getStats().dispatches > {p5_disp_before} && window.__WODGET_ACTOR_SHELL__.getStats().inFlight === 0 && document.body.innerText.includes('Selected company: Beacon Works')"
            ),
            "p5-company did not switch selected company to Beacon Works",
        )?;

        // Adversarial checks (including cross-app least-privilege `/demo-api/p8_move`!)
        let p5_unauth = cdp
            .eval_promise("window.__WODGET_ACTOR_SHELL__.testUnauthorizedFetch('/admin/secret')")?;
        assert_eq!(p5_unauth["denied"], true);
        let p5_cross = cdp.eval_promise(
            "window.__WODGET_ACTOR_SHELL__.testUnauthorizedFetch('/demo-api/p8_move')",
        )?;
        assert_eq!(p5_cross["denied"], true);
        let p5_replay = cdp.eval_promise("window.__WODGET_ACTOR_SHELL__.testReplayAttack()")?;
        assert_eq!(p5_replay["denied"], true);

        let p5_stats = cdp.eval_json("window.__WODGET_ACTOR_SHELL__.getStats()")?;
        assert!(
            srv.unauthorized_requests().is_empty(),
            "ZERO unauthorized HTTP hits allowed on p5-company: {:#?}",
            srv.unauthorized_requests()
        );
        assert!(
            cdp.console_errors.is_empty(),
            "p5-company console errors: {:?}",
            cdp.console_errors
        );
        if let Some(dir) = &screenshot_dir {
            save_screenshot(&mut cdp, &dir.join("p5-company-wasm-actor.png"))?;
        }
        println!(
            "APP p5-company: wir={}B actor_js=0B ses=0B saved={}B nodes={} patches={} avg_patch_us={} avg_broker_us={} dispatches={} blocked={} unauth_hits=0",
            p5_stats["wirBytes"],
            p5_stats["baselineAppJsBytes"].as_u64().unwrap()
                + p5_stats["baselineSesJsBytes"].as_u64().unwrap(),
            p5_stats["vdomNodesLive"],
            p5_stats["patchTotal"],
            p5_stats["avgPatchUs"],
            p5_stats["avgBrokerUs"],
            p5_stats["dispatches"],
            p5_stats["blockedAttacks"],
        );

        // =====================================================================
        // APP 3: UI Controls — UIX-1 Components (/apps/ui-controls/)
        // =====================================================================
        cdp.call("Page.navigate", json!({ "url": "about:blank" }))?;
        thread::sleep(Duration::from_millis(80));
        srv.clear_recorded_requests();
        cdp.console_errors.clear();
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

        // Controlled input mid-string caret check inside imported FormField component!
        let ui_writes_before = cdp
            .eval_json("window.__WODGET_ACTOR_SHELL__.getStats().controlledInputWrites")?
            .as_u64()
            .unwrap();
        cdp.eval_json(
            r#"(() => {
              const inp = document.querySelector('#app .unstyled input');
              if (!inp) throw new Error('missing FormField input');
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
        // 0 writes to focused `.unstyled input` (preserving caret 4:4), +2 synced writes to `.theme-paper input` sharing `first_value`.
        assert_eq!(
            ui_caret["writes"].as_u64().unwrap(),
            ui_writes_before + 2,
            "focused FormField must NOT clobber el.value; only mirrored FormField updates (+2)"
        );
        assert!(
            ui_caret["counts"]
                .as_str()
                .is_some_and(|c| c.contains("Edits: 2")),
            "expected Edits: 2, got {}",
            ui_caret["counts"]
        );

        // Toggle validation error via actor action + component prop update.
        cdp.eval_json(
            "(() => { document.querySelector('#app button.toggle-invalid').click(); return true; })()",
        )?;
        wait_until(
            &mut cdp,
            "document.body.innerText.includes('A name is required')",
            "UI Controls validation error did not render",
        )?;

        let ui_unauth = cdp
            .eval_promise("window.__WODGET_ACTOR_SHELL__.testUnauthorizedFetch('/admin/secret')")?;
        assert_eq!(ui_unauth["denied"], true);
        let ui_ambient = cdp.eval_promise("window.__WODGET_ACTOR_SHELL__.testAmbientAttack()")?;
        assert_eq!(ui_ambient["denied"], true);

        let ui_stats = cdp.eval_json("window.__WODGET_ACTOR_SHELL__.getStats()")?;
        assert!(
            srv.recorded_requests().is_empty(),
            "UI Controls has 0 declared HTTP routes and must produce 0 API hits"
        );
        assert!(
            cdp.console_errors.is_empty(),
            "ui-controls console errors: {:?}",
            cdp.console_errors
        );
        if let Some(dir) = &screenshot_dir {
            save_screenshot(&mut cdp, &dir.join("ui-controls-wasm-actor.png"))?;
        }
        println!(
            "APP ui-controls: wir={}B actor_js=0B ses=0B saved={}B nodes={} patches={} avg_patch_us={} avg_broker_us={} dispatches={} blocked={} unauth_hits=0",
            ui_stats["wirBytes"],
            ui_stats["baselineAppJsBytes"].as_u64().unwrap()
                + ui_stats["baselineSesJsBytes"].as_u64().unwrap(),
            ui_stats["vdomNodesLive"],
            ui_stats["patchTotal"],
            ui_stats["avgPatchUs"],
            ui_stats["avgBrokerUs"],
            ui_stats["dispatches"],
            ui_stats["blockedAttacks"],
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
