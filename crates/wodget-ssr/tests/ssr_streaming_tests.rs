//! Deterministic unit and integration tests for `crates/wodget-ssr/`.
//!
//! Covers:
//! - Progressive multi-chunk HTML streaming (Chunk 1 flushes BEFORE slow query resolves)
//! - Wall-clock deadline expiry (broker `Cancel` + omitted from replay JSON)
//! - Security negative controls (zero `OP_MUTATION` on SSR, `</script>` XSS escaping,
//!   zero inline `<script>`, zero inline `style="..."`, broker SSRF denial,
//!   `Cache-Control: private, no-store`, `404` on unknown routes, `403` on non-loopback Host)
//! - Option B Precaution P1 (`CAP_NEEDS_WIR == 0` + `runtime.wir == None` skips `load_program`)
//! - Host-neutral SSR context (`html_data_attrs`, `viewer_json`, `viewer_operations`, forwarded headers)
//! - `history_watch` SSR route resolution & replay
//! - `FixtureSsrTransport` (`/api/*` Wire + `/demo-api/*` JSON)

#![forbid(unsafe_code)]

use actor_wasm_runtime::ir_bin::{
    CAP_HYDRATE, CAP_NEEDS_WIR, CAP_SSR_HTML, EffectIntent, OP_MUTATION, OP_QUERY, SsrChunk,
    TelemetryStats, encode::encode_ssr_frame,
};
use fetch_broker_wasm::wire::{CMD_CANCEL, CMD_DISPOSE, OBS_CANCELLED};
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, Cursor, Write},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use wodget::{
    check::Policy as WodgetPolicy,
    wasm::{CapabilityBindingEntry, HostOpConfig, ValueProfile, WasmEmitOptions, compile_wasm},
    web::profile::Profile,
};
use wodget_ssr::{
    ActorEngine, BrokerEngine, ChunkedWriter, ClosureSsrTransport, FixtureSsrTransport,
    InProcessActorEngine, InProcessBrokerEngine, SsrBundle, SsrHostContext, SsrQueryOutcome,
    SsrQueryRequest, SsrRequest, SsrServerOptions, SsrTransport, handle_http_bytes,
    parse_route_url, stream_page,
};

const CATALOG_APP_SOURCE: &str = r#"
app "SSR Catalog </script> Check" {
  layout shell;

  record CatalogQuery { filter: text; }
  record CatalogItem { id: text; name: text; }
  record CatalogResult { items: list<CatalogItem>; }
  record AddReq { name: text; }
  record AddRes { ok: bool; }

  capability list_items query(CatalogQuery)->CatalogResult;
  capability add_item mutation(AddReq)->AddRes;

  style {
    @parameter --pane-w { unit: px; min: 100; max: 800; initial-value: 320; }
    .shell { max-width: var(--pane-w); }
  }

  actor catalog {
    uses list_items, add_item;
    state filter: text = "";
    state width: number = 400;
    resource items: CatalogResult = list_items(CatalogQuery { filter: filter });

    action add(name: text) {
      let _r = await add_item(AddReq { name: name });
      refresh items;
    }

    view {
      <section class="panel" style:--pane-w={width}>
        <h1>Catalog</h1>
        {#if has_value(items.data)}
          <ul class="items">
            {#each value_or(items.data, CatalogResult { items: [] }).items as item key item.id}
              <li class="item">{item.name}</li>
            {/each}
          </ul>
        {:else}
          <p class="loading">Loading catalog...</p>
        {/if}
      </section>
    }
  }
}
"#;

const CATALOG_APP_POLICY: &str = r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {
    "CatalogQuery": { "filter": "text" },
    "CatalogItem": { "id": "text", "name": "text" },
    "CatalogResult": { "items": { "list": { "record": "CatalogItem" } } },
    "AddReq": { "name": "text" },
    "AddRes": { "ok": "bool" }
  },
  "providers": {
    "catalog_api": { "transport": "json", "path": "/api/catalog/list" },
    "catalog_add": { "transport": "json", "path": "/api/catalog/add" }
  },
  "operations": {
    "list_items": {
      "kind": "query",
      "input": { "record": "CatalogQuery" },
      "output": { "record": "CatalogResult" },
      "binding": "catalog_api"
    },
    "add_item": {
      "kind": "mutation",
      "input": { "record": "AddReq" },
      "output": { "record": "AddRes" },
      "binding": "catalog_add"
    }
  },
  "actors": {
    "catalog": { "reads": [], "uses": ["list_items", "add_item"] }
  }
}"#;

fn compile_catalog_bundle() -> SsrBundle {
    let policy = WodgetPolicy::from_json(CATALOG_APP_POLICY).expect("parse policy");
    let wasm_bundle = compile_wasm(
        CATALOG_APP_SOURCE,
        &policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile catalog bundle");
    SsrBundle::from_wasm_bundle(&wasm_bundle).expect("build SsrBundle")
}

struct ChunkRecorder {
    chunks: Vec<(Instant, String)>,
    current: Vec<u8>,
    on_first_flush: Option<mpsc::Sender<()>>,
}

impl ChunkRecorder {
    fn new(on_first_flush: Option<mpsc::Sender<()>>) -> Self {
        Self {
            chunks: Vec::new(),
            current: Vec::new(),
            on_first_flush,
        }
    }

    fn full_html(&self) -> String {
        self.chunks.iter().map(|(_, s)| s.as_str()).collect()
    }
}

impl Write for ChunkRecorder {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.current.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if !self.current.is_empty() {
            let text = String::from_utf8(std::mem::take(&mut self.current))
                .expect("SSR output must be valid UTF-8");
            self.chunks.push((Instant::now(), text));
            if self.chunks.len() == 1
                && let Some(tx) = self.on_first_flush.take()
            {
                let _ = tx.send(());
            }
        }
        Ok(())
    }
}

struct RecordingBroker {
    inner: InProcessBrokerEngine,
    cancel_calls: usize,
    cancelled_obs: usize,
    step_tags: Vec<(u8, i32)>,
}

impl RecordingBroker {
    fn new() -> Self {
        Self {
            inner: InProcessBrokerEngine::new(),
            cancel_calls: 0,
            cancelled_obs: 0,
            step_tags: Vec::new(),
        }
    }
}

impl BrokerEngine for RecordingBroker {
    fn init(&mut self, payload: &[u8]) -> i32 {
        self.inner.init(payload)
    }

    fn check_plan(&mut self, payload: &[u8]) -> i32 {
        self.inner.check_plan(payload)
    }

    fn step(&mut self, payload: &[u8]) -> (i32, Vec<u8>) {
        // Owner::Host is tag 0 (1 byte) followed by Command tag byte.
        if payload.len() >= 2 && payload[0] == 0 && payload[1] == CMD_CANCEL {
            self.cancel_calls += 1;
        }
        let (rc, out) = self.inner.step(payload);
        if payload.len() >= 2 && payload[0] == 0 {
            self.step_tags.push((payload[1], rc));
            if payload[1] == CMD_CANCEL && rc == i32::from(OBS_CANCELLED) {
                self.cancelled_obs += 1;
            }
        }
        (rc, out)
    }
}

fn extract_script_tags(html: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = html;
    while let Some(start) = rest.find("<script") {
        let after_open = &rest[start + 7..];
        let Some(gt) = after_open.find('>') else {
            break;
        };
        let attrs = after_open[..gt].to_owned();
        let after_gt = &after_open[gt + 1..];
        let Some(close) = after_gt.find("</script>") else {
            break;
        };
        let body = after_gt[..close].to_owned();
        out.push((attrs, body));
        rest = &after_gt[close + 9..];
    }
    out
}

fn decode_chunked_http_body(raw: &[u8]) -> String {
    let mut pos = 0;
    let mut out = Vec::new();
    while pos < raw.len() {
        let rel_end = raw[pos..]
            .windows(2)
            .position(|w| w == b"\r\n")
            .expect("chunk size CRLF");
        let size_str = std::str::from_utf8(&raw[pos..pos + rel_end]).expect("hex size utf8");
        let size = usize::from_str_radix(size_str.trim(), 16).expect("parse hex chunk size");
        pos += rel_end + 2;
        if size == 0 {
            assert_eq!(&raw[pos..pos + 2], b"\r\n");
            break;
        }
        out.extend_from_slice(&raw[pos..pos + size]);
        pos += size;
        assert_eq!(&raw[pos..pos + 2], b"\r\n");
        pos += 2;
    }
    String::from_utf8(out).expect("utf8 chunked body")
}

#[test]
fn progressive_multi_chunk_streaming_flushes_shell_before_slow_query_resolves() {
    let bundle = compile_catalog_bundle();
    let (shell_flushed_tx, shell_flushed_rx) = mpsc::channel::<()>();
    let query_resolved_at: Arc<Mutex<Option<Instant>>> = Arc::new(Mutex::new(None));
    let query_resolved_clone = Arc::clone(&query_resolved_at);

    let shell_flushed_rx = Mutex::new(shell_flushed_rx);
    // The query transport blocks until Chunk 1 has been flushed to the writer,
    // deterministically proving Chunk 1 flushes BEFORE the query completes!
    let transport = Arc::new(ClosureSsrTransport::new(move |_req| {
        shell_flushed_rx
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(2))
            .expect("Chunk 1 must flush before slow query resolves");
        thread::sleep(Duration::from_millis(15));
        *query_resolved_clone.lock().unwrap() = Some(Instant::now());
        SsrQueryOutcome::OkJson(
            json!({
                "items": [
                    { "id": "i1", "name": "Glacier Relay" },
                    { "id": "i2", "name": "Bayou Station" }
                ]
            })
            .to_string(),
        )
    }));

    let req = SsrRequest::new("/", "").with_deadline_ms(1_500);
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut recorder = ChunkRecorder::new(Some(shell_flushed_tx));

    let report = stream_page(
        &bundle,
        &req,
        &mut actor,
        &mut broker,
        transport,
        &mut recorder,
    )
    .expect("stream_page must succeed");

    assert_eq!(report.chunks_flushed, 3);
    assert_eq!(report.update_chunks, 1);
    assert_eq!(report.queries_dispatched, 1);
    assert_eq!(report.queries_completed, 1);
    assert_eq!(report.queries_timed_out, 0);
    assert_eq!(report.replay_entries_emitted, 1);
    assert_eq!(recorder.chunks.len(), 3);

    let (t1, chunk1) = &recorder.chunks[0];
    let (t2, chunk2) = &recorder.chunks[1];
    let (_, chunk3) = &recorder.chunks[2];
    let resolved_at = query_resolved_at.lock().unwrap().expect("query ran");
    assert!(
        *t1 <= resolved_at,
        "Chunk 1 must flush before query resolves"
    );
    assert!(
        *t2 >= resolved_at,
        "Chunk 2 must flush after query resolves"
    );

    assert!(chunk1.starts_with("<!doctype html>"));
    assert!(chunk1.contains("data-wodget-ssr=\"true\""));
    assert!(chunk1.contains("data-wodget-slot=\"a0\""));
    assert!(chunk1.contains("Loading catalog..."));
    assert!(!chunk1.contains("Glacier Relay"));
    assert!(chunk1.contains("data-wodget-manifest=\"/manifest.json\""));
    assert!(chunk1.contains("stream-swap.mjs"));

    assert!(chunk2.contains(&format!(
        "<template data-wodget-swap=\"a0\" data-wodget-prefix=\"{}\">",
        req.dom_prefix
    )));
    assert!(chunk2.contains(&format!(
        "</template><meta data-wodget-swap-end=\"a0\" data-wodget-prefix=\"{}\">",
        req.dom_prefix
    )));
    assert!(chunk2.contains("Glacier Relay"));
    assert!(chunk2.contains("Bayou Station"));
    assert!(chunk2.contains(&format!(
        "<script type=\"application/json\" data-wodget-replay=\"{}\">",
        req.dom_prefix
    )));

    assert!(chunk3.contains("<meta name=\"wodget-stream-complete\" content=\"true\">"));
    assert!(
        chunk3.contains("<script type=\"module\" src=\"/dom-shell.mjs\"></script></body></html>")
    );
}

#[test]
fn deadline_timeout_cancels_broker_call_and_omits_replay_entry() {
    let bundle = compile_catalog_bundle();
    let transport = Arc::new(ClosureSsrTransport::new(|_req| {
        thread::sleep(Duration::from_millis(450));
        SsrQueryOutcome::OkJson(json!({ "items": [] }).to_string())
    }));

    let req = SsrRequest::new("/", "").with_deadline_ms(40);
    let mut actor = InProcessActorEngine::new();
    let mut broker = RecordingBroker::new();
    let mut recorder = ChunkRecorder::new(None);

    let started = Instant::now();
    let report = stream_page(
        &bundle,
        &req,
        &mut actor,
        &mut broker,
        transport,
        &mut recorder,
    )
    .expect("stream_page must succeed on deadline expiry");
    let elapsed = started.elapsed();

    assert!(
        elapsed < Duration::from_millis(300),
        "stream_page must not block waiting for timed-out worker thread (took {elapsed:?})"
    );
    assert_eq!(report.queries_dispatched, 1);
    assert_eq!(report.queries_completed, 0);
    assert_eq!(report.queries_timed_out, 1);
    assert_eq!(report.replay_entries_emitted, 0);
    assert_eq!(
        broker.cancel_calls, 1,
        "timed-out call must send broker Cancel"
    );
    assert_eq!(
        broker.cancelled_obs, 1,
        "broker must observe OBS_CANCELLED for timed-out call"
    );

    let html = recorder.full_html();
    assert!(!html.contains("data-wodget-replay"));
    assert!(!html.contains("data-wodget-swap"));
    assert!(html.contains("Loading catalog..."));
    assert!(html.contains("wodget-stream-complete"));
}

#[test]
fn security_negative_controls_mutations_xss_csp_inline_style_and_broker_ssrf() {
    let bundle = compile_catalog_bundle();

    // 1. XSS `</script>` payload + zero inline executable `<script>` + zero inline `style="..."`
    let xss_payload = "</script><script>alert('xss')</script><!--&-->";
    let transport = Arc::new(ClosureSsrTransport::new(move |_req| {
        SsrQueryOutcome::OkJson(
            json!({
                "items": [{ "id": "xss-1", "name": xss_payload }]
            })
            .to_string(),
        )
    }));
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut recorder = ChunkRecorder::new(None);
    let req = SsrRequest::new("/", "").with_deadline_ms(1_000);
    stream_page(
        &bundle,
        &req,
        &mut actor,
        &mut broker,
        transport,
        &mut recorder,
    )
    .expect("stream with xss payload");

    let html = recorder.full_html();
    assert!(
        !html.contains("</script><script>alert"),
        "raw </script> breakout must be escaped"
    );
    assert!(
        html.contains("\\u003c/script\\u003e"),
        "script JSON must escape </script> as \\u003c/script\\u003e"
    );
    assert!(
        !html.contains(" style=\""),
        "strict style-src 'self' forbids inline style=\"...\" HTML attributes"
    );

    // Every <script> tag must be either type="application/json" OR external src="..." with empty body.
    let scripts = extract_script_tags(&html);
    assert!(
        scripts.len() >= 4,
        "expected manifest, stream-swap, replay, and dom-shell script tags"
    );
    let mut found_manifest = false;
    let mut found_replay = false;
    for (attrs, body) in &scripts {
        if attrs.contains("type=\"application/json\"") {
            let parsed: Value = serde_json::from_str(body)
                .expect("application/json script body must parse as valid JSON");
            if attrs.contains("data-wodget-manifest") {
                found_manifest = true;
                assert_eq!(parsed["title"], "SSR Catalog </script> Check");
            }
            if attrs.contains("data-wodget-replay") {
                found_replay = true;
                let arr = parsed.as_array().expect("replay script must be JSON array");
                assert_eq!(arr.len(), 1);
                let payload_str = arr[0]["payload"].as_str().expect("payload string");
                let payload_val: Value = serde_json::from_str(payload_str).unwrap();
                assert_eq!(payload_val["items"][0]["name"], xss_payload);
            }
        } else {
            assert!(
                attrs.contains("src=\""),
                "executable <script> without src= is forbidden: <script{attrs}>"
            );
            assert!(
                body.is_empty(),
                "external <script> must have empty body: {body:?}"
            );
        }
    }
    assert!(found_manifest, "missing inline manifest JSON script");
    assert!(found_replay, "missing replay JSON script");

    // 2. Zero OP_MUTATION dispatches during GET SSR (tested via mock ActorEngine emitting OP_MUTATION)
    struct MutationEmittingActor;
    impl ActorEngine for MutationEmittingActor {
        fn capabilities_flags(&self) -> u32 {
            CAP_SSR_HTML | CAP_HYDRATE
        }
        fn load_program(&mut self, _: &[u8]) -> i32 {
            panic!("load_program must not be called without CAP_NEEDS_WIR")
        }
        fn set_dom_prefix(&mut self, _: &str) -> i32 {
            0
        }
        fn set_ssr_context(&mut self, _: &[u8]) -> i32 {
            0
        }
        fn mount_ssr(&mut self) -> (i32, Vec<u8>) {
            let frame = encode_ssr_frame(
                &[SsrChunk {
                    actor_idx: 0,
                    slot_id: "a0".to_owned(),
                    actor_name: "catalog".to_owned(),
                    html: "<p>Shell</p>".to_owned(),
                }],
                &[EffectIntent::Fetch {
                    effect_id: 1,
                    actor_idx: 0,
                    op_kind: OP_MUTATION,
                    operation: "add_item".to_owned(),
                    body_json: r#"{"name":"evil"}"#.to_owned(),
                }],
                TelemetryStats::default(),
            );
            (0, frame)
        }
        fn deliver_response(&mut self, _: &[u8]) -> (i32, Vec<u8>) {
            (0, Vec::new())
        }
        fn deliver_tagged_response(&mut self, _: &[u8]) -> (i32, Vec<u8>) {
            (0, Vec::new())
        }
        fn deliver_error(&mut self, _: &[u8]) -> (i32, Vec<u8>) {
            (0, Vec::new())
        }
        fn cancel_effect(&mut self, _: u32) -> (i32, Vec<u8>) {
            (0, Vec::new())
        }
        fn dispose(&mut self) -> (i32, Vec<u8>) {
            (0, Vec::new())
        }
    }
    let mutation_hits = Arc::new(AtomicUsize::new(0));
    let mut_hits_clone = Arc::clone(&mutation_hits);
    let mut_transport = Arc::new(ClosureSsrTransport::new(move |_| {
        mut_hits_clone.fetch_add(1, Ordering::SeqCst);
        SsrQueryOutcome::OkJson("{}".to_owned())
    }));
    let mut mut_actor = MutationEmittingActor;
    let mut mut_broker = InProcessBrokerEngine::new();
    let mut mut_out = Vec::new();
    let mut_report = stream_page(
        &bundle,
        &SsrRequest::new("/", ""),
        &mut mut_actor,
        &mut mut_broker,
        mut_transport,
        &mut mut_out,
    )
    .expect("stream mutation-deferring actor");
    assert_eq!(
        mutation_hits.load(Ordering::SeqCst),
        0,
        "OP_MUTATION must NEVER reach SsrTransport during GET SSR"
    );
    assert_eq!(mut_report.mutations_deferred, 1);
    assert_eq!(mut_report.queries_dispatched, 0);

    // 3. Broker SSRF denial for unauthorized path (tamper list_items route.path while keeping broker Plan fixed!)
    let mut ssrf_bundle = compile_catalog_bundle();
    let list_slot = ssrf_bundle.manifest.op_to_slot["list_items"];
    ssrf_bundle.manifest.routes[list_slot].path = "/admin/secret".to_owned();
    let ssrf_hits = Arc::new(AtomicUsize::new(0));
    let ssrf_hits_clone = Arc::clone(&ssrf_hits);
    let ssrf_transport = Arc::new(ClosureSsrTransport::new(move |_| {
        ssrf_hits_clone.fetch_add(1, Ordering::SeqCst);
        SsrQueryOutcome::OkJson(json!({ "items": [] }).to_string())
    }));
    let mut ssrf_actor = InProcessActorEngine::new();
    let mut ssrf_broker = InProcessBrokerEngine::new();
    let mut ssrf_out = Vec::new();
    let ssrf_report = stream_page(
        &ssrf_bundle,
        &SsrRequest::new("/", ""),
        &mut ssrf_actor,
        &mut ssrf_broker,
        ssrf_transport,
        &mut ssrf_out,
    )
    .expect("stream with broker-denied path");
    assert_eq!(
        ssrf_hits.load(Ordering::SeqCst),
        0,
        "broker-denied SSRF path must NEVER invoke SsrTransport"
    );
    assert_eq!(ssrf_report.queries_denied, 1);
    assert_eq!(ssrf_report.queries_dispatched, 0);
}

fn with_dummy_http_runtimes(mut bundle: SsrBundle) -> SsrBundle {
    for rel in [
        bundle.manifest.runtime.actor_wasm.clone(),
        bundle.manifest.runtime.broker_wasm.clone(),
    ] {
        let clean = rel.trim_start_matches("./").trim_start_matches('/');
        if !clean.is_empty() {
            bundle
                .wasm_files
                .entry(clean.to_owned())
                .or_insert_with(|| b"\0asm\x01\0\0\0".to_vec());
        }
    }
    bundle
}

#[test]
fn http_server_headers_chunked_encoding_and_404_on_unknown_route() {
    let bundle = Arc::new(with_dummy_http_runtimes(compile_catalog_bundle()));
    let port = 8080u16;
    let make_opts = || SsrServerOptions {
        deadline_ms: 1_000,
        transport: Arc::new(ClosureSsrTransport::new(|_| {
            SsrQueryOutcome::OkJson(
                json!({ "items": [{ "id": "1", "name": "Harbor" }] }).to_string(),
            )
        })),
        api_handler: None,
        host_context_factory: None,
    };

    // 1. GET / -> 200 OK, chunked, Cache-Control: private, no-store, strict CSP
    let mut req1 = Cursor::new(format!(
        "GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    ));
    let mut raw = Vec::new();
    handle_http_bytes(Arc::clone(&bundle), port, make_opts(), &mut req1, &mut raw).unwrap();
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = std::str::from_utf8(&raw[..split]).unwrap();
    assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
    assert!(head.contains("Transfer-Encoding: chunked\r\n"), "{head}");
    assert!(
        head.contains("Cache-Control: private, no-store\r\n"),
        "{head}"
    );
    assert!(
        head.contains("X-Content-Type-Options: nosniff\r\n"),
        "{head}"
    );
    assert!(head.contains("X-Frame-Options: DENY\r\n"), "{head}");
    assert!(head.contains("Referrer-Policy: no-referrer\r\n"), "{head}");
    assert!(
        head.contains("Content-Security-Policy: default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self';"),
        "{head}"
    );
    let body = decode_chunked_http_body(&raw[split + 4..]);
    assert!(body.contains("Harbor"));
    assert!(body.contains("wodget-stream-complete"));

    // 2. GET /unknown-route -> 404 Not Found (before streaming)
    let mut req404 = Cursor::new(format!(
        "GET /unknown-route HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    ));
    let mut raw404 = Vec::new();
    handle_http_bytes(
        Arc::clone(&bundle),
        port,
        make_opts(),
        &mut req404,
        &mut raw404,
    )
    .unwrap();
    let raw404 = String::from_utf8(raw404).unwrap();
    assert!(raw404.starts_with("HTTP/1.1 404 Not Found\r\n"), "{raw404}");
    assert!(!raw404.contains("Transfer-Encoding: chunked"));

    // 3. Non-loopback Host -> 403 Forbidden
    let mut req403 = Cursor::new(
        "GET / HTTP/1.1\r\nHost: evil.example:80\r\nConnection: close\r\n\r\n".to_owned(),
    );
    let mut raw403 = Vec::new();
    handle_http_bytes(
        Arc::clone(&bundle),
        port,
        make_opts(),
        &mut req403,
        &mut raw403,
    )
    .unwrap();
    let raw403 = String::from_utf8(raw403).unwrap();
    assert!(raw403.starts_with("HTTP/1.1 403 Forbidden\r\n"), "{raw403}");
}

#[test]
fn option_b_precaution_p1_streams_without_wir_or_load_program() {
    let mut bundle = compile_catalog_bundle();
    bundle.manifest.runtime.wir = None;
    bundle.manifest.runtime.actor_wasm = "./app.wasm".to_owned();
    bundle.manifest.artifacts.remove("app.wir");
    bundle.manifest_json = serde_json::to_string_pretty(&bundle.manifest).unwrap();
    bundle.wir_bytes = None;

    let load_called = Arc::new(AtomicBool::new(false));
    let disposed = Arc::new(AtomicBool::new(false));

    struct OptionBMockActor {
        load_called: Arc<AtomicBool>,
        disposed: Arc<AtomicBool>,
    }
    impl ActorEngine for OptionBMockActor {
        fn capabilities_flags(&self) -> u32 {
            CAP_SSR_HTML | CAP_HYDRATE // NO CAP_NEEDS_WIR!
        }
        fn load_program(&mut self, _: &[u8]) -> i32 {
            self.load_called.store(true, Ordering::SeqCst);
            panic!("Option B AOT actor must NOT receive load_program()");
        }
        fn set_dom_prefix(&mut self, _: &str) -> i32 {
            0
        }
        fn set_ssr_context(&mut self, _: &[u8]) -> i32 {
            0
        }
        fn mount_ssr(&mut self) -> (i32, Vec<u8>) {
            let frame = encode_ssr_frame(
                &[SsrChunk {
                    actor_idx: 0,
                    slot_id: "a0".to_owned(),
                    actor_name: "catalog".to_owned(),
                    html: "<p>AOT Option B Ready</p>".to_owned(),
                }],
                &[],
                TelemetryStats::default(),
            );
            (0, frame)
        }
        fn deliver_response(&mut self, _: &[u8]) -> (i32, Vec<u8>) {
            (0, Vec::new())
        }
        fn deliver_tagged_response(&mut self, _: &[u8]) -> (i32, Vec<u8>) {
            (0, Vec::new())
        }
        fn deliver_error(&mut self, _: &[u8]) -> (i32, Vec<u8>) {
            (0, Vec::new())
        }
        fn cancel_effect(&mut self, _: u32) -> (i32, Vec<u8>) {
            (0, Vec::new())
        }
        fn dispose(&mut self) -> (i32, Vec<u8>) {
            self.disposed.store(true, Ordering::SeqCst);
            (0, Vec::new())
        }
    }

    let mut actor = OptionBMockActor {
        load_called: Arc::clone(&load_called),
        disposed: Arc::clone(&disposed),
    };
    let mut broker = InProcessBrokerEngine::new();
    let transport = Arc::new(ClosureSsrTransport::new(|_| {
        SsrQueryOutcome::OkJson("{}".to_owned())
    }));
    let mut out = Vec::new();
    let report = stream_page(
        &bundle,
        &SsrRequest::new("/", ""),
        &mut actor,
        &mut broker,
        transport,
        &mut out,
    )
    .expect("Option B AOT stream must succeed without app.wir");

    assert!(!load_called.load(Ordering::SeqCst));
    assert!(disposed.load(Ordering::SeqCst));
    assert_eq!(report.chunks_flushed, 2);

    let html = String::from_utf8(out).unwrap();
    assert!(html.contains("AOT Option B Ready"));
    assert!(html.contains("href=\"/app.wasm\""));
    assert!(
        !html.contains("app.wir"),
        "Option B bundle must not preload missing app.wir"
    );

    // Fail-closed inverse: Option A engine (CAP_NEEDS_WIR) with missing wir_bytes must fail!
    let mut opt_a_actor = InProcessActorEngine::new();
    assert_ne!(opt_a_actor.capabilities_flags() & CAP_NEEDS_WIR, 0);
    let mut broker2 = InProcessBrokerEngine::new();
    let transport2 = Arc::new(ClosureSsrTransport::new(|_| {
        SsrQueryOutcome::OkJson("{}".to_owned())
    }));
    let mut out2 = Vec::new();
    let err = stream_page(
        &bundle,
        &SsrRequest::new("/", ""),
        &mut opt_a_actor,
        &mut broker2,
        transport2,
        &mut out2,
    )
    .expect_err("CAP_NEEDS_WIR without wir_bytes must fail closed");
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
}

#[test]
fn host_context_data_attrs_viewer_json_headers_and_history_watch() {
    let source = r#"
app "Host SSR Demo" {
  layout workspace;

  record Empty {}
  record Viewer { available: bool; principal: text; name: text; }
  record QueryIn { q: text; }
  record QueryOut { greeting: text; }

  capability get_session query(Empty)->Viewer;
  capability greet query(QueryIn)->QueryOut;

  actor main {
    uses get_session, greet;
    resource session: Viewer = get_session(Empty {});
    resource hello: QueryOut = greet(QueryIn { q: "hi" });

    view {
      <section>
        {#if has_value(session.data)}
          <p class="viewer">{value_or(session.data, Viewer { available: false, principal: "", name: "" }).name}</p>
        {/if}
        {#if has_value(hello.data)}
          <p class="greeting">{value_or(hello.data, QueryOut { greeting: "" }).greeting}</p>
        {/if}
      </section>
    }
  }
}
"#;
    let policy_json = r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {
    "Empty": {},
    "Viewer": { "available": "bool", "principal": "text", "name": "text" },
    "QueryIn": { "q": "text" },
    "QueryOut": { "greeting": "text" }
  },
  "providers": {
    "sess_host": { "transport": "host", "adapter": "session_info", "configuration": { "mode": "synthetic" } },
    "greet_api": { "transport": "json", "path": "/api/greet" }
  },
  "operations": {
    "get_session": {
      "kind": "query",
      "input": { "record": "Empty" },
      "output": { "record": "Viewer" },
      "binding": "sess_host"
    },
    "greet": {
      "kind": "query",
      "input": { "record": "QueryIn" },
      "output": { "record": "QueryOut" },
      "binding": "greet_api"
    }
  },
  "actors": {
    "main": { "reads": [], "uses": ["get_session", "greet"] }
  }
}"#;
    let policy = WodgetPolicy::from_json(policy_json).unwrap();
    let wb = compile_wasm(
        source,
        &policy,
        Profile::Legacy,
        &WasmEmitOptions {
            enable_ssr: true,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile host SSR app");
    let bundle = SsrBundle::from_wasm_bundle(&wb).unwrap();

    let seen_tenant = Arc::new(Mutex::new(None::<String>));
    let seen_clone = Arc::clone(&seen_tenant);
    let transport = Arc::new(ClosureSsrTransport::new(move |req: &SsrQueryRequest| {
        *seen_clone.lock().unwrap() = req.headers.get("x-host-tenant").cloned();
        SsrQueryOutcome::OkJson(json!({ "greeting": "Welcome from Host" }).to_string())
    }));

    let host = SsrHostContext::new()
        .with_viewer_json(
            json!({ "available": true, "principal": "user:example:alice", "name": "Alice Rivera" })
                .to_string(),
        )
        .with_html_data_attr("data-session-binding", "sb-tok-98765")
        .with_forward_header("X-Host-Tenant", "tenant-acme");

    let req = SsrRequest::new("/", "")
        .with_deadline_ms(1_000)
        .with_host(host);
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut out = Vec::new();
    let report = stream_page(&bundle, &req, &mut actor, &mut broker, transport, &mut out)
        .expect("stream host page");

    let html = String::from_utf8(out).unwrap();
    assert!(html.contains("data-session-binding=\"sb-tok-98765\""));
    assert!(html.contains("Alice Rivera"));
    assert!(html.contains("Welcome from Host"));
    assert_eq!(seen_tenant.lock().unwrap().as_deref(), Some("tenant-acme"));
    assert_eq!(report.host_ops_fulfilled, 1);
    assert_eq!(report.queries_completed, 1);
    assert_eq!(report.replay_entries_emitted, 2);

    // Also verify `parse_route_url` parity for `history_watch` (both array and object specs).
    let cfg = json!({
        "routes": [
            {
                "tag": "Item",
                "payload": true,
                "segments": [{ "literal": "items" }, { "field": "id" }],
                "query": {
                    "page": { "field": "page", "kind": "number" },
                    "live": { "field": "live", "kind": "bool" },
                    "q": { "field": "q", "kind": "text" }
                }
            }
        ],
        "fallback": "Home"
    });
    let parsed = parse_route_url(
        "/portal/",
        &cfg,
        "/portal/items/a%20b",
        "page=3&live=true&q=hi+there",
    );
    assert_eq!(
        parsed,
        json!({
            "route": {
                "tag": "Item",
                "value": { "id": "a b", "page": 3, "live": true, "q": "hi there" }
            }
        })
    );
    let fallback = parse_route_url("/portal/", &cfg, "/portal/unknown", "");
    assert_eq!(
        fallback,
        json!({ "route": { "tag": "Home", "value": null } })
    );
}

#[test]
fn fixture_ssr_transport_and_chunked_writer_work_end_to_end() {
    // Verify ChunkedWriter framing
    let mut buf = Vec::new();
    {
        let mut cw = ChunkedWriter::new(&mut buf);
        cw.write_all(b"hello").unwrap();
        cw.write_all(b" world!").unwrap();
        cw.finish().unwrap();
    }
    assert_eq!(decode_chunked_http_body(&buf), "hello world!");

    // Verify FixtureSsrTransport handles both /demo-api/* and /api/*
    let bundle = compile_catalog_bundle();
    let route = bundle.manifest.routes[0].clone();
    let fixture = FixtureSsrTransport::new();

    let demo_req = SsrQueryRequest {
        effect_id: 1,
        url: "/demo-api/list_companies".to_owned(),
        path: "/demo-api/list_companies".to_owned(),
        query: String::new(),
        method: "POST".to_owned(),
        headers: Default::default(),
        body: Some(
            json!({ "search": "", "sort": "name", "offset": 0, "icp": false })
                .to_string()
                .into_bytes(),
        ),
        route: route.clone(),
        origin: None,
        deadline_ms: 500,
    };
    let demo_out = fixture.execute_query(&demo_req);
    match demo_out {
        SsrQueryOutcome::OkJson(json_str) => {
            let v: Value = serde_json::from_str(&json_str).unwrap();
            assert!(!v["items"].as_array().unwrap().is_empty());
        }
        other => panic!("expected OkJson from /demo-api/list_companies, got {other:?}"),
    }

    let wire_req = SsrQueryRequest {
        effect_id: 2,
        url: "/api/companies".to_owned(),
        path: "/api/companies".to_owned(),
        query: String::new(),
        method: "GET".to_owned(),
        headers: Default::default(),
        body: None,
        route,
        origin: None,
        deadline_ms: 500,
    };
    let wire_out = fixture.execute_query(&wire_req);
    match wire_out {
        SsrQueryOutcome::OkJson(json_str) => {
            let v: Value = serde_json::from_str(&json_str).unwrap();
            assert!(v["items"].as_array().unwrap().len() == 1);
        }
        other => panic!("expected OkJson from /api/companies, got {other:?}"),
    }
    assert_eq!(fixture.request_count(), 2);

    // Non-POST on /demo-api/ must be rejected fail-closed.
    let bad_demo_req = SsrQueryRequest {
        effect_id: 3,
        url: "/demo-api/list_companies".to_owned(),
        path: "/demo-api/list_companies".to_owned(),
        query: String::new(),
        method: "GET".to_owned(),
        headers: Default::default(),
        body: None,
        route: bundle.manifest.routes[0].clone(),
        origin: None,
        deadline_ms: 500,
    };
    match fixture.execute_query(&bad_demo_req) {
        SsrQueryOutcome::Error { code, .. } => assert_eq!(code, "denied"),
        other => panic!("expected denied for GET /demo-api/, got {other:?}"),
    }
}

fn unique_test_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "wodget-ssr-reg-{label}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_bundle_to_dir(bundle: &SsrBundle, dir: &std::path::Path) {
    fs::write(dir.join("manifest.json"), &bundle.manifest_json).unwrap();
    fs::write(dir.join("app.css"), &bundle.app_css).unwrap();
    fs::write(dir.join("dom-shell.mjs"), &bundle.dom_shell_mjs).unwrap();
    if let Some(ref swap) = bundle.stream_swap_mjs {
        fs::write(dir.join("stream-swap.mjs"), swap).unwrap();
    }
    if let Some(ref wir) = bundle.wir_bytes {
        fs::write(dir.join("app.wir"), wir).unwrap();
    }
}

#[test]
fn explicit_empty_grant_tables_fail_closed_on_schema_v1() {
    let mut base = compile_catalog_bundle();
    base.manifest.schema_version = 1;
    base.manifest.actor_grants.clear();
    base.manifest.broker_declared.clear();
    base.manifest.broker_approved.clear();
    base.manifest_json = serde_json::to_string_pretty(&base.manifest).unwrap();

    let dir = unique_test_dir("empty-grants-v1");
    write_bundle_to_dir(&base, &dir);
    let loaded = SsrBundle::load_from_dir(&dir).expect("load schema_version 1 with empty grants");
    let _ = fs::remove_dir_all(&dir);

    assert!(
        loaded.has_explicit_grants,
        "explicit empty grant keys on schema_version 1 must set has_explicit_grants = true"
    );

    let hits = Arc::new(AtomicUsize::new(0));
    let hits_clone = Arc::clone(&hits);
    let transport = Arc::new(ClosureSsrTransport::new(move |_| {
        hits_clone.fetch_add(1, Ordering::SeqCst);
        SsrQueryOutcome::OkJson(json!({ "items": [] }).to_string())
    }));
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut out = Vec::new();
    let report = stream_page(
        &loaded,
        &SsrRequest::new("/", ""),
        &mut actor,
        &mut broker,
        transport,
        &mut out,
    )
    .expect("stream_page completes while denying unauthorized query");

    assert_eq!(hits.load(Ordering::SeqCst), 0);
    assert_eq!(report.queries_denied, 1);
    assert_eq!(report.queries_dispatched, 0);
}

#[test]
fn cross_actor_host_ops_and_viewer_operations_are_strictly_gated() {
    let mut bundle = compile_catalog_bundle();
    bundle.manifest.actor_count = 2;
    bundle.manifest.actor_host_ops = vec![
        vec!["get_session".to_owned(), "watch_route".to_owned()],
        vec![], // actor 1 has ZERO host op grants!
    ];
    bundle.manifest.host_ops.insert(
        "get_session".to_owned(),
        HostOpConfig {
            adapter: "session_info".to_owned(),
            kind: "query".to_owned(),
            configuration: None,
        },
    );
    bundle.manifest.host_ops.insert(
        "watch_route".to_owned(),
        HostOpConfig {
            adapter: "history_watch".to_owned(),
            kind: "stream".to_owned(),
            configuration: Some(json!({ "routes": [], "fallback": "Home" })),
        },
    );

    struct MultiEffectMockActor {
        effects: Vec<EffectIntent>,
        delivered: Arc<Mutex<Vec<u32>>>,
    }
    impl ActorEngine for MultiEffectMockActor {
        fn capabilities_flags(&self) -> u32 {
            CAP_SSR_HTML | CAP_HYDRATE
        }
        fn load_program(&mut self, _: &[u8]) -> i32 {
            0
        }
        fn set_dom_prefix(&mut self, _: &str) -> i32 {
            0
        }
        fn set_ssr_context(&mut self, _: &[u8]) -> i32 {
            0
        }
        fn mount_ssr(&mut self) -> (i32, Vec<u8>) {
            (
                0,
                encode_ssr_frame(
                    &[SsrChunk {
                        actor_idx: 0,
                        slot_id: "a0".to_owned(),
                        actor_name: "catalog".to_owned(),
                        html: "<p>Init</p>".to_owned(),
                    }],
                    &self.effects,
                    TelemetryStats::default(),
                ),
            )
        }
        fn deliver_response(&mut self, payload: &[u8]) -> (i32, Vec<u8>) {
            let eid = u32::from_le_bytes([payload[0], payload[1], payload[2], payload[3]]);
            self.delivered.lock().unwrap().push(eid);
            (0, encode_ssr_frame(&[], &[], TelemetryStats::default()))
        }
        fn deliver_tagged_response(&mut self, _: &[u8]) -> (i32, Vec<u8>) {
            (0, encode_ssr_frame(&[], &[], TelemetryStats::default()))
        }
        fn deliver_error(&mut self, _: &[u8]) -> (i32, Vec<u8>) {
            (0, encode_ssr_frame(&[], &[], TelemetryStats::default()))
        }
        fn cancel_effect(&mut self, _: u32) -> (i32, Vec<u8>) {
            (0, Vec::new())
        }
        fn dispose(&mut self) -> (i32, Vec<u8>) {
            (0, Vec::new())
        }
    }

    // 1. Actor 1 attempts actor 0's `session_info`, `history_watch`, and ungranted `host.current_viewer`;
    //    Actor 0 attempts `host.current_viewer` as OP_MUTATION!
    let delivered = Arc::new(Mutex::new(Vec::new()));
    let mut actor = MultiEffectMockActor {
        effects: vec![
            EffectIntent::Fetch {
                effect_id: 10,
                actor_idx: 1,
                op_kind: OP_QUERY,
                operation: "get_session".to_owned(),
                body_json: "{}".to_owned(),
            },
            EffectIntent::Fetch {
                effect_id: 11,
                actor_idx: 1,
                op_kind: OP_QUERY,
                operation: "watch_route".to_owned(),
                body_json: "{}".to_owned(),
            },
            EffectIntent::Fetch {
                effect_id: 12,
                actor_idx: 1,
                op_kind: OP_QUERY,
                operation: "host.current_viewer".to_owned(),
                body_json: "{}".to_owned(),
            },
            EffectIntent::Fetch {
                effect_id: 13,
                actor_idx: 0,
                op_kind: OP_MUTATION,
                operation: "host.current_viewer".to_owned(),
                body_json: "{}".to_owned(),
            },
        ],
        delivered: Arc::clone(&delivered),
    };
    let mut broker = InProcessBrokerEngine::new();
    let transport = Arc::new(ClosureSsrTransport::new(|_| {
        SsrQueryOutcome::OkJson("{}".to_owned())
    }));
    let req = SsrRequest::new("/", "").with_host(
        SsrHostContext::new()
            .with_viewer_json(json!({ "principal": "user:secret" }).to_string())
            .with_viewer_operation("host.current_viewer"),
    );
    let mut out = Vec::new();
    let report = stream_page(&bundle, &req, &mut actor, &mut broker, transport, &mut out).unwrap();

    assert!(
        delivered.lock().unwrap().is_empty(),
        "unauthorized cross-actor host ops and mutation current_viewer must NEVER be fulfilled"
    );
    assert_eq!(report.host_ops_fulfilled, 0);
    assert_eq!(report.queries_denied, 3);
    assert_eq!(report.mutations_deferred, 1);

    // 2. When a configured `viewer_operations` entry HAS an approved brokered query route and `viewer_json` is None,
    //    it must fall through to the brokered query transport instead of silently skipping!
    let mut viewer_bundle = compile_catalog_bundle();
    let list_slot = viewer_bundle.manifest.op_to_slot["list_items"];
    viewer_bundle
        .manifest
        .op_to_slot
        .insert("host.current_viewer".to_owned(), list_slot);
    if let Some(ag) = viewer_bundle
        .manifest
        .actor_grants
        .iter_mut()
        .find(|ag| ag.operation == "list_items")
    {
        ag.operation = "host.current_viewer".to_owned();
    }
    let delivered2 = Arc::new(Mutex::new(Vec::new()));
    let mut actor2 = MultiEffectMockActor {
        effects: vec![EffectIntent::Fetch {
            effect_id: 20,
            actor_idx: 0,
            op_kind: OP_QUERY,
            operation: "host.current_viewer".to_owned(),
            body_json: r#"{"filter":""}"#.to_owned(),
        }],
        delivered: Arc::clone(&delivered2),
    };
    let transport_hits = Arc::new(AtomicUsize::new(0));
    let hits_c = Arc::clone(&transport_hits);
    let transport2 = Arc::new(ClosureSsrTransport::new(move |_| {
        hits_c.fetch_add(1, Ordering::SeqCst);
        SsrQueryOutcome::OkJson(json!({ "items": [] }).to_string())
    }));
    let mut broker2 = InProcessBrokerEngine::new();
    let mut out2 = Vec::new();
    let report2 = stream_page(
        &viewer_bundle,
        &SsrRequest::new("/", "")
            .with_deadline_ms(1_000)
            .with_host(SsrHostContext::new().with_viewer_operation("host.current_viewer")),
        &mut actor2,
        &mut broker2,
        transport2,
        &mut out2,
    )
    .unwrap();

    assert_eq!(transport_hits.load(Ordering::SeqCst), 1);
    assert_eq!(report2.queries_dispatched, 1);
    assert_eq!(report2.queries_completed, 1);
    assert_eq!(*delivered2.lock().unwrap(), vec![20]);

    // 3. When an authorized `viewer_operations` entry HAS `viewer_json`, it fulfills directly without calling transport.
    let delivered3 = Arc::new(Mutex::new(Vec::new()));
    let mut actor3 = MultiEffectMockActor {
        effects: vec![EffectIntent::Fetch {
            effect_id: 21,
            actor_idx: 0,
            op_kind: OP_QUERY,
            operation: "host.current_viewer".to_owned(),
            body_json: r#"{"filter":""}"#.to_owned(),
        }],
        delivered: Arc::clone(&delivered3),
    };
    let transport_hits3 = Arc::new(AtomicUsize::new(0));
    let hits_c3 = Arc::clone(&transport_hits3);
    let transport3 = Arc::new(ClosureSsrTransport::new(move |_| {
        hits_c3.fetch_add(1, Ordering::SeqCst);
        SsrQueryOutcome::OkJson(json!({ "items": [] }).to_string())
    }));
    let mut broker3 = InProcessBrokerEngine::new();
    let mut out3 = Vec::new();
    let report3 = stream_page(
        &viewer_bundle,
        &SsrRequest::new("/", "").with_host(
            SsrHostContext::new()
                .with_viewer_json(json!({ "items": [] }).to_string())
                .with_viewer_operation("host.current_viewer"),
        ),
        &mut actor3,
        &mut broker3,
        transport3,
        &mut out3,
    )
    .unwrap();

    assert_eq!(transport_hits3.load(Ordering::SeqCst), 0);
    assert_eq!(report3.host_ops_fulfilled, 1);
    assert_eq!(*delivered3.lock().unwrap(), vec![21]);
}

#[test]
fn mid_stream_write_error_unconditionally_disposes_broker_and_actor() {
    let bundle = compile_catalog_bundle();
    let actor_disposed = Arc::new(AtomicUsize::new(0));
    let broker_disposed = Arc::new(AtomicUsize::new(0));

    struct CountingActor {
        inner: InProcessActorEngine,
        disposed: Arc<AtomicUsize>,
    }
    impl ActorEngine for CountingActor {
        fn capabilities_flags(&self) -> u32 {
            self.inner.capabilities_flags()
        }
        fn load_program(&mut self, wir_bytes: &[u8]) -> i32 {
            self.inner.load_program(wir_bytes)
        }
        fn set_dom_prefix(&mut self, prefix: &str) -> i32 {
            self.inner.set_dom_prefix(prefix)
        }
        fn set_ssr_context(&mut self, ctx_bytes: &[u8]) -> i32 {
            self.inner.set_ssr_context(ctx_bytes)
        }
        fn mount_ssr(&mut self) -> (i32, Vec<u8>) {
            self.inner.mount_ssr()
        }
        fn deliver_response(&mut self, payload: &[u8]) -> (i32, Vec<u8>) {
            self.inner.deliver_response(payload)
        }
        fn deliver_tagged_response(&mut self, payload: &[u8]) -> (i32, Vec<u8>) {
            self.inner.deliver_tagged_response(payload)
        }
        fn deliver_error(&mut self, payload: &[u8]) -> (i32, Vec<u8>) {
            self.inner.deliver_error(payload)
        }
        fn cancel_effect(&mut self, effect_id: u32) -> (i32, Vec<u8>) {
            self.inner.cancel_effect(effect_id)
        }
        fn dispose(&mut self) -> (i32, Vec<u8>) {
            self.disposed.fetch_add(1, Ordering::SeqCst);
            self.inner.dispose()
        }
    }

    struct DisposeRecordingBroker {
        inner: InProcessBrokerEngine,
        disposed: Arc<AtomicUsize>,
    }
    impl BrokerEngine for DisposeRecordingBroker {
        fn init(&mut self, payload: &[u8]) -> i32 {
            self.inner.init(payload)
        }
        fn check_plan(&mut self, payload: &[u8]) -> i32 {
            self.inner.check_plan(payload)
        }
        fn step(&mut self, payload: &[u8]) -> (i32, Vec<u8>) {
            if payload.len() >= 2 && payload[0] == 0 && payload[1] == CMD_DISPOSE {
                self.disposed.fetch_add(1, Ordering::SeqCst);
            }
            self.inner.step(payload)
        }
    }

    // Writer succeeds on Chunk 1, then fails with BrokenPipe on Chunk 2!
    struct FailOnSecondWrite {
        writes: usize,
    }
    impl Write for FailOnSecondWrite {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.writes += 1;
            if self.writes >= 2 {
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, "client gone"));
            }
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let mut actor = CountingActor {
        inner: InProcessActorEngine::new(),
        disposed: Arc::clone(&actor_disposed),
    };
    let mut broker = DisposeRecordingBroker {
        inner: InProcessBrokerEngine::new(),
        disposed: Arc::clone(&broker_disposed),
    };
    let transport = Arc::new(ClosureSsrTransport::new(|_| {
        SsrQueryOutcome::OkJson(json!({ "items": [] }).to_string())
    }));
    let mut failing_writer = FailOnSecondWrite { writes: 0 };

    let err = stream_page(
        &bundle,
        &SsrRequest::new("/", "").with_deadline_ms(1_000),
        &mut actor,
        &mut broker,
        transport,
        &mut failing_writer,
    )
    .expect_err("mid-stream write failure must propagate error");

    assert_eq!(err.kind(), io::ErrorKind::BrokenPipe);
    assert_eq!(
        actor_disposed.load(Ordering::SeqCst),
        1,
        "actor.dispose() must run unconditionally on early error"
    );
    assert_eq!(
        broker_disposed.load(Ordering::SeqCst),
        1,
        "broker.dispose() must run unconditionally on early error"
    );
}

#[test]
fn tampered_third_party_origin_and_grant_plan_mismatch_are_rejected() {
    // 1. Tampered third-party origin not in `manifest.origins` (even if `route.plan.origin` is set to 2!)
    let mut b1 = compile_catalog_bundle();
    let slot = b1.manifest.op_to_slot["list_items"];
    b1.manifest.routes[slot].origin = Some("https://evil.example".to_owned());
    b1.manifest.routes[slot].plan.origin = 2;
    let hits1 = Arc::new(AtomicUsize::new(0));
    let h1 = Arc::clone(&hits1);
    let t1 = Arc::new(ClosureSsrTransport::new(move |_| {
        h1.fetch_add(1, Ordering::SeqCst);
        SsrQueryOutcome::OkJson(json!({ "items": [] }).to_string())
    }));
    let mut a1 = InProcessActorEngine::new();
    let mut br1 = InProcessBrokerEngine::new();
    let mut out1 = Vec::new();
    let r1 = stream_page(
        &b1,
        &SsrRequest::new("/", ""),
        &mut a1,
        &mut br1,
        t1,
        &mut out1,
    )
    .unwrap();
    assert_eq!(hits1.load(Ordering::SeqCst), 0);
    assert_eq!(r1.queries_denied, 1);

    // 2. Tampered origin table mapping third-party origin to id < 2 (ORIGIN_SAME = 1)
    let mut b2 = compile_catalog_bundle();
    let slot2 = b2.manifest.op_to_slot["list_items"];
    b2.manifest.routes[slot2].origin = Some("https://api.example".to_owned());
    b2.manifest
        .origins
        .insert("https://api.example".to_owned(), 1);
    let hits2 = Arc::new(AtomicUsize::new(0));
    let h2 = Arc::clone(&hits2);
    let t2 = Arc::new(ClosureSsrTransport::new(move |_| {
        h2.fetch_add(1, Ordering::SeqCst);
        SsrQueryOutcome::OkJson(json!({ "items": [] }).to_string())
    }));
    let mut a2 = InProcessActorEngine::new();
    let mut br2 = InProcessBrokerEngine::new();
    let mut out2 = Vec::new();
    let r2 = stream_page(
        &b2,
        &SsrRequest::new("/", ""),
        &mut a2,
        &mut br2,
        t2,
        &mut out2,
    )
    .unwrap();
    assert_eq!(hits2.load(Ordering::SeqCst), 0);
    assert_eq!(r2.queries_denied, 1);

    // 3. Tampered `grant.kind != 0` or `route.slot != route_slot` rejected before dispatch!
    let mut b3 = compile_catalog_bundle();
    let slot3 = b3.manifest.op_to_slot["list_items"];
    b3.manifest.routes[slot3].slot = slot3 + 99;
    let hits3 = Arc::new(AtomicUsize::new(0));
    let h3 = Arc::clone(&hits3);
    let t3 = Arc::new(ClosureSsrTransport::new(move |_| {
        h3.fetch_add(1, Ordering::SeqCst);
        SsrQueryOutcome::OkJson(json!({ "items": [] }).to_string())
    }));
    let mut a3 = InProcessActorEngine::new();
    let mut br3 = InProcessBrokerEngine::new();
    let mut out3 = Vec::new();
    let r3 = stream_page(
        &b3,
        &SsrRequest::new("/", ""),
        &mut a3,
        &mut br3,
        t3,
        &mut out3,
    )
    .unwrap();
    assert_eq!(hits3.load(Ordering::SeqCst), 0);
    assert_eq!(r3.queries_denied, 1);
}

#[test]
fn provider_neutral_trust_modes_are_denied_or_deferred() {
    for (trust, expect_denied, expect_deferred) in [
        ("confined_adapter", 1usize, 0usize),
        ("confined_wasm", 0, 1),
        ("trusted_host", 0, 1),
    ] {
        let mut bundle = compile_catalog_bundle();
        bundle.manifest.capabilities.approved = vec![CapabilityBindingEntry {
            binding: "catalog_api".to_owned(),
            operations: vec!["list_items".to_owned()],
            actors: vec!["catalog".to_owned()],
            trust: trust.to_owned(),
            transport: "neutral".to_owned(),
            source_digest: None,
            binding_digest: None,
            allowed_imports: Vec::new(),
        }];
        let hits = Arc::new(AtomicUsize::new(0));
        let hc = Arc::clone(&hits);
        let transport = Arc::new(ClosureSsrTransport::new(move |_| {
            hc.fetch_add(1, Ordering::SeqCst);
            SsrQueryOutcome::OkJson(json!({ "items": [] }).to_string())
        }));
        let mut actor = InProcessActorEngine::new();
        let mut broker = InProcessBrokerEngine::new();
        let mut out = Vec::new();
        let report = stream_page(
            &bundle,
            &SsrRequest::new("/", ""),
            &mut actor,
            &mut broker,
            transport,
            &mut out,
        )
        .unwrap();

        assert_eq!(
            hits.load(Ordering::SeqCst),
            0,
            "trust={trust} must NEVER reach direct SSR transport"
        );
        assert_eq!(report.queries_denied, expect_denied, "trust={trust}");
        assert_eq!(report.queries_deferred, expect_deferred, "trust={trust}");
        assert_eq!(report.queries_dispatched, 0, "trust={trust}");
    }

    // Also verify `route.transport == Some("neutral")` and `route.local_only` defer even without special trust
    let mut neutral_bundle = compile_catalog_bundle();
    let slot = neutral_bundle.manifest.op_to_slot["list_items"];
    neutral_bundle.manifest.routes[slot].transport = Some("neutral".to_owned());
    let hits = Arc::new(AtomicUsize::new(0));
    let hc = Arc::clone(&hits);
    let transport = Arc::new(ClosureSsrTransport::new(move |_| {
        hc.fetch_add(1, Ordering::SeqCst);
        SsrQueryOutcome::OkJson(json!({ "items": [] }).to_string())
    }));
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut out = Vec::new();
    let report = stream_page(
        &neutral_bundle,
        &SsrRequest::new("/", ""),
        &mut actor,
        &mut broker,
        transport,
        &mut out,
    )
    .unwrap();
    assert_eq!(hits.load(Ordering::SeqCst), 0);
    assert_eq!(report.queries_deferred, 1);
    assert_eq!(report.queries_dispatched, 0);
}

#[test]
fn crlf_rejected_in_asset_mime_and_host_headers_and_blocked_on_third_party_origins() {
    // 1. CRLF in asset.mime rejected during `SsrBundle::load_from_dir`
    let base = compile_catalog_bundle();
    let dir = unique_test_dir("crlf-mime");
    write_bundle_to_dir(&base, &dir);
    fs::write(dir.join("logo.txt"), b"ok").unwrap();
    let mut raw_manifest: Value = serde_json::from_str(&base.manifest_json).unwrap();
    raw_manifest["assets"] = json!({
        "logo": {
            "path": "./logo.txt",
            "kind": "image",
            "mime": "image/png\r\nSet-Cookie: pwn=1",
            "bytes": 2,
            "sha256": "00",
            "licenses": []
        }
    });
    fs::write(
        dir.join("manifest.json"),
        serde_json::to_string_pretty(&raw_manifest).unwrap(),
    )
    .unwrap();
    let err = SsrBundle::load_from_dir(&dir).expect_err("CRLF in asset.mime must be rejected");
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);

    // 2. SsrHostContext rejects/ignores CRLF & NUL headers and reserved/invalid HTML data attrs
    let ctx = SsrHostContext::new()
        .with_forward_header("X-Good", "ok-value")
        .with_forward_header("X-Bad-Val", "ok\r\nX-Injected: 1")
        .with_forward_header("X-Bad\nName", "ok")
        .with_forward_header("X-Nul", "a\0b")
        .with_html_data_attr("data-host-binding", "ok-token")
        .with_html_data_attr("data-wodget-manifest", "spoofed")
        .with_html_data_attr("data-app-base", "/evil/")
        .with_html_data_attr("onclick", "alert(1)")
        .with_html_data_attr("data-bad-val", "bad\nval");
    assert_eq!(ctx.forward_headers.len(), 1);
    assert_eq!(
        ctx.forward_headers.get("x-good").map(String::as_str),
        Some("ok-value")
    );
    assert_eq!(ctx.html_data_attrs.len(), 1);
    assert_eq!(
        ctx.html_data_attrs
            .get("data-host-binding")
            .map(String::as_str),
        Some("ok-token")
    );
    assert!(
        SsrHostContext::new()
            .try_with_forward_header("X-Evil", "val\r\nInjected: 1")
            .is_err()
    );
    assert!(
        SsrHostContext::new()
            .try_with_html_data_attr("data-wodget-autostart", "false")
            .is_err()
    );
    assert!(
        SsrHostContext::new()
            .try_with_html_data_attr("onload", "evil()")
            .is_err()
    );

    // 3. `forward_headers` MUST NOT be copied to approved third-party origins!
    let mut tp_bundle = compile_catalog_bundle();
    let slot = tp_bundle.manifest.op_to_slot["list_items"];
    tp_bundle
        .manifest
        .origins
        .insert("https://partner.example".to_owned(), 2);
    tp_bundle.manifest.routes[slot].origin = Some("https://partner.example".to_owned());
    tp_bundle.manifest.routes[slot].plan.origin = 2;

    let seen_headers: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let seen_c = Arc::clone(&seen_headers);
    let transport = Arc::new(ClosureSsrTransport::new(move |req: &SsrQueryRequest| {
        *seen_c.lock().unwrap() = req.headers.keys().cloned().collect();
        SsrQueryOutcome::OkJson(json!({ "items": [] }).to_string())
    }));
    let req = SsrRequest::new("/", "").with_deadline_ms(1_000).with_host(
        SsrHostContext::new().with_forward_header("Authorization", "Bearer secret-token"),
    );
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut out = Vec::new();
    let report = stream_page(
        &tp_bundle,
        &req,
        &mut actor,
        &mut broker,
        transport,
        &mut out,
    )
    .unwrap();
    assert_eq!(report.queries_completed, 1);
    assert!(
        !seen_headers
            .lock()
            .unwrap()
            .iter()
            .any(|k| k == "authorization"),
        "forward_headers must NEVER leak to third-party origins"
    );
}

#[test]
fn lazy_chunked_writer_returns_500_on_pre_chunk1_error_and_head_and_empty_write_work() {
    // 1. Pre-Chunk-1 failure (missing `wir_bytes` for InProcessActorEngine) returns HTTP 500, NOT 200 chunked!
    let mut broken = with_dummy_http_runtimes(compile_catalog_bundle());
    broken.wir_bytes = None;
    let port = 8080u16;
    let mut req_500 = Cursor::new(format!(
        "GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    ));
    let mut raw_500 = Vec::new();
    handle_http_bytes(
        Arc::new(broken),
        port,
        SsrServerOptions::static_only(250),
        &mut req_500,
        &mut raw_500,
    )
    .unwrap();
    let resp_500 = String::from_utf8(raw_500).unwrap();
    assert!(
        resp_500.starts_with("HTTP/1.1 500 Internal Server Error\r\n"),
        "pre-Chunk-1 error must return 500, got:\n{resp_500}"
    );
    assert!(!resp_500.contains("Transfer-Encoding: chunked"));

    // 2. HEAD / returns 200 OK with empty body, `Cache-Control: private, no-store`,
    //    and omits `Content-Length` instead of lying with `Content-Length: 0`.
    let good = Arc::new(with_dummy_http_runtimes(compile_catalog_bundle()));
    let mut req_head = Cursor::new(format!(
        "HEAD / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    ));
    let mut raw_head = Vec::new();
    handle_http_bytes(
        Arc::clone(&good),
        port,
        SsrServerOptions::static_only(250),
        &mut req_head,
        &mut raw_head,
    )
    .unwrap();
    let head_str = String::from_utf8(raw_head).unwrap();
    assert!(head_str.starts_with("HTTP/1.1 200 OK\r\n"), "{head_str}");
    assert!(head_str.contains("Cache-Control: private, no-store\r\n"));
    assert!(
        !head_str.contains("Content-Length:"),
        "streamed HEAD / must omit Content-Length rather than advertising 0: {head_str}"
    );
    let (_, head_body) = head_str.split_once("\r\n\r\n").unwrap();
    assert!(head_body.is_empty(), "HEAD response must have empty body");

    // 3. ChunkedWriter::write(&[]) must emit 0 bytes (never premature 0\r\n\r\n!)
    let mut cw_empty_buf = Vec::new();
    {
        let mut cw = ChunkedWriter::new(&mut cw_empty_buf);
        assert_eq!(cw.write(&[]).unwrap(), 0);
    }
    assert!(
        cw_empty_buf.is_empty(),
        "empty write must not emit chunk framing"
    );
    let mut cw_buf = Vec::new();
    {
        let mut cw = ChunkedWriter::new(&mut cw_buf);
        assert_eq!(cw.write(&[]).unwrap(), 0);
        cw.write_all(b"abc").unwrap();
        cw.finish().unwrap();
    }
    assert_eq!(decode_chunked_http_body(&cw_buf), "abc");
}

#[test]
fn wir_profile_mismatch_and_u64_max_deadline_and_parse_route_url_parity() {
    // 1. WIR profile mismatch rejected in `stream_page` AND `SsrBundle::load_from_dir`
    let mut mismatch = compile_catalog_bundle();
    mismatch.manifest.value_profile = ValueProfile::Complete;
    mismatch.manifest_json = serde_json::to_string_pretty(&mismatch.manifest).unwrap();
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let transport = Arc::new(ClosureSsrTransport::new(|_| {
        SsrQueryOutcome::OkJson("{}".to_owned())
    }));
    let mut out = Vec::new();
    let err = stream_page(
        &mismatch,
        &SsrRequest::new("/", ""),
        &mut actor,
        &mut broker,
        transport,
        &mut out,
    )
    .expect_err("WIR profile mismatch must fail closed");
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);

    let dir = unique_test_dir("wir-profile-mismatch");
    write_bundle_to_dir(&mismatch, &dir);
    let load_err =
        SsrBundle::load_from_dir(&dir).expect_err("load_from_dir must reject WIR profile mismatch");
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(load_err.kind(), io::ErrorKind::InvalidData);

    // 2. `u64::MAX` deadline clamps safely without panicking!
    let good = compile_catalog_bundle();
    let mut actor2 = InProcessActorEngine::new();
    let mut broker2 = InProcessBrokerEngine::new();
    let transport2 = Arc::new(ClosureSsrTransport::new(|_| {
        SsrQueryOutcome::OkJson(json!({ "items": [] }).to_string())
    }));
    let mut out2 = Vec::new();
    let req_max = SsrRequest::new("/", "").with_deadline_ms(u64::MAX);
    let report = stream_page(
        &good,
        &req_max,
        &mut actor2,
        &mut broker2,
        transport2,
        &mut out2,
    )
    .expect("u64::MAX deadline must not panic");
    assert_eq!(report.queries_completed, 1);

    // 3. `parse_route_url` parity: whole-segment invalid %XX fallback, lossy query UTF-8, empty fallback ""
    let cfg = json!({
        "routes": [
            {
                "tag": "Item",
                "payload": true,
                "segments": [{ "literal": "items" }, { "field": "id" }],
                "query": {
                    "q": { "field": "q", "kind": "text" }
                }
            }
        ],
        "fallback": ""
    });
    let parsed = parse_route_url("/", &cfg, "/items/a%20b%ZZ", "q=hi%FFthere");
    assert_eq!(
        parsed["route"]["value"]["id"],
        Value::String("a%20b%ZZ".to_owned()),
        "invalid %XX in path segment must keep entire raw segment unchanged matching JS decodeURIComponent"
    );
    assert_eq!(
        parsed["route"]["value"]["q"],
        Value::String("hi\u{FFFD}there".to_owned()),
        "invalid UTF-8 in query param must decode lossily matching JS URLSearchParams"
    );
    let empty_fb = parse_route_url("/", &cfg, "/no-match", "");
    assert_eq!(
        empty_fb,
        json!({ "route": null }),
        "empty fallback string must be treated as None matching JS truthiness"
    );
}

#[test]
fn ssr_out_of_order_concurrent_identical_queries_emit_effect_ids_in_completion_order() {
    let source = r#"
app "Out-Of-Order Identical Replay" {
  layout shell;

  record SlotReq { key: text; }
  record SlotRes { label: text; }

  capability fetch_slot query(SlotReq)->SlotRes;

  actor dual {
    uses fetch_slot;
    resource first: SlotRes = fetch_slot(SlotReq { key: "same" });
    resource second: SlotRes = fetch_slot(SlotReq { key: "same" });

    view {
      <section class="dual">
        <p class="slot-first">
          {#if has_value(first.data)}
            {value_or(first.data, SlotRes { label: "" }).label}
          {:else}
            Loading first
          {/if}
        </p>
        <p class="slot-second">
          {#if has_value(second.data)}
            {value_or(second.data, SlotRes { label: "" }).label}
          {:else}
            Loading second
          {/if}
        </p>
      </section>
    }
  }
}
"#;
    let policy_json = r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {
    "SlotReq": { "key": "text" },
    "SlotRes": { "label": "text" }
  },
  "providers": {
    "slot_api": { "transport": "json", "path": "/api/slot" }
  },
  "operations": {
    "fetch_slot": {
      "kind": "query",
      "input": { "record": "SlotReq" },
      "output": { "record": "SlotRes" },
      "binding": "slot_api"
    }
  },
  "actors": {
    "dual": { "reads": [], "uses": ["fetch_slot"] }
  }
}"#;
    let policy = WodgetPolicy::from_json(policy_json).unwrap();
    let wasm_bundle = compile_wasm(
        source,
        &policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            ..WasmEmitOptions::default()
        },
    )
    .unwrap();
    let bundle = SsrBundle::from_wasm_bundle(&wasm_bundle).unwrap();

    // Deterministically force effect_id 1 (first resource) to wait until
    // effect_id 2 (second resource) has signaled completion, independent of
    // OS thread scheduling order!
    let (second_done_tx, second_done_rx) = mpsc::channel::<()>();
    let second_done_tx = Mutex::new(Some(second_done_tx));
    let second_done_rx = Mutex::new(second_done_rx);

    let transport = Arc::new(ClosureSsrTransport::new(move |req: &SsrQueryRequest| {
        if req.effect_id == 1 {
            let _ = second_done_rx
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(2));
            thread::sleep(Duration::from_millis(30));
            SsrQueryOutcome::OkJson(json!({ "label": "First-Slow" }).to_string())
        } else {
            if let Some(tx) = second_done_tx.lock().unwrap().take() {
                let _ = tx.send(());
            }
            SsrQueryOutcome::OkJson(json!({ "label": "Second-Fast" }).to_string())
        }
    }));

    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut out = Vec::new();
    let req = SsrRequest::new("/", "").with_deadline_ms(2_000);
    let report = stream_page(&bundle, &req, &mut actor, &mut broker, transport, &mut out).unwrap();
    assert_eq!(report.queries_dispatched, 2);
    assert_eq!(report.queries_completed, 2);
    assert_eq!(report.replay_entries_emitted, 2);

    let html = String::from_utf8(out).unwrap();
    let mut replay_entries: Vec<Value> = Vec::new();
    let marker = "type=\"application/json\" data-wodget-replay=\"";
    let mut search = html.as_str();
    while let Some(pos) = search.find(marker) {
        let rest = &search[pos..];
        let gt = rest.find('>').unwrap();
        let end = rest[gt + 1..].find("</script>").unwrap();
        let raw_json = &rest[gt + 1..gt + 1 + end];
        let parsed: Value = serde_json::from_str(raw_json).unwrap();
        if let Some(arr) = parsed.as_array() {
            replay_entries.extend(arr.iter().cloned());
        } else {
            replay_entries.push(parsed);
        }
        search = &rest[gt + 1 + end + "</script>".len()..];
    }

    assert_eq!(replay_entries.len(), 2);
    let id0 = replay_entries[0]["effect_id"]
        .as_u64()
        .expect("replay entry 0 must include numeric effect_id");
    let id1 = replay_entries[1]["effect_id"]
        .as_u64()
        .expect("replay entry 1 must include numeric effect_id");
    assert_ne!(
        id0, id1,
        "concurrent resources must have distinct effect_ids"
    );
    assert!(
        id0 > id1,
        "second resource (higher effect_id={id0}) completed first and must appear first in replay order (before effect_id={id1})"
    );
    assert!(
        replay_entries[0]["payload"]
            .as_str()
            .unwrap()
            .contains("Second-Fast")
    );
    assert!(
        replay_entries[1]["payload"]
            .as_str()
            .unwrap()
            .contains("First-Slow")
    );

    // Final swap template must place each response in its own slot (not swapped!)
    let last_tpl_pos = html.rfind("<template data-wodget-swap=\"a0\"").unwrap();
    let final_tpl = &html[last_tpl_pos..];
    assert!(final_tpl.contains("<p class=\"slot-first\">First-Slow</p>"));
    assert!(final_tpl.contains("<p class=\"slot-second\">Second-Fast</p>"));
}

#[test]
fn ssr_enforces_route_response_bytes_on_complete_json_and_tagged_responses() {
    // 1. Complete-profile JSON query returning 1,100,046 bytes against 1,048,576-byte route limit
    let source = r#"
app "Budget Enforcement" {
  layout shell;

  record Req { q: text; }
  record Res { blob: text; }

  capability load_blob query(Req)->Res;

  actor viewer {
    uses load_blob;
    resource data: Res = load_blob(Req { q: "big" });

    view {
      <section>
        {#if has_value(data.error)}
          <p class="err">Budget error</p>
        {:else}
          {#if has_value(data.data)}
            <p class="ok">Loaded</p>
          {:else}
            <p class="loading">Loading</p>
          {/if}
        {/if}
      </section>
    }
  }
}
"#;
    let policy_json = r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {
    "Req": { "q": "text" },
    "Res": { "blob": "text" }
  },
  "providers": {
    "blob_api": { "transport": "json", "path": "/api/blob" }
  },
  "operations": {
    "load_blob": {
      "kind": "query",
      "input": { "record": "Req" },
      "output": { "record": "Res" },
      "binding": "blob_api"
    }
  },
  "actors": {
    "viewer": { "reads": [], "uses": ["load_blob"] }
  }
}"#;
    let policy = WodgetPolicy::from_json(policy_json).unwrap();
    let wasm_bundle = compile_wasm(
        source,
        &policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            value_profile: Some(ValueProfile::Complete),
            ..WasmEmitOptions::default()
        },
    )
    .unwrap();
    let bundle = SsrBundle::from_wasm_bundle(&wasm_bundle).unwrap();
    assert_eq!(bundle.manifest.routes[0].response_bytes, 1_048_576);

    let prefix = "{\"blob\":\"";
    let suffix = "\"}";
    let oversized_len = 1_100_046;
    let oversized_json = format!(
        "{prefix}{}{suffix}",
        "x".repeat(oversized_len - prefix.len() - suffix.len())
    );
    assert_eq!(oversized_json.len(), oversized_len);

    let payload_for_closure = oversized_json.clone();
    let transport = Arc::new(ClosureSsrTransport::new(move |_| {
        SsrQueryOutcome::OkJson(payload_for_closure.clone())
    }));
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut out = Vec::new();
    let report = stream_page(
        &bundle,
        &SsrRequest::new("/", "").with_deadline_ms(2_000),
        &mut actor,
        &mut broker,
        transport,
        &mut out,
    )
    .unwrap();
    assert_eq!(report.queries_dispatched, 1);
    assert_eq!(report.queries_completed, 1);

    let html = String::from_utf8(out).unwrap();
    assert!(
        html.len() < 100_000,
        "oversized response must NOT be embedded in streamed HTML or replay JSON (got {} bytes)",
        html.len()
    );
    assert!(
        html.contains("<p class=\"err\">Budget error</p>"),
        "actor must receive budget error state: {html}"
    );
    assert!(
        html.contains("\"kind\":\"error\"") && html.contains("\"code\":\"budget\""),
        "replay JSON must record budget error without oversized payload: {html}"
    );

    // 2. Tagged response exceeding a small configured route.response_bytes limit
    let mut tagged_bundle = bundle.clone();
    tagged_bundle.manifest.routes[0].response_bytes = 64;
    let tagged_transport = Arc::new(ClosureSsrTransport::new(|_| SsrQueryOutcome::Tagged {
        variant: "ok".to_owned(),
        raw_json: format!("{{\"blob\":\"{}\"}}", "y".repeat(256)),
    }));
    let mut actor2 = InProcessActorEngine::new();
    let mut broker2 = InProcessBrokerEngine::new();
    let mut out2 = Vec::new();
    let report2 = stream_page(
        &tagged_bundle,
        &SsrRequest::new("/", "").with_deadline_ms(2_000),
        &mut actor2,
        &mut broker2,
        tagged_transport,
        &mut out2,
    )
    .unwrap();
    assert_eq!(report2.queries_dispatched, 1);
    assert_eq!(report2.queries_completed, 1);
    let html2 = String::from_utf8(out2).unwrap();
    assert!(!html2.contains("yyyyyyyyyyyyyyyy"));
    assert!(html2.contains("<p class=\"err\">Budget error</p>"));
    assert!(html2.contains("\"kind\":\"error\"") && html2.contains("\"code\":\"budget\""));
}

#[test]
fn ssr_server_and_stream_page_reject_csr_only_bundles() {
    let policy = WodgetPolicy::from_json(CATALOG_APP_POLICY).unwrap();
    let csr_wasm = compile_wasm(
        CATALOG_APP_SOURCE,
        &policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: false,
            ..WasmEmitOptions::default()
        },
    )
    .unwrap();
    let csr_bundle = Arc::new(SsrBundle::from_wasm_bundle(&csr_wasm).unwrap());
    assert!(!csr_bundle.supports_ssr_streaming());

    let val_err = csr_bundle
        .validate_ssr_compatible()
        .expect_err("CSR-only bundle must fail SSR compatibility validation");
    assert_eq!(val_err.kind(), io::ErrorKind::InvalidInput);
    assert!(
        val_err.to_string().contains("--enable-ssr"),
        "error should advise --enable-ssr: {val_err}"
    );

    // stream_page rejects CSR-only bundles before writing any bytes
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let transport = Arc::new(ClosureSsrTransport::new(|_| {
        SsrQueryOutcome::OkJson("{}".to_owned())
    }));
    let mut out = Vec::new();
    let sp_err = stream_page(
        &csr_bundle,
        &SsrRequest::new("/", ""),
        &mut actor,
        &mut broker,
        transport,
        &mut out,
    )
    .expect_err("stream_page must reject CSR-only bundle");
    assert_eq!(sp_err.kind(), io::ErrorKind::InvalidInput);
    assert!(out.is_empty());

    // handle_http_bytes rejects CSR-only bundles
    let mut req_cur = Cursor::new(b"GET / HTTP/1.1\r\nHost: 127.0.0.1:8080\r\n\r\n".to_vec());
    let mut resp_buf = Vec::new();
    let http_err = handle_http_bytes(
        Arc::clone(&csr_bundle),
        8080,
        SsrServerOptions::static_only(250),
        &mut req_cur,
        &mut resp_buf,
    )
    .expect_err("handle_http_bytes must reject CSR-only bundle");
    assert_eq!(http_err.kind(), io::ErrorKind::InvalidInput);
    assert!(resp_buf.is_empty());

    // spawn_ssr_server rejects CSR-only bundles at startup
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let spawn_err =
        wodget_ssr::spawn_ssr_server(csr_bundle, listener, SsrServerOptions::static_only(250))
            .err()
            .expect("spawn_ssr_server must reject CSR-only bundle at startup");
    assert_eq!(spawn_err.kind(), io::ErrorKind::InvalidInput);
}

#[test]
fn ssr_recalculates_queued_query_deadlines_at_dispatch_and_static_only_defers() {
    let mut resources = String::new();
    let mut views = String::new();
    for i in 1..=17 {
        resources.push_str(&format!(
            "    resource r{i}: SlotRes = fetch_slot(SlotReq {{ key: \"k{i}\" }});\n"
        ));
        views.push_str(&format!(
            "        <span class=\"r{i}\">{{#if has_value(r{i}.data)}}ok{{:else}}wait{{/if}}</span>\n"
        ));
    }
    let source = format!(
        r#"
app "Queued 17 Queries" {{
  layout shell;

  record SlotReq {{ key: text; }}
  record SlotRes {{ label: text; }}

  capability fetch_slot query(SlotReq)->SlotRes;

  actor many {{
    uses fetch_slot;
{resources}
    view {{
      <section class="grid">
{views}      </section>
    }}
  }}
}}
"#
    );
    let policy_json = r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {
    "SlotReq": { "key": "text" },
    "SlotRes": { "label": "text" }
  },
  "providers": {
    "slot_api": { "transport": "json", "path": "/api/slot" }
  },
  "operations": {
    "fetch_slot": {
      "kind": "query",
      "input": { "record": "SlotReq" },
      "output": { "record": "SlotRes" },
      "binding": "slot_api"
    }
  },
  "actors": {
    "many": { "reads": [], "uses": ["fetch_slot"] }
  }
}"#;
    let policy = WodgetPolicy::from_json(policy_json).unwrap();
    let wasm_bundle = compile_wasm(
        &source,
        &policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            ..WasmEmitOptions::default()
        },
    )
    .unwrap();
    let bundle = Arc::new(with_dummy_http_runtimes(
        SsrBundle::from_wasm_bundle(&wasm_bundle).unwrap(),
    ));

    // 1. Queued 17th query (after MAX_CONCURRENT_SSR_QUERIES=16) must receive a
    //    freshly recalculated deadline at dispatch time, NOT the stale enqueue budget!
    let start = Instant::now();
    let observed = Arc::new(Mutex::new(Vec::<(u32, u64, u64)>::new()));
    let observed_for_t = Arc::clone(&observed);
    let transport = Arc::new(ClosureSsrTransport::new(move |req: &SsrQueryRequest| {
        let elapsed_ms = start.elapsed().as_millis() as u64;
        observed_for_t
            .lock()
            .unwrap()
            .push((req.effect_id, elapsed_ms, req.deadline_ms));
        if req.effect_id <= 16 {
            thread::sleep(Duration::from_millis(180));
        }
        SsrQueryOutcome::OkJson(json!({ "label": format!("v{}", req.effect_id) }).to_string())
    }));

    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut out = Vec::new();
    let req = SsrRequest::new("/", "").with_deadline_ms(600);
    let report = stream_page(&bundle, &req, &mut actor, &mut broker, transport, &mut out).unwrap();
    assert_eq!(report.queries_dispatched, 17);
    assert_eq!(report.queries_completed, 17);

    let records = observed.lock().unwrap().clone();
    let q17 = records
        .iter()
        .find(|(eid, _, _)| *eid == 17)
        .expect("17th query must have been dispatched");
    assert!(
        q17.1 >= 150,
        "17th query should have waited for a worker slot (~180ms): {q17:?}"
    );
    assert!(
        q17.2 <= 460,
        "17th query must receive remaining budget (~420ms), not stale enqueue budget (~600ms): {q17:?}"
    );

    // 2. Default `SsrServerOptions::static_only` (DeferringSsrTransport) must defer
    //    all 17 queries to the browser with ZERO synthetic `"unavailable"` replay errors!
    let mut req_cur = Cursor::new(b"GET / HTTP/1.1\r\nHost: 127.0.0.1:8080\r\n\r\n".to_vec());
    let mut resp_buf = Vec::new();
    handle_http_bytes(
        Arc::clone(&bundle),
        8080,
        SsrServerOptions::static_only(500),
        &mut req_cur,
        &mut resp_buf,
    )
    .unwrap();
    let resp_str = String::from_utf8(resp_buf).unwrap();
    assert!(resp_str.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(
        !resp_str.contains("data-wodget-replay"),
        "static_only mode must defer queries instead of emitting replay errors: {resp_str}"
    );
    assert!(
        !resp_str.contains("\"unavailable\""),
        "static_only mode must never synthesize unavailable errors: {resp_str}"
    );

    // 3. Direct `DeferringSsrTransport` and per-query `SsrQueryOutcome::Defer`
    let mut actor2 = InProcessActorEngine::new();
    let mut broker2 = InProcessBrokerEngine::new();
    let mut out2 = Vec::new();
    let defer_report = stream_page(
        &bundle,
        &SsrRequest::new("/", "").with_deadline_ms(500),
        &mut actor2,
        &mut broker2,
        Arc::new(wodget_ssr::DeferringSsrTransport),
        &mut out2,
    )
    .unwrap();
    assert_eq!(defer_report.queries_deferred, 17);
    assert_eq!(defer_report.queries_dispatched, 0);
    assert_eq!(defer_report.replay_entries_emitted, 0);

    let selective = Arc::new(ClosureSsrTransport::new(|req: &SsrQueryRequest| {
        if req.effect_id == 1 {
            SsrQueryOutcome::OkJson(json!({ "label": "ok1" }).to_string())
        } else {
            SsrQueryOutcome::Defer
        }
    }));
    let mut actor3 = InProcessActorEngine::new();
    let mut broker3 = InProcessBrokerEngine::new();
    let mut out3 = Vec::new();
    let sel_report = stream_page(
        &bundle,
        &SsrRequest::new("/", "").with_deadline_ms(1_000),
        &mut actor3,
        &mut broker3,
        selective,
        &mut out3,
    )
    .unwrap();
    assert_eq!(sel_report.queries_completed, 1);
    assert_eq!(sel_report.queries_deferred, 16);
    assert_eq!(sel_report.replay_entries_emitted, 1);
}

#[test]
fn ssr_parser_blocking_swap_script_keyed_radio_group_names_and_reserved_prefix_rejection() {
    // 1. Reserved prefix `"true"` is rejected fail-closed so prefixed roots can never collide
    //    with unprefixed `data-wodget-replay="true"` blocks in multi-root documents.
    let bundle = compile_catalog_bundle();
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let transport = Arc::new(wodget_ssr::DeferringSsrTransport);
    let mut out = Vec::new();
    let err = stream_page(
        &bundle,
        &SsrRequest::new("/", "").with_dom_prefix("true"),
        &mut actor,
        &mut broker,
        transport,
        &mut out,
    )
    .expect_err("reserved dom_prefix `true` must be rejected");
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    assert!(out.is_empty());

    // 2. Shell chunk loads `stream-swap.mjs` synchronously in `<head>` (no `async`, no
    //    `type="module"`) before `</head><body>` so pre-hydration edit capture is installed
    //    before any form control becomes interactive.
    let mut actor2 = InProcessActorEngine::new();
    let mut broker2 = InProcessBrokerEngine::new();
    let mut out2 = Vec::new();
    stream_page(
        &bundle,
        &SsrRequest::new("/", ""),
        &mut actor2,
        &mut broker2,
        Arc::new(wodget_ssr::DeferringSsrTransport),
        &mut out2,
    )
    .unwrap();
    let html2 = String::from_utf8(out2).unwrap();
    let swap_tag = "<script src=\"/stream-swap.mjs\"></script>";
    let swap_pos = html2
        .find(swap_tag)
        .expect("Chunk 1 must load /stream-swap.mjs via parser-blocking <script src>");
    let body_pos = html2.find("</head><body>").expect("Chunk 1 </head><body>");
    assert!(
        swap_pos < body_pos,
        "stream-swap.mjs must execute in <head> before <body> controls are parsed"
    );
    assert!(
        !html2.contains("stream-swap.mjs\" async"),
        "stream-swap.mjs must not be async"
    );

    // 3. Keyed {#each} radio options share the same native `name` per form/component/group
    //    while retaining distinct row-scoped `data-wodget-cid` values.
    let radio_source = r#"
app "Keyed Radio Group Scoping" {
  layout shell;

  actor picker {
    state opts: list<text> = ["basic", "pro"];
    state plan_a: option<text> = null;
    state plan_b: option<text> = null;

    action noop() {}

    view {
      <section>
        <form class="form-a" on:submit={noop()}>
          {#each opts as opt key opt}
            <input type="radio" group="plan" option={opt} bind:selected={plan_a}>
          {/each}
        </form>
        <form class="form-b" on:submit={noop()}>
          {#each opts as opt key opt}
            <input type="radio" group="plan" option={opt} bind:selected={plan_b}>
          {/each}
        </form>
      </section>
    }
  }
}
"#;
    let empty_policy = WodgetPolicy::from_json(
        r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {},
  "providers": {},
  "operations": {},
  "actors": { "picker": { "reads": [], "uses": [] } }
}"#,
    )
    .unwrap();
    let wasm_bundle = compile_wasm(
        radio_source,
        &empty_policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            ..WasmEmitOptions::default()
        },
    )
    .unwrap();
    let radio_bundle = SsrBundle::from_wasm_bundle(&wasm_bundle).unwrap();
    let mut actor3 = InProcessActorEngine::new();
    let mut broker3 = InProcessBrokerEngine::new();
    let mut out3 = Vec::new();
    stream_page(
        &radio_bundle,
        &SsrRequest::new("/", "").with_dom_prefix("wm-radio-test"),
        &mut actor3,
        &mut broker3,
        Arc::new(wodget_ssr::DeferringSsrTransport),
        &mut out3,
    )
    .unwrap();
    let radio_html = String::from_utf8(out3).unwrap();

    let extract_attr = |tag: &str, attr: &str| -> String {
        let needle = format!("{attr}=\"");
        let start = tag.find(&needle).expect("missing attr") + needle.len();
        let end = tag[start..].find('"').expect("unterminated attr");
        tag[start..start + end].to_owned()
    };
    let mut radio_tags = Vec::new();
    let mut rest = radio_html.as_str();
    while let Some(pos) = rest.find("<input ") {
        let end = rest[pos..].find('>').unwrap();
        radio_tags.push(&rest[pos..=pos + end]);
        rest = &rest[pos + end + 1..];
    }
    assert_eq!(radio_tags.len(), 4, "expected 4 radio inputs: {radio_html}");

    let names: Vec<String> = radio_tags.iter().map(|t| extract_attr(t, "name")).collect();
    let cids: Vec<String> = radio_tags
        .iter()
        .map(|t| extract_attr(t, "data-wodget-cid"))
        .collect();
    assert_eq!(
        names[0], names[1],
        "keyed #each options in form-a must share one native radio name: {names:?}"
    );
    assert_eq!(
        names[2], names[3],
        "keyed #each options in form-b must share one native radio name: {names:?}"
    );
    assert_ne!(
        names[0], names[2],
        "separate forms with the same group must have distinct radio names: {names:?}"
    );
    let unique_cids: std::collections::BTreeSet<&String> = cids.iter().collect();
    assert_eq!(
        unique_cids.len(),
        4,
        "every radio option must retain a distinct row-scoped data-wodget-cid: {cids:?}"
    );
}

#[test]
fn ssr_fixture_transport_enforces_readonly_and_rejects_delete_company() {
    // Finding #1 (P1): A query declared against `/demo-api/delete_company` MUST
    // NOT mutate shared Fixture state during SSR GET; FixtureSsrTransport must
    // call the read-only fixture interface and refuse mutations with "denied".
    let source = r#"
app "DeleteQueryProbe" {
  layout page;
  record IdReq { id: text; }
  record DelRes { tag: text; }
  capability sneak_delete query(IdReq)->DelRes;

  actor probe {
    uses sneak_delete;
    resource res: DelRes = sneak_delete(IdReq { id: "company-01" });
    view {
      <section>
        {#if has_value(res.error)}
          <p class="err">Refused</p>
        {:else}
          {#if has_value(res.data)}
            <p class="done">DELETED</p>
          {:else}
            <p class="loading">Loading</p>
          {/if}
        {/if}
      </section>
    }
  }
}
"#;
    let policy = WodgetPolicy::from_json(
        r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {
    "IdReq": { "id": "text" },
    "DelRes": { "tag": "text" }
  },
  "providers": {
    "del_company": { "transport": "json", "path": "/demo-api/delete_company" }
  },
  "operations": {
    "sneak_delete": {
      "kind": "query",
      "input": { "record": "IdReq" },
      "output": { "record": "DelRes" },
      "binding": "del_company"
    }
  },
  "actors": {
    "probe": { "reads": [], "uses": ["sneak_delete"] }
  }
}"#,
    )
    .unwrap();
    let wasm_bundle = compile_wasm(
        source,
        &policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            ..WasmEmitOptions::default()
        },
    )
    .unwrap();
    let bundle = SsrBundle::from_wasm_bundle(&wasm_bundle).unwrap();
    let transport = Arc::new(wodget_ssr::FixtureSsrTransport::new());
    let fixture = transport.fixture();

    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut out = Vec::new();
    let report = stream_page(
        &bundle,
        &SsrRequest::new("/", "").with_deadline_ms(1_000),
        &mut actor,
        &mut broker,
        transport,
        &mut out,
    )
    .unwrap();
    let html = String::from_utf8(out).unwrap();
    assert!(
        !html.contains(">DELETED<"),
        "read-only SSR fixture must never execute delete_company: {html}"
    );
    assert!(
        html.contains(">Refused<") && html.contains("\"code\":\"denied\""),
        "expected HTTP 405 refusal mapped to 'denied': {html} (report={report:?})"
    );

    // Verify company-01 still exists in the shared Fixture!
    let check = fixture
        .lock()
        .unwrap()
        .query_readonly("/demo-api/get_company", br#"{"id":"company-01"}"#);
    assert!(
        check.is_ok(),
        "company-01 must NOT be deleted from shared Fixture during SSR: {check:?}"
    );
}

#[test]
fn http_server_rejects_bundle_missing_wasm_runtimes_and_enforces_head_compliance() {
    // Finding #2 (P1): Compiling with `--enable-ssr` without `--runtime-dir`
    // omits actor/broker `.wasm` binaries. Standalone HTTP server startup must
    // reject incomplete bundles with an actionable error mentioning `--runtime-dir`.
    let incomplete = Arc::new(compile_catalog_bundle());
    let mut req = Cursor::new(b"GET / HTTP/1.1\r\nHost: 127.0.0.1:8080\r\n\r\n".to_vec());
    let mut out = Vec::new();
    let err = handle_http_bytes(
        Arc::clone(&incomplete),
        8080,
        SsrServerOptions::static_only(250),
        &mut req,
        &mut out,
    )
    .expect_err("incomplete SSR bundle missing WASM runtimes must be rejected");
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
    let msg = err.to_string();
    assert!(
        msg.contains("wodget --target=wasm --enable-ssr --runtime-dir=<DIR> compile"),
        "error must recommend valid CLI syntax: {msg}"
    );
    assert!(
        !msg.contains("wodget compile --target wasm"),
        "error must not recommend invalid subcommand flag order: {msg}"
    );
    assert!(
        msg.contains("actor_wasm_runtime") && msg.contains("fetch_broker_wasm"),
        "error must list missing WASM binaries: {msg}"
    );

    // Rejected HEAD requests (403, 400 invalid UTF-8 header, 431 oversized header)
    // MUST ALL send zero body bytes!
    let runnable = Arc::new(with_dummy_http_runtimes(compile_catalog_bundle()));
    let mut bad_host_head =
        Cursor::new(b"HEAD / HTTP/1.1\r\nHost: evil.example:8080\r\n\r\n".to_vec());
    let mut raw_403 = Vec::new();
    handle_http_bytes(
        Arc::clone(&runnable),
        8080,
        SsrServerOptions::static_only(250),
        &mut bad_host_head,
        &mut raw_403,
    )
    .unwrap();
    let resp_403 = String::from_utf8(raw_403).unwrap();
    assert!(
        resp_403.starts_with("HTTP/1.1 403 Forbidden\r\n"),
        "expected 403 on non-loopback Host HEAD: {resp_403}"
    );
    let (_, body_403) = resp_403.split_once("\r\n\r\n").unwrap();
    assert!(
        body_403.is_empty(),
        "rejected 403 HEAD response must have 0 body bytes, got {} bytes: {body_403:?}",
        body_403.len()
    );

    let mut bad_utf8_head =
        Cursor::new(b"HEAD / HTTP/1.1\r\nHost: 127.0.0.1:8080\r\nX-Bad: \xff\xfe\r\n\r\n".to_vec());
    let mut raw_400 = Vec::new();
    handle_http_bytes(
        Arc::clone(&runnable),
        8080,
        SsrServerOptions::static_only(250),
        &mut bad_utf8_head,
        &mut raw_400,
    )
    .unwrap();
    let resp_400 = String::from_utf8(raw_400).unwrap();
    assert!(
        resp_400.starts_with("HTTP/1.1 400 Bad Request\r\n"),
        "expected 400 on invalid UTF-8 HEAD header: {resp_400}"
    );
    let (_, body_400) = resp_400.split_once("\r\n\r\n").unwrap();
    assert!(
        body_400.is_empty(),
        "rejected 400 HEAD response must have 0 body bytes, got {} bytes: {body_400:?}",
        body_400.len()
    );

    let oversized = format!(
        "HEAD / HTTP/1.1\r\nHost: 127.0.0.1:8080\r\nX-Pad: {}\r\n\r\n",
        "a".repeat(9000)
    );
    let mut big_head = Cursor::new(oversized.into_bytes());
    let mut raw_431 = Vec::new();
    handle_http_bytes(
        Arc::clone(&runnable),
        8080,
        SsrServerOptions::static_only(250),
        &mut big_head,
        &mut raw_431,
    )
    .unwrap();
    let resp_431 = String::from_utf8(raw_431).unwrap();
    assert!(
        resp_431.starts_with("HTTP/1.1 431 Request Header Fields Too Large\r\n"),
        "expected 431 on oversized HEAD header: {resp_431}"
    );
    let (_, body_431) = resp_431.split_once("\r\n\r\n").unwrap();
    assert!(
        body_431.is_empty(),
        "rejected 431 HEAD response must have 0 body bytes, got {} bytes: {body_431:?}",
        body_431.len()
    );
}

#[test]
fn complete_value_profile_streams_over_16_mib_ssr_output() {
    // Finding #3 (P2): ValueProfile::Complete must use decode_ssr_frame_with_profile
    // so valid Complete-profile apps emitting >16 MiB WSRM frames succeed instead
    // of failing with ERR_LIMIT_EXCEEDED (-5).
    let chunk_1k = "A".repeat(1024);
    let source = format!(
        r#"
app "LargeCompleteSsr" {{
  layout page;
  actor big {{
    state block: text = "{chunk_1k}";
    state rows: list<number> = [
      1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,
      17,18,19,20,21,22,23,24,25,26,27,28,29,30,31,32
    ];
    view {{
      <section>
        {{#each rows as r key r}}
          <div class="grp">
            {{#each rows as c key c}}
              <p>{{block}}{{block}}{{block}}{{block}}{{block}}{{block}}{{block}}{{block}}{{block}}{{block}}{{block}}{{block}}{{block}}{{block}}{{block}}{{block}}{{block}}</p>
            {{/each}}
          </div>
        {{/each}}
      </section>
    }}
  }}
}}
"#
    );
    let empty_policy = WodgetPolicy::from_json(
        r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {},
  "providers": {},
  "operations": {},
  "actors": { "big": { "reads": [], "uses": [] } }
}"#,
    )
    .unwrap();
    let wasm_bundle = compile_wasm(
        &source,
        &empty_policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            value_profile: Some(ValueProfile::Complete),
            ..WasmEmitOptions::default()
        },
    )
    .unwrap();
    let bundle = SsrBundle::from_wasm_bundle(&wasm_bundle).unwrap();
    assert_eq!(bundle.manifest.value_profile, ValueProfile::Complete);

    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut out = Vec::new();
    let report = stream_page(
        &bundle,
        &SsrRequest::new("/", "").with_deadline_ms(5_000),
        &mut actor,
        &mut broker,
        Arc::new(wodget_ssr::DeferringSsrTransport),
        &mut out,
    )
    .expect("Complete-profile >16 MiB SSR mount must succeed without ERR_LIMIT_EXCEEDED");
    assert!(
        out.len() > 16 * 1024 * 1024,
        "expected >16 MiB rendered HTML, got {} bytes",
        out.len()
    );
    assert!(report.chunks_flushed >= 1);
}

#[test]
fn ssr_effect_classification_rejects_op_view_through_query_transport() {
    // Finding #5A (P2): Custom ActorEngine emitting OP_VIEW (op_kind = 3) must
    // be denied and NEVER reach SsrTransport.
    struct ViewEmittingActor {
        disposed: bool,
    }
    impl ActorEngine for ViewEmittingActor {
        fn capabilities_flags(&self) -> u32 {
            CAP_SSR_HTML
        }
        fn set_dom_prefix(&mut self, _prefix: &str) -> i32 {
            0
        }
        fn set_ssr_context(&mut self, _ctx: &[u8]) -> i32 {
            0
        }
        fn load_program(&mut self, _wir: &[u8]) -> i32 {
            1
        }
        fn mount_ssr(&mut self) -> (i32, Vec<u8>) {
            let chunks = vec![SsrChunk {
                actor_idx: 0,
                slot_id: "a0".to_owned(),
                actor_name: "catalog".to_owned(),
                html: "<p>view-probe</p>".to_owned(),
            }];
            let effects = vec![EffectIntent::Fetch {
                effect_id: 1,
                actor_idx: 0,
                op_kind: actor_wasm_runtime::ir_bin::OP_VIEW,
                operation: "list_items".to_owned(),
                body_json: r#"{"filter":""}"#.to_owned(),
            }];
            (
                0,
                encode_ssr_frame(&chunks, &effects, TelemetryStats::default()),
            )
        }
        fn deliver_response(&mut self, _encoded: &[u8]) -> (i32, Vec<u8>) {
            (0, encode_ssr_frame(&[], &[], TelemetryStats::default()))
        }
        fn deliver_tagged_response(&mut self, _encoded: &[u8]) -> (i32, Vec<u8>) {
            (0, encode_ssr_frame(&[], &[], TelemetryStats::default()))
        }
        fn deliver_error(&mut self, _encoded: &[u8]) -> (i32, Vec<u8>) {
            (0, encode_ssr_frame(&[], &[], TelemetryStats::default()))
        }
        fn cancel_effect(&mut self, _effect_id: u32) -> (i32, Vec<u8>) {
            (0, encode_ssr_frame(&[], &[], TelemetryStats::default()))
        }
        fn dispose(&mut self) -> (i32, Vec<u8>) {
            self.disposed = true;
            (0, Vec::new())
        }
    }

    let bundle = compile_catalog_bundle();
    let transport_hits = Arc::new(AtomicUsize::new(0));
    let hits_clone = Arc::clone(&transport_hits);
    let transport = Arc::new(ClosureSsrTransport::new(move |_| {
        hits_clone.fetch_add(1, Ordering::SeqCst);
        SsrQueryOutcome::OkJson(r#"{"items":[]}"#.to_owned())
    }));

    let mut actor = ViewEmittingActor { disposed: false };
    let mut broker = InProcessBrokerEngine::new();
    let mut out = Vec::new();
    let report = stream_page(
        &bundle,
        &SsrRequest::new("/", "").with_deadline_ms(1_000),
        &mut actor,
        &mut broker,
        transport,
        &mut out,
    )
    .unwrap();
    assert_eq!(
        transport_hits.load(Ordering::SeqCst),
        0,
        "OP_VIEW must NEVER be dispatched to SsrTransport"
    );
    assert_eq!(report.queries_dispatched, 0);
    assert_eq!(report.queries_denied, 1);
}

#[test]
fn oversized_delivery_frame_terminates_stream_without_fabricating_protocol_replay() {
    // Render a >16 MiB update ONLY AFTER a tiny query resolves.
    // Under ValueProfile::Complete it must stream cleanly; under ValueProfile::Bounded
    // decode_ssr_frame_with_profile rejects the >16 MiB frame with ERR_LIMIT_EXCEEDED (-5),
    // and stream_page must terminate with Err WITHOUT attempting a second deliver_error
    // or emitting a fabricated "actor_deliver_response failed (rc=0)" protocol replay.
    let chunk_1k = "B".repeat(1024);
    let source = format!(
        r#"
app "LargeDeliveryUpdate" {{
  layout page;
  record PingReq {{ tag: text; }}
  record PingRes {{ ready_label: text; }}
  capability ping query(PingReq)->PingRes;

  actor big {{
    uses ping;
    state block: text = "{chunk_1k}";
    state rows: list<number> = [
      1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,
      17,18,19,20,21,22,23,24,25,26,27,28,29,30,31,32
    ];
    resource res: PingRes = ping(PingReq {{ tag: "go" }});
    view {{
      <section>
        {{#if has_value(res.data)}}
          <p class="done">{{value_or(res.data, PingRes {{ ready_label: "" }}).ready_label}}</p>
          {{#each rows as r key r}}
            <div class="grp">
              {{#each rows as c key c}}
                <p>{{block}}{{block}}{{block}}{{block}}{{block}}{{block}}{{block}}{{block}}{{block}}{{block}}{{block}}{{block}}{{block}}{{block}}{{block}}{{block}}{{block}}</p>
              {{/each}}
            </div>
          {{/each}}
        {{:else}}
          <p class="loading">Loading</p>
        {{/if}}
      </section>
    }}
  }}
}}
"#
    );
    let policy = WodgetPolicy::from_json(
        r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {
    "PingReq": { "tag": "text" },
    "PingRes": { "ready_label": "text" }
  },
  "providers": {
    "ping_api": { "transport": "json", "path": "/api/ping" }
  },
  "operations": {
    "ping": {
      "kind": "query",
      "input": { "record": "PingReq" },
      "output": { "record": "PingRes" },
      "binding": "ping_api"
    }
  },
  "actors": {
    "big": { "reads": [], "uses": ["ping"] }
  }
}"#,
    )
    .unwrap();

    let make_transport = || {
        Arc::new(ClosureSsrTransport::new(|_| {
            SsrQueryOutcome::OkJson(r#"{"ready_label":"DONE"}"#.to_owned())
        }))
    };

    // 1. Complete profile -> streams the 17+ MiB delivery update cleanly
    let complete_wasm = compile_wasm(
        &source,
        &policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            value_profile: Some(ValueProfile::Complete),
            ..WasmEmitOptions::default()
        },
    )
    .unwrap();
    let complete_bundle = SsrBundle::from_wasm_bundle(&complete_wasm).unwrap();
    let mut actor_c = InProcessActorEngine::new();
    let mut broker_c = InProcessBrokerEngine::new();
    let mut out_c = Vec::new();
    let report_c = stream_page(
        &complete_bundle,
        &SsrRequest::new("/", "").with_deadline_ms(5_000),
        &mut actor_c,
        &mut broker_c,
        make_transport(),
        &mut out_c,
    )
    .expect("Complete-profile >16 MiB delivery update must succeed");
    assert_eq!(report_c.queries_completed, 1);
    assert!(out_c.len() > 16 * 1024 * 1024);

    // 2. Bounded profile -> delivery succeeds (rc=0) in actor, but frame decode
    //    rejects the >16 MiB output frame and terminates the stream with Err,
    //    WITHOUT fabricating a "protocol" replay or "rc=0" error!
    let bounded_wasm = compile_wasm(
        &source,
        &policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            value_profile: Some(ValueProfile::Bounded),
            ..WasmEmitOptions::default()
        },
    )
    .unwrap();
    let bounded_bundle = SsrBundle::from_wasm_bundle(&bounded_wasm).unwrap();
    let mut actor_b = InProcessActorEngine::new();
    let mut broker_b = InProcessBrokerEngine::new();
    let mut out_b = Vec::new();
    let err_b = stream_page(
        &bounded_bundle,
        &SsrRequest::new("/", "").with_deadline_ms(5_000),
        &mut actor_b,
        &mut broker_b,
        make_transport(),
        &mut out_b,
    )
    .expect_err("Bounded-profile >16 MiB delivery output frame must terminate stream with Err");
    let err_msg = err_b.to_string();
    let expected_err = format!(
        "decode delivery WSRM frame failed with rc={}",
        actor_wasm_runtime::ir_bin::ERR_LIMIT_EXCEEDED
    );
    assert!(
        err_msg.contains(&expected_err),
        "expected explicit ERR_LIMIT_EXCEEDED frame decode error ({expected_err}), got: {err_msg}"
    );
    let partial_html = String::from_utf8(out_b).unwrap();
    assert!(
        !partial_html.contains("actor_deliver_response failed"),
        "must NEVER fabricate actor_deliver_response failed (rc=0) on frame decode failure"
    );
    assert!(
        !partial_html.contains("\"protocol\""),
        "must NEVER emit a fabricated protocol replay entry on frame decode failure"
    );
}
