//! Deterministic unit tests and explicit real-Chromium integration tests for
//! the isolated synthetic browser preview engine (`wodget::mcp::browser_preview`).

use serde_json::json;
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    net::TcpStream,
    time::Duration,
};
use wodget::mcp::browser_preview::{
    DEFAULT_VIEWPORT_HEIGHT, DEFAULT_VIEWPORT_WIDTH, InteractionOutcome, MAX_DOM_SUMMARY_BYTES,
    MAX_INPUT_VALUE_BYTES, MAX_INTERACTIONS, MAX_SELECTOR_BYTES, MAX_SINGLE_WAIT_MS,
    MAX_TOTAL_WAIT_MS, MAX_VIEWPORT_HEIGHT, MAX_VIEWPORT_WIDTH, MIN_VIEWPORT_HEIGHT,
    MIN_VIEWPORT_WIDTH, PreviewBundle, PreviewError, PreviewInteraction, PreviewReport,
    PreviewRequest, PreviewServer, Viewport, compile_preview_bundle, discover_chromium_binary,
    is_allowed_loopback_url, preview_csp_header, run_synthetic_bundle_preview,
    run_synthetic_preview, truncate_dom_summary, validate_interactions, validate_viewport,
};

fn http_request(port: u16, raw_request: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect loopback server");
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("set read timeout");
    stream
        .set_write_timeout(Some(Duration::from_secs(2)))
        .expect("set write timeout");
    stream
        .write_all(raw_request.as_bytes())
        .expect("write request");
    let mut response = Vec::new();
    stream.read_to_end(&mut response).expect("read response");
    String::from_utf8(response).expect("UTF-8 HTTP response")
}

#[test]
fn viewport_validation_clamps_bounds_and_rejects_zero() {
    assert_eq!(
        validate_viewport(None).unwrap(),
        Viewport {
            width: DEFAULT_VIEWPORT_WIDTH,
            height: DEFAULT_VIEWPORT_HEIGHT,
        }
    );
    assert_eq!(
        validate_viewport(Some(Viewport {
            width: 1024,
            height: 768
        }))
        .unwrap(),
        Viewport {
            width: 1024,
            height: 768
        }
    );
    assert_eq!(
        validate_viewport(Some(Viewport {
            width: 10,
            height: 50
        }))
        .unwrap(),
        Viewport {
            width: MIN_VIEWPORT_WIDTH,
            height: MIN_VIEWPORT_HEIGHT,
        }
    );
    assert_eq!(
        validate_viewport(Some(Viewport {
            width: 9999,
            height: 8888
        }))
        .unwrap(),
        Viewport {
            width: MAX_VIEWPORT_WIDTH,
            height: MAX_VIEWPORT_HEIGHT,
        }
    );
    assert!(matches!(
        validate_viewport(Some(Viewport {
            width: 0,
            height: 800
        })),
        Err(PreviewError::InvalidRequest { .. })
    ));
    assert!(matches!(
        validate_viewport(Some(Viewport {
            width: 800,
            height: 0
        })),
        Err(PreviewError::InvalidRequest { .. })
    ));
}

#[test]
fn interaction_validation_caps_wait_and_rejects_invalid_inputs() {
    let steps = vec![
        PreviewInteraction::Click {
            selector: ".increment".into(),
        },
        PreviewInteraction::Input {
            selector: "input#name".into(),
            value: "Ada".into(),
        },
        PreviewInteraction::Select {
            selector: "select.role".into(),
            value: "admin".into(),
        },
        PreviewInteraction::WaitMs { ms: 9_999 },
        PreviewInteraction::WaitMs { ms: 9_999 },
        PreviewInteraction::WaitMs { ms: 9_999 },
        PreviewInteraction::WaitMs { ms: 9_999 },
    ];
    let normalized = validate_interactions(&steps).unwrap();
    assert_eq!(normalized.len(), 7);
    assert_eq!(
        normalized[3],
        PreviewInteraction::WaitMs {
            ms: MAX_SINGLE_WAIT_MS
        }
    );
    assert_eq!(
        normalized[4],
        PreviewInteraction::WaitMs {
            ms: MAX_SINGLE_WAIT_MS
        }
    );
    let total_wait: u64 = normalized
        .iter()
        .filter_map(|step| match step {
            PreviewInteraction::WaitMs { ms } => Some(*ms),
            _ => None,
        })
        .sum();
    assert_eq!(total_wait, MAX_TOTAL_WAIT_MS);
    assert_eq!(normalized[6], PreviewInteraction::WaitMs { ms: 0 });

    // Empty selector rejected.
    assert!(matches!(
        validate_interactions(&[PreviewInteraction::Click {
            selector: "   ".into()
        }]),
        Err(PreviewError::InvalidRequest { .. })
    ));
    // Control character in selector rejected.
    assert!(matches!(
        validate_interactions(&[PreviewInteraction::Click {
            selector: "button\n.evil".into()
        }]),
        Err(PreviewError::InvalidRequest { .. })
    ));
    // Oversized selector rejected.
    assert!(matches!(
        validate_interactions(&[PreviewInteraction::Click {
            selector: "a".repeat(MAX_SELECTOR_BYTES + 1)
        }]),
        Err(PreviewError::InvalidRequest { .. })
    ));
    // Oversized input value rejected.
    assert!(matches!(
        validate_interactions(&[PreviewInteraction::Input {
            selector: "input".into(),
            value: "x".repeat(MAX_INPUT_VALUE_BYTES + 1)
        }]),
        Err(PreviewError::InvalidRequest { .. })
    ));
    // Excessive interaction count rejected.
    let too_many = vec![PreviewInteraction::WaitMs { ms: 1 }; MAX_INTERACTIONS + 1];
    assert!(matches!(
        validate_interactions(&too_many),
        Err(PreviewError::InvalidRequest { .. })
    ));
}

#[test]
fn origin_allowlist_only_permits_exact_ephemeral_loopback_origin() {
    let port = 45678;
    // Allowed exact loopback origin paths.
    for allowed in [
        "http://127.0.0.1:45678",
        "http://127.0.0.1:45678/",
        "http://127.0.0.1:45678/app.js",
        "http://127.0.0.1:45678/api/items?page=2",
        "http://127.0.0.1:45678#section",
    ] {
        assert!(
            is_allowed_loopback_url(allowed, port),
            "expected allowed loopback URL: {allowed}"
        );
    }

    // Disallowed external, spoofed, wrong-scheme, or wrong-port URLs.
    for denied in [
        "https://example.com",
        "https://example.com/pixel.png",
        "http://example.com/api",
        "https://127.0.0.1:45678/",
        "http://localhost:45678/",
        "http://[::1]:45678/",
        "http://127.0.0.1:45679/",
        "http://127.0.0.1:456780/",
        "http://127.0.0.1:45678@evil.example/",
        "http://127.0.0.1:45678.evil.example/",
        "http://127.0.0.1:45678\\evil.example/",
        "ws://127.0.0.1:45678/ws",
        "wss://127.0.0.1:45678/ws",
        "file:///etc/passwd",
        "javascript:alert(1)",
        "data:text/html,<h1>x</h1>",
        "",
    ] {
        assert!(
            !is_allowed_loopback_url(denied, port),
            "expected rejected URL: {denied}"
        );
    }

    // Port 0 is never allowed.
    assert!(!is_allowed_loopback_url("http://127.0.0.1:0/", 0));
}

#[test]
fn csp_headers_enforce_self_only_policies_for_web_and_wasm() {
    let web_csp = preview_csp_header("web");
    assert!(web_csp.contains("default-src 'self'"));
    assert!(web_csp.contains("connect-src 'self'"));
    assert!(web_csp.contains("img-src 'self' data:"));
    assert!(web_csp.contains("script-src 'self' 'unsafe-eval'"));
    assert!(web_csp.contains("object-src 'none'"));

    let wasm_csp = preview_csp_header("wasm");
    assert!(wasm_csp.contains("default-src 'self'"));
    assert!(wasm_csp.contains("connect-src 'self'"));
    assert!(wasm_csp.contains("img-src 'self' data:"));
    assert!(wasm_csp.contains("script-src 'self' 'wasm-unsafe-eval'"));
    assert!(!wasm_csp.contains("'unsafe-eval'"));
}

#[test]
fn dom_summary_truncation_respects_byte_limit_and_utf8_boundaries() {
    let short = "<div>hello</div>";
    assert_eq!(truncate_dom_summary(short, MAX_DOM_SUMMARY_BYTES), short);

    let big = "🦀".repeat(5_000); // 20,000 bytes, 4-byte UTF-8 chars
    let truncated = truncate_dom_summary(&big, MAX_DOM_SUMMARY_BYTES);
    assert!(truncated.len() <= MAX_DOM_SUMMARY_BYTES);
    assert!(truncated.ends_with("...[truncated]"));
    assert!(std::str::from_utf8(truncated.as_bytes()).is_ok());

    let tiny = truncate_dom_summary("🦀🦀🦀", 5);
    assert!(tiny.len() <= 5);
    assert_eq!(tiny, "🦀");
}

#[test]
fn loopback_server_serves_bundle_and_synthetic_fixtures_and_shuts_down_cleanly() {
    let mut static_files = BTreeMap::new();
    static_files.insert("index.html".into(), b"<!doctype html><p>ok</p>".to_vec());
    static_files.insert("app.css".into(), b"body{margin:0}".to_vec());

    let mut fixture_routes = BTreeMap::new();
    fixture_routes.insert(
        "/api/greeting".into(),
        serde_json::to_vec(&json!({ "text": "Synthetic Hi" })).unwrap(),
    );

    let server = PreviewServer::start(PreviewBundle {
        target: "web".into(),
        static_files,
        fixture_routes,
    })
    .expect("start loopback preview server");
    let port = server.port();
    assert_ne!(port, 0);
    assert_eq!(server.origin(), format!("http://127.0.0.1:{port}"));

    // Root index served with strict CSP and nosniff headers.
    let index_resp = http_request(
        port,
        &format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"),
    );
    assert!(index_resp.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(index_resp.contains("Content-Security-Policy: default-src 'self'"));
    assert!(index_resp.contains("X-Content-Type-Options: nosniff"));
    assert!(index_resp.ends_with("<!doctype html><p>ok</p>"));

    // Synthetic fixture responds to POST (draining JSON body) and GET.
    let post_body = r#"{"name":"Ada"}"#;
    let fixture_post = http_request(
        port,
        &format!(
            "POST /api/greeting HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{post_body}",
            post_body.len()
        ),
    );
    assert!(fixture_post.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(fixture_post.contains("Content-Type: application/json"));
    assert!(fixture_post.ends_with(r#"{"text":"Synthetic Hi"}"#));

    // Path traversal rejected with 400.
    let traversal = http_request(
        port,
        &format!(
            "GET /../Cargo.toml HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        ),
    );
    assert!(traversal.starts_with("HTTP/1.1 400 Bad Request\r\n"));

    // Missing favicon returns 204 so headless Chromium emits no spurious 404 console error.
    let favicon = http_request(
        port,
        &format!(
            "GET /favicon.ico HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        ),
    );
    assert!(favicon.starts_with("HTTP/1.1 204 No Content\r\n"));

    // Unknown route returns 404.
    let missing = http_request(
        port,
        &format!("GET /unknown HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"),
    );
    assert!(missing.starts_with("HTTP/1.1 404 Not Found\r\n"));

    // Clean shutdown stops accepting connections and joins thread cleanly.
    server.stop();
    assert!(
        TcpStream::connect_timeout(
            &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
            Duration::from_millis(200),
        )
        .is_err(),
        "server socket should be closed after stop()"
    );
}

#[test]
fn compile_preview_bundle_validates_policy_sources_and_targets_in_memory() {
    let mut sources = BTreeMap::new();
    sources.insert(
        "app.wodget".into(),
        include_str!("../examples/hello-world/app.wodget").into(),
    );
    let policy_json = include_str!("../examples/hello-world/policy.json").to_owned();

    // Valid web bundle compiles purely in-memory.
    let req = PreviewRequest {
        entry: "app.wodget".into(),
        policy: "policy.json".into(),
        sources: sources.clone(),
        policy_json: policy_json.clone(),
        fixture_responses: Some(BTreeMap::from([(
            "/api/ping".into(),
            json!({ "pong": true }),
        )])),
        viewport: None,
        interactions: vec![],
        include_dom_summary: false,
        target: None,
    };
    let bundle = compile_preview_bundle(&req).expect("compile hello-world web bundle");
    assert_eq!(bundle.target, "web");
    assert!(bundle.static_files.contains_key("index.html"));
    assert!(bundle.static_files.contains_key("app.js"));
    assert!(bundle.static_files.contains_key("ses.js"));
    assert!(bundle.fixture_routes.contains_key("/api/ping"));

    // Invalid policy JSON -> PolicyError.
    let mut bad_policy = req.clone();
    bad_policy.policy_json = "{not valid json".into();
    assert!(matches!(
        compile_preview_bundle(&bad_policy),
        Err(PreviewError::PolicyError { .. })
    ));

    // Invalid Wodget syntax -> CompileError.
    let mut bad_source = req.clone();
    bad_source
        .sources
        .insert("app.wodget".into(), "app { broken".into());
    assert!(matches!(
        compile_preview_bundle(&bad_source),
        Err(PreviewError::CompileError { .. })
    ));

    // Unsupported target -> UnsupportedTarget.
    let mut bad_target = req;
    bad_target.target = Some("native-ios".into());
    assert!(matches!(
        compile_preview_bundle(&bad_target),
        Err(PreviewError::UnsupportedTarget { .. })
    ));
}

#[test]
fn preview_request_and_report_serde_roundtrip() {
    let report = PreviewReport {
        ok: true,
        target: "web".into(),
        mounted_actors: vec!["greeter".into(), "reader".into()],
        layout_slots: vec![],
        hydration_status: "mounted".into(),
        broker_rejections: vec![],
        console_errors: vec![],
        uncaught_exceptions: vec![],
        blocked_external_requests: vec![],
        layout_warnings: vec![],
        interaction_results: vec![InteractionOutcome {
            index: 0,
            kind: "click".into(),
            selector: Some(".increment".into()),
            ok: true,
            detail: None,
        }],
        dom_summary: Some("<div>Hello</div>".into()),
    };
    let encoded = serde_json::to_string(&report).unwrap();
    let decoded: PreviewReport = serde_json::from_str(&encoded).unwrap();
    assert_eq!(report, decoded);
}

#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn chromium_positive_hello_world_renders_mounts_actors_and_executes_interactions() {
    assert!(
        discover_chromium_binary().is_some(),
        "Chromium binary not found; set BROWSER_BIN"
    );

    let mut sources = BTreeMap::new();
    sources.insert(
        "app.wodget".into(),
        include_str!("../examples/hello-world/app.wodget").into(),
    );
    let req = PreviewRequest {
        entry: "app.wodget".into(),
        policy: "policy.json".into(),
        sources,
        policy_json: include_str!("../examples/hello-world/policy.json").into(),
        fixture_responses: None,
        viewport: Some(Viewport {
            width: 1024,
            height: 768,
        }),
        interactions: vec![
            PreviewInteraction::Input {
                selector: ".name-input".into(),
                value: "Ada".into(),
            },
            PreviewInteraction::Click {
                selector: ".increment".into(),
            },
            PreviewInteraction::Click {
                selector: ".share".into(),
            },
            PreviewInteraction::WaitMs { ms: 50 },
        ],
        include_dom_summary: true,
        target: Some("web".into()),
    };

    let report = run_synthetic_preview(&req).expect("synthetic preview should succeed");
    assert!(report.ok, "expected ok report, got: {report:#?}");
    assert_eq!(report.target, "web");
    assert!(
        report.mounted_actors.contains(&"greeter".to_owned())
            && report.mounted_actors.contains(&"reader".to_owned()),
        "expected greeter and reader actors mounted: {:?}",
        report.mounted_actors
    );
    assert_eq!(report.hydration_status, "mounted");
    assert!(report.broker_rejections.is_empty());
    assert!(report.console_errors.is_empty());
    assert!(report.uncaught_exceptions.is_empty());
    assert!(report.blocked_external_requests.is_empty());
    assert_eq!(report.interaction_results.len(), 4);
    assert!(report.interaction_results.iter().all(|r| r.ok));

    let dom = report.dom_summary.as_deref().expect("dom_summary included");
    assert!(dom.len() <= MAX_DOM_SUMMARY_BYTES);
    assert!(
        dom.contains("Hello, Ada!"),
        "expected updated greeting in DOM summary: {dom}"
    );
    assert!(
        dom.contains("Someone clicked Add one 1 times."),
        "expected shared board message in DOM summary: {dom}"
    );
}

#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn chromium_positive_synthetic_fixture_query_renders_local_data() {
    assert!(
        discover_chromium_binary().is_some(),
        "Chromium binary not found; set BROWSER_BIN"
    );

    let source = r#"app "Synthetic Fixture Preview" {
  layout workspace;
  capability lookup query(text) -> text;
  actor main {
    uses lookup;
    resource banner: text = lookup("init");
    view {
      <section class="panel">
        <p class="banner">{value_or(banner.data, "loading")}</p>
      </section>
    }
  }
}"#;
    let policy_json = r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "actors": {
    "main": { "reads": [], "uses": ["lookup"] }
  },
  "operations": {
    "lookup": {
      "kind": "query",
      "input": "text",
      "output": "text",
      "binding": "lookup"
    }
  },
  "providers": {
    "lookup": {
      "transport": "json",
      "path": "/api/lookup"
    }
  }
}"#;

    let mut sources = BTreeMap::new();
    sources.insert("app.wodget".into(), source.into());
    let mut fixtures = BTreeMap::new();
    fixtures.insert("lookup".into(), json!("Synthetic Loopback OK"));

    let req = PreviewRequest {
        entry: "app.wodget".into(),
        policy: "policy.json".into(),
        sources,
        policy_json: policy_json.into(),
        fixture_responses: Some(fixtures),
        viewport: Some(Viewport {
            width: 800,
            height: 600,
        }),
        interactions: vec![PreviewInteraction::WaitMs { ms: 150 }],
        include_dom_summary: true,
        target: Some("web".into()),
    };

    let report = run_synthetic_preview(&req).expect("fixture preview should succeed");
    assert!(report.ok, "expected ok fixture report, got: {report:#?}");
    assert_eq!(report.mounted_actors, vec!["main"]);
    let dom = report.dom_summary.as_deref().expect("dom_summary included");
    assert!(
        dom.contains("Synthetic Loopback OK"),
        "expected synthetic fixture payload in DOM: {dom}"
    );
}

#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn chromium_negative_external_network_request_is_blocked_and_reported() {
    assert!(
        discover_chromium_binary().is_some(),
        "Chromium binary not found; set BROWSER_BIN"
    );

    let mut static_files = BTreeMap::new();
    static_files.insert(
        "index.html".into(),
        br#"<!doctype html>
<html lang="en" data-ready="true">
<head><meta charset="utf-8"><title>Negative Control External</title></head>
<body>
  <div data-compartment="probe">External request test</div>
  <img src="https://example.com/blocked-pixel.png" alt="external">
  <script src="/probe.js"></script>
</body>
</html>"#
            .to_vec(),
    );
    static_files.insert(
        "probe.js".into(),
        br#"
fetch('https://example.com/exfil').catch(() => {});
"#
        .to_vec(),
    );

    let bundle = PreviewBundle {
        target: "web".into(),
        static_files,
        fixture_routes: BTreeMap::new(),
    };

    let report = run_synthetic_bundle_preview(
        &bundle,
        Viewport::default(),
        &[PreviewInteraction::WaitMs { ms: 150 }],
        false,
    )
    .expect("preview runner should complete cleanly");

    assert!(
        !report.ok,
        "external network request must fail preview ok flag: {report:#?}"
    );
    assert!(
        report
            .blocked_external_requests
            .iter()
            .any(|u| u.starts_with("https://example.com/")),
        "expected https://example.com/* in blocked_external_requests, got: {report:#?}"
    );
}

#[test]
#[ignore = "requires real Chromium; run explicitly"]
fn chromium_negative_console_error_and_uncaught_exception_captured() {
    assert!(
        discover_chromium_binary().is_some(),
        "Chromium binary not found; set BROWSER_BIN"
    );

    let mut static_files = BTreeMap::new();
    static_files.insert(
        "index.html".into(),
        br#"<!doctype html>
<html lang="en" data-ready="true">
<head><meta charset="utf-8"><title>Negative Control Errors</title></head>
<body>
  <div data-compartment="faulty" data-runtime-error="WFRM_FRAME_REJECTED">Faulty actor</div>
  <script src="/fault.js"></script>
</body>
</html>"#
            .to_vec(),
    );
    static_files.insert(
        "fault.js".into(),
        br#"
console.error('synthetic console failure');
setTimeout(() => { throw new Error('synthetic uncaught boom'); }, 20);
"#
        .to_vec(),
    );

    let bundle = PreviewBundle {
        target: "web".into(),
        static_files,
        fixture_routes: BTreeMap::new(),
    };

    let report = run_synthetic_bundle_preview(
        &bundle,
        Viewport::default(),
        &[PreviewInteraction::WaitMs { ms: 120 }],
        false,
    )
    .expect("preview runner should complete cleanly");

    assert!(
        !report.ok,
        "errors/exceptions must fail preview ok flag: {report:#?}"
    );
    assert!(
        report
            .console_errors
            .iter()
            .any(|e| e.contains("synthetic console failure")),
        "expected console error captured, got: {:?}",
        report.console_errors
    );
    assert!(
        report
            .uncaught_exceptions
            .iter()
            .any(|e| e.contains("synthetic uncaught boom")),
        "expected uncaught exception captured, got: {:?}",
        report.uncaught_exceptions
    );
    assert!(
        report
            .broker_rejections
            .iter()
            .any(|r| r.contains("WFRM_FRAME_REJECTED")),
        "expected broker rejection captured, got: {:?}",
        report.broker_rejections
    );
}
