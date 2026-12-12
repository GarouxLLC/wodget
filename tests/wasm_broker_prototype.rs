//! Integration and real-Chromium CDP tests for the WASM Security Broker +
//! Thin Synchronous JS DOM Shell prototype.
//!
//! Default unit checks run with:
//!   cargo test --locked --test wasm_broker_prototype
//!
//! Full real-Chromium + loopback HTTP + real `fetch_broker_wasm.wasm` check:
//!   cargo test --locked --test wasm_broker_prototype -- --ignored --nocapture

#[path = "../examples/wasm-broker-prototype/assets.rs"]
mod assets;
#[path = "../examples/wasm-broker-prototype/server.rs"]
mod server;

use fetch_boundary_checked::{
    authority::{Atom, Handle, Owner},
    dispatch::{Field, FieldRule, Plan, Request},
    effect_plan::{Effect, Grant, Policy, Verdict, check_plan},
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
fn thin_js_shell_has_zero_wasm_or_fetch_coupling() {
    let code = strip_js_comments(assets::SHELL_JS);
    for forbidden in [
        "WebAssembly",
        ".wasm\"",
        ".wasm'",
        "fetch_broker_wasm",
        "broker_",
        "fetch(",
        "globalThis.fetch",
        "XMLHttpRequest",
    ] {
        assert!(
            !code.contains(forbidden),
            "thin synchronous JS DOM shell must not reference `{forbidden}`"
        );
    }
    // Confirm key synchronous UI primitives exist in the shell.
    for required in [
        "preventDefault()",
        "compositionstart",
        "compositionend",
        "showModal()",
        "showPopover",
        "setPointerCapture",
        "aria-activedescendant",
    ] {
        assert!(
            code.contains(required),
            "thin JS shell should exercise `{required}`"
        );
    }
}

#[test]
fn broker_bridge_gates_provider_fetch_strictly_behind_dispatch() {
    let code = strip_js_comments(assets::BROKER_BRIDGE_JS);
    assert!(
        code.contains("WebAssembly.instantiate("),
        "broker bridge must instantiate WASM directly without JS glue libraries"
    );
    // `nativeFetch(` may appear only twice: once to fetch `/fetch_broker_wasm.wasm`
    // at bootstrap, and once inside `executeMediatedIssue` after checking `Dispatch`.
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
        "provider nativeFetch must occur strictly after the WASM Dispatch check"
    );
}

#[test]
fn server_router_serves_assets_with_csp_and_logs_api_requests() {
    let fake_wasm = vec![0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00];
    let files = assets::build_static_files(fake_wasm.clone());
    let observed = std::sync::Mutex::new(Vec::new());

    let req_wasm = server::parse_raw_request(
        b"GET /fetch_broker_wasm.wasm HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
    )
    .unwrap();
    let wire = server::build_http_response(&req_wasm, &files, &observed);
    let split = wire.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let headers = String::from_utf8_lossy(&wire[..split]);
    assert!(headers.starts_with("HTTP/1.1 200 OK"));
    assert!(headers.contains("Content-Type: application/wasm"));
    assert!(headers.contains("Content-Security-Policy:"));
    assert_eq!(&wire[split + 4..], fake_wasm.as_slice());

    let req_shell =
        server::parse_raw_request(b"GET /shell.js HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").unwrap();
    let wire_shell = server::build_http_response(&req_shell, &files, &observed);
    assert!(wire_shell.starts_with(b"HTTP/1.1 200 OK"));
    assert!(observed.lock().unwrap().is_empty());

    let req_api = server::parse_raw_request(
        b"GET /api/records/rec-01?q=probe HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
    )
    .unwrap();
    let wire_api = server::build_http_response(&req_api, &files, &observed);
    let split_api = wire_api.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    assert!(wire_api.starts_with(b"HTTP/1.1 200 OK"));
    let parsed: Value = serde_json::from_slice(&wire_api[split_api + 4..]).unwrap();
    assert_eq!(parsed["ok"], true);
    assert_eq!(parsed["path"], "/api/records/rec-01");
    assert_eq!(parsed["query"], "q=probe");
    assert_eq!(observed.lock().unwrap().len(), 1);
}

#[test]
fn reference_oracle_matches_all_authorized_and_adversarial_scenarios() {
    let grant_query = Grant {
        actor: 1,
        capability: 10,
        binding: 100,
        export: 1000,
        plan: 0,
        kind: 0,
    };
    let grant_mutation = Grant {
        actor: 1,
        capability: 11,
        binding: 100,
        export: 1001,
        plan: 1,
        kind: 1,
    };
    let grant_wrong_actor = Grant {
        actor: 2,
        ..grant_query
    };
    let policy = Policy {
        declared: vec![grant_query, grant_mutation],
        approved: vec![grant_query, grant_mutation],
    };
    let plans = vec![
        Plan {
            origin: 1,
            method: 0,
            credentials: 0,
            request_bytes: 512,
            fields: vec![
                FieldRule {
                    name: 0,
                    channel: 0,
                    max_bytes: 16,
                    fixed: Some(b"api".to_vec()),
                },
                FieldRule {
                    name: 1,
                    channel: 0,
                    max_bytes: 16,
                    fixed: Some(b"records".to_vec()),
                },
                FieldRule {
                    name: 2,
                    channel: 0,
                    max_bytes: 32,
                    fixed: None,
                },
                FieldRule {
                    name: 3,
                    channel: 1,
                    max_bytes: 64,
                    fixed: None,
                },
                FieldRule {
                    name: 4,
                    channel: 2,
                    max_bytes: 32,
                    fixed: Some(b"query".to_vec()),
                },
            ],
        },
        Plan {
            origin: 1,
            method: 1,
            credentials: 0,
            request_bytes: 512,
            fields: vec![
                FieldRule {
                    name: 0,
                    channel: 0,
                    max_bytes: 16,
                    fixed: Some(b"api".to_vec()),
                },
                FieldRule {
                    name: 1,
                    channel: 0,
                    max_bytes: 16,
                    fixed: Some(b"records".to_vec()),
                },
                FieldRule {
                    name: 2,
                    channel: 0,
                    max_bytes: 32,
                    fixed: None,
                },
                FieldRule {
                    name: 4,
                    channel: 2,
                    max_bytes: 32,
                    fixed: Some(b"mutation".to_vec()),
                },
            ],
        },
    ];

    assert_eq!(
        check_plan(
            &policy,
            &vec![
                Effect::Pure,
                Effect::Invoke {
                    grant: grant_query,
                    declared_slot: 0,
                    approved_slot: 0,
                },
                Effect::Invoke {
                    grant: grant_mutation,
                    declared_slot: 1,
                    approved_slot: 1,
                },
            ],
            16,
        ),
        Verdict::Accepted
    );
    assert_eq!(
        check_plan(&policy, &vec![Effect::Ambient], 16),
        Verdict::Denied
    );

    let actor = Owner::Actor {
        actor: 1,
        instance: 1,
        generation: 0,
    };
    let valid_query_req =
        |id: &[u8], q: &[u8], hdr: &[u8], has_body: bool, body: Vec<u8>| Request {
            origin: 1,
            method: 0,
            credentials: 0,
            fields: vec![
                Field {
                    name: 0,
                    channel: 0,
                    value: b"api".to_vec(),
                },
                Field {
                    name: 1,
                    channel: 0,
                    value: b"records".to_vec(),
                },
                Field {
                    name: 2,
                    channel: 0,
                    value: id.to_vec(),
                },
                Field {
                    name: 3,
                    channel: 1,
                    value: q.to_vec(),
                },
                Field {
                    name: 4,
                    channel: 2,
                    value: hdr.to_vec(),
                },
            ],
            has_body,
            body,
        };

    let frames = vec![
        // 0: Enter -> slot 0
        Frame {
            caller: actor,
            command: Command::Enter,
        },
        // 1: Valid Call -> invocation 0, slot 1
        Frame {
            caller: actor,
            command: Command::Call {
                api: 0,
                grant: grant_query,
                declared_slot: 0,
                approved_slot: 0,
                arguments: vec![Atom::Data],
            },
        },
        // 2: Valid Issue -> Dispatch
        Frame {
            caller: Owner::Adapter {
                grant: grant_query,
                instance: 1,
                generation: 0,
                invocation: 0,
            },
            command: Command::Issue {
                handle: 1,
                invocation: 0,
                declared_slot: 0,
                approved_slot: 0,
                request: valid_query_req(b"rec-01", b"ok", b"query", false, vec![]),
            },
        },
        // 3: One-shot replay -> Denied
        Frame {
            caller: Owner::Adapter {
                grant: grant_query,
                instance: 1,
                generation: 0,
                invocation: 0,
            },
            command: Command::Issue {
                handle: 1,
                invocation: 0,
                declared_slot: 0,
                approved_slot: 0,
                request: valid_query_req(b"rec-01", b"replay", b"query", false, vec![]),
            },
        },
        // 4: Callable return -> Denied
        Frame {
            caller: Owner::Adapter {
                grant: grant_query,
                instance: 1,
                generation: 0,
                invocation: 0,
            },
            command: Command::Return {
                invocation: 0,
                value: vec![Atom::Callable(Handle::NativeFetch)],
            },
        },
        // 5: Wrong grant -> Denied
        Frame {
            caller: actor,
            command: Command::Call {
                api: 0,
                grant: grant_wrong_actor,
                declared_slot: 0,
                approved_slot: 0,
                arguments: vec![Atom::Data],
            },
        },
        // 6: Ambient -> Denied
        Frame {
            caller: actor,
            command: Command::Ambient,
        },
        // 7: Open invocation 1 (slot 2) for request-rule attacks
        Frame {
            caller: actor,
            command: Command::Call {
                api: 0,
                grant: grant_query,
                declared_slot: 0,
                approved_slot: 0,
                arguments: vec![Atom::Data],
            },
        },
        // 8: GET with body -> Denied
        Frame {
            caller: Owner::Adapter {
                grant: grant_query,
                instance: 1,
                generation: 0,
                invocation: 1,
            },
            command: Command::Issue {
                handle: 2,
                invocation: 1,
                declared_slot: 0,
                approved_slot: 0,
                request: valid_query_req(b"rec-01", b"ok", b"query", true, b"{}".to_vec()),
            },
        },
        // 9: Disallowed path traversal -> Denied
        Frame {
            caller: Owner::Adapter {
                grant: grant_query,
                instance: 1,
                generation: 0,
                invocation: 1,
            },
            command: Command::Issue {
                handle: 2,
                invocation: 1,
                declared_slot: 0,
                approved_slot: 0,
                request: valid_query_req(b"../admin", b"ok", b"query", false, vec![]),
            },
        },
        // 10: Disallowed header -> Denied
        Frame {
            caller: Owner::Adapter {
                grant: grant_query,
                instance: 1,
                generation: 0,
                invocation: 1,
            },
            command: Command::Issue {
                handle: 2,
                invocation: 1,
                declared_slot: 0,
                approved_slot: 0,
                request: valid_query_req(b"rec-01", b"ok", b"evil\r\nx:1", false, vec![]),
            },
        },
        // 11: Cancel invocation 1 -> Cancelled
        Frame {
            caller: Owner::Host,
            command: Command::Cancel { invocation: 1 },
        },
        // 12: Post-cancel reuse -> Denied
        Frame {
            caller: Owner::Adapter {
                grant: grant_query,
                instance: 1,
                generation: 0,
                invocation: 1,
            },
            command: Command::Issue {
                handle: 2,
                invocation: 1,
                declared_slot: 0,
                approved_slot: 0,
                request: valid_query_req(b"rec-01", b"ok", b"query", false, vec![]),
            },
        },
        // 13: Open invocation 2 (slot 3), ReplaceGeneration, then stale Issue -> Denied
        Frame {
            caller: actor,
            command: Command::Call {
                api: 0,
                grant: grant_query,
                declared_slot: 0,
                approved_slot: 0,
                arguments: vec![Atom::Data],
            },
        },
        Frame {
            caller: Owner::Host,
            command: Command::ReplaceGeneration,
        },
        Frame {
            caller: Owner::Adapter {
                grant: grant_query,
                instance: 1,
                generation: 0,
                invocation: 2,
            },
            command: Command::Issue {
                handle: 3,
                invocation: 2,
                declared_slot: 0,
                approved_slot: 0,
                request: valid_query_req(b"rec-01", b"ok", b"query", false, vec![]),
            },
        },
        // 16: Dispose, then Issue -> Denied
        Frame {
            caller: Owner::Host,
            command: Command::Dispose,
        },
        Frame {
            caller: Owner::Adapter {
                grant: grant_query,
                instance: 1,
                generation: 0,
                invocation: 2,
            },
            command: Command::Issue {
                handle: 3,
                invocation: 2,
                declared_slot: 0,
                approved_slot: 0,
                request: valid_query_req(b"rec-01", b"ok", b"query", false, vec![]),
            },
        },
    ];

    let report = execute(&policy, &plans, 1, 0, &frames, 100_000);
    assert!(report.complete);
    assert!(matches!(
        report.observations[0],
        Observation::Value { slot: 0 }
    ));
    assert!(matches!(report.observations[1], Observation::Opened { .. }));
    assert!(matches!(
        report.observations[2],
        Observation::Dispatch { .. }
    ));
    assert_eq!(report.observations[3], Observation::Denied);
    assert_eq!(report.observations[4], Observation::Denied);
    assert_eq!(report.observations[5], Observation::Denied);
    assert_eq!(report.observations[6], Observation::Denied);
    assert!(matches!(report.observations[7], Observation::Opened { .. }));
    assert_eq!(report.observations[8], Observation::Denied);
    assert_eq!(report.observations[9], Observation::Denied);
    assert_eq!(report.observations[10], Observation::Denied);
    assert_eq!(
        report.observations[11],
        Observation::Cancelled { invocation: 1 }
    );
    assert_eq!(report.observations[12], Observation::Denied);
    assert!(matches!(
        report.observations[13],
        Observation::Opened { .. }
    ));
    assert_eq!(report.observations[14], Observation::Replaced);
    assert_eq!(report.observations[15], Observation::Denied);
    assert_eq!(report.observations[16], Observation::Disposed);
    assert_eq!(report.observations[17], Observation::Denied);
}

#[test]
#[ignore = "requires real Chromium and built fetch_broker_wasm.wasm; run explicitly"]
fn real_chromium_zero_wasm_during_ui_and_zero_unauthorized_server_requests() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let (files, wasm_path) = assets::load_static_files(&repo_root).expect(
        "build crates/fetch-broker-wasm or set WODGET_BROKER_WASM before running browser test",
    );
    let wasm_size = files["fetch_broker_wasm.wasm"].len();

    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
    let srv = server::PrototypeServer::start(addr, files).unwrap();
    let url = format!("{}/", srv.origin());

    let browser_bin = find_browser();
    let run_id = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let work_dir = env::temp_dir().join(format!("wodget-wasm-proto-{run_id}"));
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
            "--window-size=1360,1080",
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
        cdp.call(
            "Emulation.setFocusEmulationEnabled",
            json!({ "enabled": true }),
        )?;
        cdp.call(
            "Emulation.setDeviceMetricsOverride",
            json!({ "width": 1360, "height": 1080, "deviceScaleFactor": 1, "mobile": false }),
        )?;
        cdp.call("Page.navigate", json!({ "url": url }))?;

        // Wait for WASM module instantiation & bootstrap.
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let ready = cdp.eval_json("document.documentElement.dataset.protoReady || ''")?;
            if ready == "true" {
                break;
            }
            if ready == "error" {
                let err =
                    cdp.eval_json("document.documentElement.dataset.protoError || 'unknown'")?;
                return Err(format!("prototype boot failed: {err}").into());
            }
            if Instant::now() > deadline {
                return Err("timed out waiting for WASM broker prototype to boot".into());
            }
            thread::sleep(Duration::from_millis(25));
        }

        // ---- Phase A: Pure-JS Synchronous UI Component Interactions ----
        // 1. Focus controlled #query-text, place caret in middle of "status" (index 3),
        //    type "xyz" via real Chromium key events, and verify caret + 0 DOM writes.
        cdp.eval_json(
            "(() => { const el = document.getElementById('query-text'); el.focus(); el.setSelectionRange(3, 3); return true; })()",
        )?;
        for ch in ['x', 'y', 'z'] {
            cdp.dispatch_char(ch)?;
        }
        let after_typing = cdp.eval_json("window.__WASM_BROKER_PROTO__.getUiSnapshot()")?;
        assert_eq!(after_typing["query"]["value"], "staxyztus");
        assert_eq!(after_typing["query"]["selectionStart"], 6);
        assert_eq!(after_typing["query"]["selectionEnd"], 6);
        assert_eq!(
            after_typing["query"]["writes"], 0,
            "controlled input must never rewrite el.value during typing (would clobber caret)"
        );

        // 2. IME composition safety + Escape synchronous preventDefault().
        cdp.eval_json(
            r#"(() => {
              const el = document.getElementById('query-text');
              el.dispatchEvent(new CompositionEvent('compositionstart', { data: '' }));
              el.value = 'staxyztus-ime';
              el.dispatchEvent(new InputEvent('input', { isComposing: true }));
              el.dispatchEvent(new CompositionEvent('compositionend', { data: '-ime' }));
              return el.value;
            })()"#,
        )?;
        cdp.dispatch_special_key("Escape", "Escape", 27, 0)?;
        let after_escape = cdp.eval_json("window.__WASM_BROKER_PROTO__.getUiSnapshot()")?;
        assert_eq!(after_escape["query"]["value"], "");
        assert!(after_escape["preventDefaultCalls"].as_u64().unwrap() >= 1);

        // 3. Keyboard-navigable Tabs (ArrowRight with preventDefault) -> Listbox & Reorder.
        cdp.eval_json("(() => { document.getElementById('tab-form').focus(); return true; })()")?;
        cdp.dispatch_special_key("ArrowRight", "ArrowRight", 39, 0)?;
        // Navigate Listbox via keyboard (ArrowDown -> Enter selects rec-02).
        cdp.eval_json(
            "(() => { document.getElementById('record-listbox').focus(); return true; })()",
        )?;
        cdp.dispatch_special_key("ArrowDown", "ArrowDown", 40, 0)?;
        cdp.dispatch_special_key("Enter", "Enter", 13, 0)?;

        // Reorder Board via Alt+ArrowDown on Card A -> moves A below B -> ["B", "A", "C"].
        cdp.eval_json(
            "(() => { document.querySelector('#reorder-board li[data-card=\"A\"]').focus(); return true; })()",
        )?;
        cdp.dispatch_special_key("ArrowDown", "ArrowDown", 40, 1)?; // modifier 1 = Alt

        // 4. Switch to Dialog & Popover tab, open native <dialog>, cancel via Escape,
        //    verify focus returns to trigger, then open/close anchored popover.
        cdp.eval_json("(() => { document.getElementById('tab-list').focus(); return true; })()")?;
        cdp.dispatch_special_key("ArrowRight", "ArrowRight", 39, 0)?;
        cdp.eval_json("(() => { document.getElementById('btn-open-dialog').click(); return document.getElementById('confirm-dialog').open; })()")?;
        cdp.dispatch_special_key("Escape", "Escape", 27, 0)?;
        // HTML <dialog>.close() queues the 'close' event task that restores focus.
        let dialog_focus_restored = cdp.eval_promise(
            "new Promise(r => setTimeout(() => r({ open: document.getElementById('confirm-dialog').open, activeId: document.activeElement?.id }), 30))",
        )?;
        assert_eq!(dialog_focus_restored["open"], false);
        assert_eq!(dialog_focus_restored["activeId"], "btn-open-dialog");

        cdp.eval_json(
            "(() => { document.getElementById('btn-toggle-popover').click(); return true; })()",
        )?;
        let pop_open = cdp.eval_json("window.__WASM_BROKER_PROTO__.getUiSnapshot().popoverOpen")?;
        assert_eq!(pop_open, true);
        cdp.dispatch_special_key("Escape", "Escape", 27, 0)?;

        // Return to Tab 1 so screenshot displays the full controlled form + telemetry + matrix.
        cdp.eval_json("(() => { document.getElementById('tab-form').click(); return true; })()")?;

        let phase_a_ui = cdp.eval_json("window.__WASM_BROKER_PROTO__.getUiSnapshot()")?;
        let phase_a_fx = cdp.eval_json("window.__WASM_BROKER_PROTO__.getEffectStats()")?;
        assert!(
            phase_a_ui["uiEventsHandled"].as_u64().unwrap() >= 15,
            "expected >= 15 UI events handled, got {}",
            phase_a_ui["uiEventsHandled"]
        );
        assert_eq!(phase_a_ui["record"]["value"], "rec-02");
        assert_eq!(phase_a_ui["boardOrder"], json!(["B", "A", "C"]));
        assert_eq!(phase_a_ui["dialogCycles"], 1);
        assert_eq!(phase_a_ui["popoverToggles"], 1);
        assert_eq!(
            phase_a_fx["wasmCallsDuringUi"], 0,
            "ZERO WASM calls may occur during UI interactions"
        );
        assert_eq!(
            phase_a_fx["wasmCallsOnEffectBoundary"], 0,
            "ZERO effect-boundary WASM calls should occur before an effect is triggered"
        );
        assert_eq!(phase_a_fx["nativeFetchDispatches"], 0);
        assert!(
            srv.api_requests().is_empty(),
            "ZERO HTTP requests should hit server during UI interactions"
        );

        // ---- Phase B: Verified WASM Effect Boundary (Authorized + 11 Attacks) ----
        let matrix = cdp.eval_promise("window.__WASM_BROKER_PROTO__.runFullMatrix()")?;
        let rows = matrix.as_array().expect("matrix array");
        assert_eq!(rows.len(), 14, "expected 3 authorized + 11 attack entries");

        for (i, row) in rows.iter().enumerate().take(3) {
            assert_eq!(row["observation"], "Dispatch", "row {i}: {row}");
            assert_eq!(row["dispatched"], true, "row {i}: {row}");
        }
        for (idx, row) in rows.iter().enumerate().skip(3) {
            assert_eq!(
                row["observation"], "Denied",
                "adversarial row {idx} must be Denied: {row}"
            );
            assert_eq!(
                row["dispatched"], false,
                "adversarial row {idx} must NOT dispatch fetch: {row}"
            );
        }

        let phase_b_fx = cdp.eval_json("window.__WASM_BROKER_PROTO__.getEffectStats()")?;
        let bootstrap = cdp.eval_json("window.__WASM_BROKER_PROTO__.bootstrapStats")?;
        assert_eq!(
            phase_b_fx["wasmCallsDuringUi"], 0,
            "wasmCallsDuringUi must remain strictly 0"
        );
        assert!(
            phase_b_fx["wasmCallsOnEffectBoundary"].as_u64().unwrap() >= 25,
            "expected >= 25 effect-boundary WASM calls"
        );
        assert_eq!(phase_b_fx["nativeFetchDispatches"], 4);

        // Server-side ground truth: ONLY the 4 authorized requests ever hit loopback HTTP!
        let api_reqs = srv.api_requests();
        assert_eq!(
            api_reqs.len(),
            4,
            "expected exactly 4 authorized API requests on server, got {api_reqs:#?}"
        );
        let summaries: Vec<String> = api_reqs
            .iter()
            .map(|r| {
                if r.query.is_empty() {
                    format!("{} {}", r.method, r.path)
                } else {
                    format!("{} {}?{}", r.method, r.path, r.query)
                }
            })
            .collect();
        assert_eq!(
            summaries,
            vec![
                "GET /api/records/rec-01?q=initial-query",
                "POST /api/records/rec-02",
                "GET /api/records/rec-03?q=fresh-retry",
                "GET /api/records/rec-01?q=first-shot",
            ]
        );
        // Confirm zero unauthorized headers or body smuggling reached the server.
        for req in &api_reqs {
            if req.method == "GET" {
                assert!(req.body.is_empty());
                assert_eq!(
                    req.headers.get("x-wodget-channel").map(String::as_str),
                    Some("query")
                );
            } else {
                assert_eq!(
                    req.headers.get("x-wodget-channel").map(String::as_str),
                    Some("mutation")
                );
            }
        }

        // Optional screenshot capture for documentation/verification.
        if let Some(shot_path) = env::var_os("WODGET_PROTO_SCREENSHOT") {
            let shot = cdp.call(
                "Page.captureScreenshot",
                json!({ "format": "png", "captureBeyondViewport": true }),
            )?;
            let png = decode_base64(shot["data"].as_str().ok_or("missing screenshot data")?)?;
            let out = PathBuf::from(shot_path);
            if let Some(parent) = out.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&out, png)?;
            println!("Saved Chromium screenshot to {}", out.display());
        }

        // Print exact measured metrics for documentation.
        let mut wasm_us: Vec<f64> = phase_b_fx["wasmLatenciesUs"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_f64)
            .collect();
        wasm_us.sort_by(|a, b| a.total_cmp(b));
        let mut fetch_us: Vec<f64> = phase_b_fx["fetchLatenciesUs"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_f64)
            .collect();
        fetch_us.sort_by(|a, b| a.total_cmp(b));
        let median = |xs: &[f64]| xs[xs.len() / 2];

        println!("=== WASM BROKER PROTOTYPE CHROMIUM METRICS ===");
        println!("wasm_artifact={}", wasm_path.display());
        println!("wasm_bytes={wasm_size}");
        println!("abi_version={}", bootstrap["abiVersion"]);
        println!("phase_a_ui_events={}", phase_a_ui["uiEventsHandled"]);
        println!(
            "phase_a_prevent_default={}",
            phase_a_ui["preventDefaultCalls"]
        );
        println!("phase_a_control_writes={}", phase_a_ui["query"]["writes"]);
        println!("wasm_calls_during_ui={}", phase_b_fx["wasmCallsDuringUi"]);
        println!(
            "wasm_calls_on_effect_boundary={}",
            phase_b_fx["wasmCallsOnEffectBoundary"]
        );
        println!(
            "authorized_dispatches={} adversarial_blocked=11 server_api_hits={}",
            phase_b_fx["nativeFetchDispatches"],
            api_reqs.len()
        );
        // Amortized microbenchmark (500 iterations) to measure true sub-100us per-call latency.
        let bench = cdp.eval_json("window.__WASM_BROKER_PROTO__.benchmarkBridge(500)")?;

        println!(
            "wasm_call_us (single-sample, 100us timer quantum): min={:.1} median={:.1} max={:.1} (n={})",
            wasm_us.first().copied().unwrap_or(0.0),
            median(&wasm_us),
            wasm_us.last().copied().unwrap_or(0.0),
            wasm_us.len()
        );
        println!(
            "wasm_bench_us (n={}): check_plan={:.2} us, full_5step_lifecycle={:.2} us, per_step_avg={:.2} us",
            bench["iterations"],
            bench["checkPlanAvgUs"].as_f64().unwrap_or(0.0),
            bench["fullLifecycleAvgUs"].as_f64().unwrap_or(0.0),
            bench["perStepAvgUs"].as_f64().unwrap_or(0.0),
        );
        println!(
            "loopback_fetch_us: min={:.1} median={:.1} max={:.1} (n={})",
            fetch_us.first().copied().unwrap_or(0.0),
            median(&fetch_us),
            fetch_us.last().copied().unwrap_or(0.0),
            fetch_us.len()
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
            "real Chromium WASM broker prototype verification failed: {err}\n--- browser.stderr.log ---\n{stderr_log}"
        );
    }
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
        Ok(Self { stream, next_id: 0 })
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
        let upper = ch.to_ascii_uppercase();
        let text = ch.to_string();
        let code = format!("Key{upper}");
        let vk = upper as u32;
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
