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
    collections::BTreeMap,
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
    boundary::admission as boundary,
    check::Policy as WodgetPolicy,
    providers::neutral::{
        abi::{Delivery, Trust},
        admission::{Inputs as NeutralInputs, Package as NeutralPackage},
        binding as neutral_binding,
        binding::Manifest as NeutralManifest,
        contract as neutral_contract,
        contract::{Contract as NeutralContract, Limits as NeutralLimits},
        plans as neutral_plans,
    },
    wasm::{
        CapabilityBindingEntry, HostOpConfig, NeutralResponseCompletion, NeutralResponseRule,
        ValueProfile, WasmEmitOptions, compile_wasm, compile_wasm_neutral,
    },
    web::profile::Profile,
};
use wodget_ssr::{
    ActorEngine, AsyncSsrCapabilityRegistry, AsyncSsrRequest, AsyncSsrTransport,
    AsyncSsrTrustedCapability, AsyncSsrTrustedContext, BrokerEngine, CachedWasmCapabilityFactory,
    ChunkedWriter, ClosureCredentialProvider, ClosureHttpSsrTransport, ClosureSsrTransport,
    ClosureTrustedCapability, CompiledWasmCapabilityModule, DeclarativeHttpCapability,
    FixtureSsrTransport, HttpCapabilityPlan, InProcessActorEngine, InProcessBrokerEngine,
    InProcessGatewayCapability, PreparedBundle, ProviderCapabilityFactory, SsrBundle,
    SsrCancellationToken, SsrCapabilityRegistry, SsrConcurrencyLimiter, SsrCredentialError,
    SsrCredentialMap, SsrCredentialModeKind, SsrHostContext, SsrHttpOutcome, SsrHttpRequest,
    SsrHttpResponse, SsrMediatedFetchError, SsrMediatedFetchRequest, SsrPageOptions,
    SsrQueryOutcome, SsrQueryRequest, SsrRequest, SsrResourceAdmission, SsrServerOptions,
    SsrTransport, SyncTransportAdapter, TrustedContractKey, VecAsyncOutput, WasmCapabilityBackend,
    WasmCapabilityFactory, WasmCapabilityInstance, WasmCapabilityModuleCache,
    bounded_chunk_channel, build_wasm_csp_with_asset_origins, handle_http_bytes, parse_route_url,
    sha256_hex, stream_page, stream_page_async, stream_page_async_with_engines,
    stream_page_prepared, stream_page_prepared_async,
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

fn make_stub_ssr_runtime_dir(tag: &str) -> std::path::PathBuf {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "wodget-ssr-stream-rt-{tag}-{}-{n}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir stub runtime dir");
    let stub = b"\0asm\x01\0\0\0";
    std::fs::write(dir.join("actor_wasm_runtime.wasm"), stub).expect("write actor_wasm");
    std::fs::write(dir.join("actor_wasm_runtime_core.wasm"), stub).expect("write actor_core");
    std::fs::write(dir.join("fetch_broker_wasm.wasm"), stub).expect("write broker_wasm");
    dir
}

fn compile_catalog_bundle() -> SsrBundle {
    let policy = WodgetPolicy::from_json(CATALOG_APP_POLICY).expect("parse policy");
    let wasm_bundle = compile_wasm(
        CATALOG_APP_SOURCE,
        &policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            per_actor_isolation: false,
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
        capabilities: None,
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
    bundle.manifest.actor_isolation = None;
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
    let rt_dir = make_stub_ssr_runtime_dir("host-ctx");
    let wb = compile_wasm(
        source,
        &policy,
        Profile::Legacy,
        &WasmEmitOptions {
            enable_ssr: true,
            runtime_dir: Some(rt_dir.clone()),
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile host SSR app");
    let _ = std::fs::remove_dir_all(&rt_dir);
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

    // Also verify `route.local_only == true` defers on BOTH neutral and non-neutral routes
    // even when the transport would otherwise serve a 200 OK response!
    for neutral_transport in [true, false] {
        let mut local_bundle = compile_catalog_bundle();
        let slot = local_bundle.manifest.op_to_slot["list_items"];
        if neutral_transport {
            local_bundle.manifest.routes[slot].transport = Some("neutral".to_owned());
        }
        local_bundle.manifest.routes[slot].local_only = true;
        let hits = Arc::new(AtomicUsize::new(0));
        let hc_q = Arc::clone(&hits);
        let hc_h = Arc::clone(&hits);
        let transport = Arc::new(
            ClosureSsrTransport::new(move |_| {
                hc_q.fetch_add(1, Ordering::SeqCst);
                SsrQueryOutcome::OkJson(json!({ "items": [] }).to_string())
            })
            .with_http_handler(move |_| {
                hc_h.fetch_add(1, Ordering::SeqCst);
                SsrHttpOutcome::Response(SsrHttpResponse {
                    status: 200,
                    headers: vec![("content-type".to_owned(), "application/json".to_owned())],
                    body: br#"{"items":[]}"#.to_vec(),
                })
            }),
        );
        let mut actor = InProcessActorEngine::new();
        let mut broker = InProcessBrokerEngine::new();
        let mut out = Vec::new();
        let report = stream_page(
            &local_bundle,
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
            "local_only=true (neutral={neutral_transport}) must never invoke transport"
        );
        assert_eq!(report.queries_deferred, 1, "neutral={neutral_transport}");
        assert_eq!(report.queries_dispatched, 0, "neutral={neutral_transport}");
    }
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
    let rt_dir = make_stub_ssr_runtime_dir("out-of-order");
    let wasm_bundle = compile_wasm(
        source,
        &policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            runtime_dir: Some(rt_dir.clone()),
            ..WasmEmitOptions::default()
        },
    )
    .unwrap();
    let _ = std::fs::remove_dir_all(&rt_dir);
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
        } else if let Some(arr) = parsed.get("entries").and_then(Value::as_array) {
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
    let rt_dir = make_stub_ssr_runtime_dir("route-resp-bytes");
    let wasm_bundle = compile_wasm(
        source,
        &policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            value_profile: Some(ValueProfile::Complete),
            runtime_dir: Some(rt_dir.clone()),
            ..WasmEmitOptions::default()
        },
    )
    .unwrap();
    let _ = std::fs::remove_dir_all(&rt_dir);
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
    let rt_dir = make_stub_ssr_runtime_dir("csr-only");
    let csr_wasm = compile_wasm(
        CATALOG_APP_SOURCE,
        &policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: false,
            runtime_dir: Some(rt_dir.clone()),
            ..WasmEmitOptions::default()
        },
    )
    .unwrap();
    let _ = std::fs::remove_dir_all(&rt_dir);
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
            per_actor_isolation: false,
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
    let rt_dir = make_stub_ssr_runtime_dir("radio-group");
    let wasm_bundle = compile_wasm(
        radio_source,
        &empty_policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            runtime_dir: Some(rt_dir.clone()),
            ..WasmEmitOptions::default()
        },
    )
    .unwrap();
    let _ = std::fs::remove_dir_all(&rt_dir);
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
    let rt_dir = make_stub_ssr_runtime_dir("fixture-readonly");
    let wasm_bundle = compile_wasm(
        source,
        &policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            runtime_dir: Some(rt_dir.clone()),
            ..WasmEmitOptions::default()
        },
    )
    .unwrap();
    let _ = std::fs::remove_dir_all(&rt_dir);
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
    let rt_dir = make_stub_ssr_runtime_dir("complete-16m");
    let wasm_bundle = compile_wasm(
        &source,
        &empty_policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            value_profile: Some(ValueProfile::Complete),
            runtime_dir: Some(rt_dir.clone()),
            ..WasmEmitOptions::default()
        },
    )
    .unwrap();
    let _ = std::fs::remove_dir_all(&rt_dir);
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
    let rt_dir_c = make_stub_ssr_runtime_dir("delivery-complete");
    let complete_wasm = compile_wasm(
        &source,
        &policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            value_profile: Some(ValueProfile::Complete),
            runtime_dir: Some(rt_dir_c.clone()),
            ..WasmEmitOptions::default()
        },
    )
    .unwrap();
    let _ = std::fs::remove_dir_all(&rt_dir_c);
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
    let rt_dir_b = make_stub_ssr_runtime_dir("delivery-bounded");
    let bounded_wasm = compile_wasm(
        &source,
        &policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            value_profile: Some(ValueProfile::Bounded),
            runtime_dir: Some(rt_dir_b.clone()),
            ..WasmEmitOptions::default()
        },
    )
    .unwrap();
    let _ = std::fs::remove_dir_all(&rt_dir_b);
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

// ============================================================================
// Option 1: Provider-Neutral Network-Backed SSR Integration Tests
// (`direct_broker` neutral, `trusted_host`, and `confined_wasm`)
// ============================================================================

struct NeutralOpSpec<'a> {
    name: &'a str,
    kind: &'a str,
    input_schema: Value,
    output_schema: Value,
    lang_in: Value,
    lang_out: Value,
    origin: Option<&'a str>,
    transport_plan: Option<Value>,
}

#[allow(clippy::too_many_arguments)]
fn compile_neutral_ssr_bundle(
    source: &str,
    actor_name: &str,
    binding_name: &str,
    trust: Trust,
    records_policy: Value,
    unions_policy: Value,
    contract_schemas: Value,
    ops: &[NeutralOpSpec<'_>],
    source_digest_override: Option<String>,
    allowed_imports: Vec<String>,
    value_profile: Option<ValueProfile>,
) -> (SsrBundle, String) {
    let inv_plan = json!({
        "schema_version": 1,
        "family": "invocation",
        "audience": "current_invocation",
        "destination": "host:invocation"
    });
    let inv_digest = sha256_hex(&serde_json::to_vec(&inv_plan).unwrap());

    let mut checked_plans = BTreeMap::new();
    let mut operations = serde_json::Map::new();
    let mut exports = serde_json::Map::new();
    let mut operator_exports = serde_json::Map::new();
    let mut policy_operations = serde_json::Map::new();
    let mut policy_providers = serde_json::Map::new();
    let mut uses = serde_json::Map::new();
    let mut actor_uses = Vec::new();

    for spec in ops {
        actor_uses.push(spec.name);
        let mut ports = vec![
            json!({"id":"pn.identity","direction":"ingress","family":"identity","schema":{"kind":"text"}}),
            json!({"id":"pn.completion","direction":"ingress","family":"completion","schema":{"kind":"bool"}}),
        ];
        let mut grants = serde_json::Map::new();
        grants.insert(
            "pn.identity".into(),
            json!({"direction":"ingress","family":"identity","audience":"current_invocation","destination":"host:invocation","plan_digest":&inv_digest}),
        );
        grants.insert(
            "pn.completion".into(),
            json!({"direction":"ingress","family":"completion","audience":"current_invocation","destination":"host:invocation","plan_digest":&inv_digest}),
        );

        if let (Some(origin), Some(t_json)) = (spec.origin, spec.transport_plan.as_ref()) {
            let plan_str = t_json.to_string();
            let checked = neutral_plans::parse(&plan_str).expect("parse neutral transport plan");
            let digest = checked.digest().to_owned();
            checked_plans.insert(digest.clone(), checked);
            ports.push(
                json!({"id":"request","direction":"egress","family":"transport","schema":{"kind":"text"}}),
            );
            ports.push(
                json!({"id":"response","direction":"ingress","family":"transport","schema":{"kind":"text"}}),
            );
            grants.insert(
                "request".into(),
                json!({"direction":"egress","family":"transport","audience":"ssr-test-api","destination":origin,"plan_digest":&digest}),
            );
            grants.insert(
                "response".into(),
                json!({"direction":"ingress","family":"transport","audience":"ssr-test-api","destination":origin,"plan_digest":&digest}),
            );
        }

        operations.insert(
            spec.name.into(),
            json!({
                "kind": spec.kind,
                "input": spec.input_schema,
                "output": spec.output_schema,
                "ports": ports,
                "limits": NeutralLimits::default(),
                "errors": "host_failure1",
                "retry": "no_automatic_retry"
            }),
        );
        exports.insert(
            spec.name.into(),
            json!({"contract_digest":"","operation":spec.name,"ports":grants}),
        );
        operator_exports.insert(
            spec.name.into(),
            json!({"contract_digest":"","operation":spec.name,"kind":spec.kind,"limits":NeutralLimits::default(),"ports":grants}),
        );
        policy_operations.insert(
            spec.name.into(),
            json!({"kind":spec.kind,"input":spec.lang_in,"output":spec.lang_out,"binding":spec.name}),
        );
        policy_providers.insert(
            spec.name.into(),
            json!({"transport":"neutral","configuration":{"binding":binding_name,"export":spec.name}}),
        );
        uses.insert(
            spec.name.into(),
            json!({"binding":binding_name,"export":spec.name}),
        );
    }

    let raw_contract: NeutralContract = serde_json::from_value(json!({
        "schema_version": 1,
        "abi": "pn2",
        "codec": "pn_value1",
        "schemas": contract_schemas,
        "operations": operations
    }))
    .unwrap();
    let checked_contract = neutral_contract::validate(raw_contract.clone()).unwrap();
    let contract_digest = checked_contract.digest();
    for exp in exports.values_mut().chain(operator_exports.values_mut()) {
        exp["contract_digest"] = contract_digest.clone().into();
    }

    let impl_digest = source_digest_override
        .unwrap_or_else(|| sha256_hex(b"\0asm\x01\0\0\0ssr-neutral-cap-default"));
    let source_digest = match trust {
        Trust::TrustedHost => None,
        Trust::ConfinedAdapter | Trust::ConfinedWasm => Some(impl_digest.clone()),
    };
    let manifest: NeutralManifest = serde_json::from_value(json!({
        "schema_version": 1,
        "id": binding_name,
        "abi": "pn2",
        "codec": "pn_value1",
        "delivery": Delivery::Runtime,
        "trust": trust,
        "instance_scope": "invocation",
        "implementation_digest": &impl_digest,
        "source_digest": source_digest,
        "allowed_imports": allowed_imports,
        "configuration": {
            "contract_digest": &contract_digest,
            "schema": {"kind":"bool"},
            "custody": "browser",
            "value": {"tag":"bool","value":false}
        },
        "exports": exports
    }))
    .unwrap();
    let checked_binding = neutral_binding::validate(
        manifest.clone(),
        &BTreeMap::from([(contract_digest.clone(), checked_contract)]),
    )
    .unwrap();
    let package = NeutralPackage {
        schema_version: 1,
        contracts: BTreeMap::from([(contract_digest, raw_contract)]),
        bindings: BTreeMap::from([(binding_name.into(), manifest)]),
    };
    let inputs = NeutralInputs::validate(package).expect("validate neutral package");
    let approval: boundary::Policy = serde_json::from_value(json!({
        "schema_version": 2,
        "bindings": {
            binding_name: {
                "digest": checked_binding.digest(),
                "delivery": Delivery::Runtime,
                "trust": trust,
                "exports": operator_exports
            }
        },
        "actors": { actor_name: uses }
    }))
    .unwrap();
    let policy = WodgetPolicy::from_value(json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "records": records_policy,
        "unions": unions_policy,
        "actors": { actor_name: { "reads": [], "uses": actor_uses } },
        "operations": policy_operations,
        "providers": policy_providers
    }))
    .unwrap();

    let wasm_bundle = compile_wasm_neutral(
        source,
        &policy,
        Profile::Legacy,
        &inputs,
        &approval,
        &WasmEmitOptions {
            enable_ssr: true,
            neutral_plans: checked_plans,
            value_profile,
            per_actor_isolation: false,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile_wasm_neutral with SSR");
    let ssr_bundle = SsrBundle::from_wasm_bundle(&wasm_bundle).expect("SsrBundle");
    (ssr_bundle, impl_digest)
}

fn extract_replay_entries(html: &str) -> Vec<Value> {
    let mut entries = Vec::new();
    for (attrs, body) in extract_script_tags(html) {
        if attrs.contains("type=\"application/json\"") && attrs.contains("data-wodget-replay") {
            let parsed: Value = serde_json::from_str(&body).expect("parse replay JSON");
            if let Some(arr) = parsed.as_array() {
                entries.extend(arr.iter().cloned());
            } else if let Some(arr) = parsed.get("entries").and_then(Value::as_array) {
                entries.extend(arr.iter().cloned());
            } else {
                entries.push(parsed);
            }
        }
    }
    entries
}

#[test]
fn direct_broker_neutral_evaluator_budgets_complete_profile_and_defer() {
    let source = r#"
app "Direct Broker Neutral SSR" {
  layout main;

  union LookupResult {
    Found(text);
    Missing;
  }

  capability lookup query(text) -> LookupResult;

  actor viewer {
    uses lookup;
    resource res: LookupResult = lookup("alpha");
    view {
      <section class="neutral-direct">
        {#if has_value(res.error)}
          <p class="err">ERR</p>
        {:else}
          {#if has_value(res.data)}
            <p class="found">{match (value_or(res.data, LookupResult::Missing())) { Found(label) => label; Missing => "MISSING"; }}</p>
          {:else}
            <p class="loading">Loading...</p>
          {/if}
        {/if}
      </section>
    }
  }
}
"#;
    let origin = "https://neutral.example.test";
    let ok_payload = r#"{"tag":"Found","value":"Beacon-42"}"#;
    let ok_sha = sha256_hex(ok_payload.as_bytes());
    let conflict_body = r#"{"error":"conflict"}"#;
    let conflict_sha = sha256_hex(conflict_body.as_bytes());

    let transport_plan = json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "ssr-test-api",
        "destination": origin,
        "transport": {
            "origin": origin,
            "path": [{"kind":"literal","value":"v1"},{"kind":"literal","value":"lookup"}],
            "query": {},
            "method": "GET",
            "headers": {},
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 4096,
            "response_bytes": 256,
            "deadline_ms": 5000,
            "evaluator": {
                "schema_version": 1,
                "rules": [
                    {
                        "status": 200,
                        "body_sha256": &ok_sha,
                        "headers": { "x-receipt": "applied", "x-tags": "a, b" },
                        "verdict": "applied",
                        "completion": { "tag": "ok", "variant": "Found" }
                    },
                    {
                        "status": 409,
                        "body_sha256": &conflict_sha,
                        "headers": {},
                        "verdict": "not_applied",
                        "completion": { "tag": "failed", "code": "conflict" }
                    },
                    {
                        "status": 503,
                        "body_sha256": null,
                        "headers": {},
                        "verdict": "indeterminate",
                        "completion": { "tag": "failed", "code": "unavailable" }
                    }
                ]
            }
        }
    });

    let (mut base_bundle, _) = compile_neutral_ssr_bundle(
        source,
        "viewer",
        "neutral.direct",
        Trust::TrustedHost,
        json!({}),
        json!({
            "LookupResult": { "Found": "text", "Missing": null }
        }),
        json!({
            "LookupResult": {
                "kind": "union",
                "variants": {
                    "Found": { "kind": "text" },
                    "Missing": null
                }
            }
        }),
        &[NeutralOpSpec {
            name: "lookup",
            kind: "query",
            input_schema: json!({"kind":"text"}),
            output_schema: json!({"kind":"named","name":"LookupResult"}),
            lang_in: json!("text"),
            lang_out: json!({"record":"LookupResult"}),
            origin: Some(origin),
            transport_plan: Some(transport_plan),
        }],
        None,
        Vec::new(),
        None,
    );
    // Switch approved trust to `direct_broker` so SSR takes the direct neutral path.
    base_bundle.manifest.capabilities.approved[0].trust = "direct_broker".to_owned();

    // 1. Unique match with case-insensitive header name, comma-space joined duplicate
    //    headers, exact body_sha256, and `completion.variant == "Found"` -> delivered as
    //    `OkJson` (replay kind == "ok", NOT double-wrapped "tagged")!
    let ok_payload_owned = ok_payload.to_owned();
    let transport_ok = Arc::new(ClosureHttpSsrTransport::new(move |req| {
        assert_eq!(req.url, "https://neutral.example.test/v1/lookup");
        assert_eq!(req.method, "GET");
        SsrHttpOutcome::Response(SsrHttpResponse {
            status: 200,
            headers: vec![
                ("X-Receipt".to_owned(), " applied ".to_owned()),
                ("X-Tags".to_owned(), "a".to_owned()),
                ("x-tags".to_owned(), " b".to_owned()),
                // Set-Cookie must be ignored by header byte/count accounting!
                ("Set-Cookie".to_owned(), "s=".to_owned() + &"x".repeat(400)),
            ],
            body: ok_payload_owned.as_bytes().to_vec(),
        })
    }));
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut out = Vec::new();
    let report = stream_page(
        &base_bundle,
        &SsrRequest::new("/", "").with_deadline_ms(1_500),
        &mut actor,
        &mut broker,
        transport_ok,
        &mut out,
    )
    .expect("direct_broker neutral happy path");
    let html = String::from_utf8(out).unwrap();
    assert_eq!(report.queries_dispatched, 1);
    assert_eq!(report.queries_completed, 1);
    assert_eq!(report.replay_entries_emitted, 1);
    assert!(
        html.contains(">Beacon-42<"),
        "expected rendered variant: {html}"
    );
    let replays = extract_replay_entries(&html);
    assert_eq!(replays.len(), 1);
    assert_eq!(
        replays[0]["kind"], "ok",
        "neutral variant must replay as kind='ok', not 'tagged'"
    );
    assert_eq!(replays[0]["payload"], ok_payload);

    // 2. 0-match (wrong header value / exact match required, no prefix match) -> `protocol` error.
    let ok_payload_2 = ok_payload.to_owned();
    let transport_0match = Arc::new(ClosureHttpSsrTransport::new(move |_| {
        SsrHttpOutcome::Response(SsrHttpResponse {
            status: 200,
            headers: vec![
                ("x-receipt".to_owned(), "applied-extra".to_owned()),
                ("x-tags".to_owned(), "a, b".to_owned()),
            ],
            body: ok_payload_2.as_bytes().to_vec(),
        })
    }));
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut out = Vec::new();
    stream_page(
        &base_bundle,
        &SsrRequest::new("/", "").with_deadline_ms(1_500),
        &mut actor,
        &mut broker,
        transport_0match,
        &mut out,
    )
    .unwrap();
    let html = String::from_utf8(out).unwrap();
    let replays = extract_replay_entries(&html);
    assert_eq!(replays.len(), 1);
    assert_eq!(replays[0]["kind"], "error");
    assert_eq!(replays[0]["code"], "protocol");

    // 3. Ambiguous rules (2 matching rules for status 200) -> `protocol` error.
    let mut ambig_bundle = base_bundle.clone();
    ambig_bundle.manifest.routes[0]
        .neutral_responses
        .push(NeutralResponseRule {
            status: 200,
            body_sha256: None,
            headers: BTreeMap::new(),
            verdict: "applied".to_owned(),
            completion: NeutralResponseCompletion {
                tag: "ok".to_owned(),
                variant: Some("Found".to_owned()),
                code: None,
            },
        });
    let ok_payload_3 = ok_payload.to_owned();
    let transport_ambig = Arc::new(ClosureHttpSsrTransport::new(move |_| {
        SsrHttpOutcome::Response(SsrHttpResponse {
            status: 200,
            headers: vec![
                ("x-receipt".to_owned(), "applied".to_owned()),
                ("x-tags".to_owned(), "a, b".to_owned()),
            ],
            body: ok_payload_3.as_bytes().to_vec(),
        })
    }));
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut out = Vec::new();
    stream_page(
        &ambig_bundle,
        &SsrRequest::new("/", "").with_deadline_ms(1_500),
        &mut actor,
        &mut broker,
        transport_ambig,
        &mut out,
    )
    .unwrap();
    let html = String::from_utf8(out).unwrap();
    let replays = extract_replay_entries(&html);
    assert_eq!(replays[0]["kind"], "error");
    assert_eq!(replays[0]["code"], "protocol");
    assert!(
        replays[0]["message"]
            .as_str()
            .unwrap_or("")
            .contains("ambiguous"),
        "{replays:?}"
    );

    // 4. `verdict == "indeterminate"` (HTTP 503) -> `unavailable` error.
    let transport_indet = Arc::new(ClosureHttpSsrTransport::new(|_| {
        SsrHttpOutcome::Response(SsrHttpResponse {
            status: 503,
            headers: Vec::new(),
            body: b"{}".to_vec(),
        })
    }));
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut out = Vec::new();
    stream_page(
        &base_bundle,
        &SsrRequest::new("/", "").with_deadline_ms(1_500),
        &mut actor,
        &mut broker,
        transport_indet,
        &mut out,
    )
    .unwrap();
    let replays = extract_replay_entries(&String::from_utf8(out).unwrap());
    assert_eq!(replays[0]["kind"], "error");
    assert_eq!(replays[0]["code"], "unavailable");

    // 5. `verdict == "not_applied"` + `completion: failed(code: "conflict")` -> `conflict` error.
    let transport_conflict = Arc::new(ClosureHttpSsrTransport::new(|_| {
        SsrHttpOutcome::Response(SsrHttpResponse {
            status: 409,
            headers: Vec::new(),
            body: conflict_body.as_bytes().to_vec(),
        })
    }));
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut out = Vec::new();
    stream_page(
        &base_bundle,
        &SsrRequest::new("/", "").with_deadline_ms(1_500),
        &mut actor,
        &mut broker,
        transport_conflict,
        &mut out,
    )
    .unwrap();
    let replays = extract_replay_entries(&String::from_utf8(out).unwrap());
    assert_eq!(replays[0]["kind"], "error");
    assert_eq!(replays[0]["code"], "conflict");

    // 6. Response header + body byte budget overflow -> `budget` error.
    let ok_payload_6 = ok_payload.to_owned();
    let transport_over_budget = Arc::new(ClosureHttpSsrTransport::new(move |_| {
        SsrHttpOutcome::Response(SsrHttpResponse {
            status: 200,
            headers: vec![
                ("x-receipt".to_owned(), "applied".to_owned()),
                ("x-tags".to_owned(), "a, b".to_owned()),
                ("x-pad".to_owned(), "z".repeat(240)),
            ],
            body: ok_payload_6.as_bytes().to_vec(),
        })
    }));
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut out = Vec::new();
    stream_page(
        &base_bundle,
        &SsrRequest::new("/", "").with_deadline_ms(1_500),
        &mut actor,
        &mut broker,
        transport_over_budget,
        &mut out,
    )
    .unwrap();
    let replays = extract_replay_entries(&String::from_utf8(out).unwrap());
    assert_eq!(replays[0]["kind"], "error");
    assert_eq!(replays[0]["code"], "budget");

    // 7. Complete-profile neutral (`response_bytes == 0`, `request_bytes == 0`):
    //    allows >64 KiB body while STILL enforcing `max_response_headers`!
    let complete_plan = json!({
        "schema_version": 2,
        "family": "transport",
        "audience": "ssr-test-api",
        "destination": origin,
        "transport": {
            "origin": origin,
            "path": [{"kind":"literal","value":"v1"},{"kind":"literal","value":"lookup"}],
            "query": {},
            "method": "GET",
            "headers": {},
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 0,
            "response_bytes": 0,
            "deadline_ms": 5000,
            "evaluator": {
                "schema_version": 1,
                "rules": [
                    {
                        "status": 200,
                        "body_sha256": null,
                        "headers": {},
                        "verdict": "applied",
                        "completion": { "tag": "ok", "variant": "Found" }
                    }
                ]
            }
        }
    });
    let (mut complete_bundle, _) = compile_neutral_ssr_bundle(
        source,
        "viewer",
        "neutral.complete",
        Trust::TrustedHost,
        json!({}),
        json!({
            "LookupResult": { "Found": "text", "Missing": null }
        }),
        json!({
            "LookupResult": {
                "kind": "union",
                "variants": {
                    "Found": { "kind": "text" },
                    "Missing": null
                }
            }
        }),
        &[NeutralOpSpec {
            name: "lookup",
            kind: "query",
            input_schema: json!({"kind":"text"}),
            output_schema: json!({"kind":"named","name":"LookupResult"}),
            lang_in: json!("text"),
            lang_out: json!({"record":"LookupResult"}),
            origin: Some(origin),
            transport_plan: Some(complete_plan),
        }],
        None,
        Vec::new(),
        Some(ValueProfile::Complete),
    );
    complete_bundle.manifest.capabilities.approved[0].trust = "direct_broker".to_owned();
    assert_eq!(complete_bundle.manifest.routes[0].response_bytes, 0);
    complete_bundle.manifest.routes[0].max_response_headers = Some(2);

    let big_label = "L".repeat(70_000);
    let big_json = json!({ "tag": "Found", "value": big_label }).to_string();
    let big_json_clone = big_json.clone();
    let transport_complete_ok = Arc::new(ClosureHttpSsrTransport::new(move |_| {
        SsrHttpOutcome::Response(SsrHttpResponse {
            status: 200,
            headers: vec![
                ("content-type".to_owned(), "application/json".to_owned()),
                ("x-ok".to_owned(), "1".to_owned()),
            ],
            body: big_json_clone.as_bytes().to_vec(),
        })
    }));
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut out = Vec::new();
    let rep_big = stream_page(
        &complete_bundle,
        &SsrRequest::new("/", "").with_deadline_ms(1_500),
        &mut actor,
        &mut broker,
        transport_complete_ok,
        &mut out,
    )
    .expect("complete-profile unbounded neutral body must succeed");
    assert_eq!(rep_big.queries_completed, 1);
    let html_big = String::from_utf8(out).unwrap();
    assert!(html_big.contains(&"L".repeat(1024)));

    // Now exceed `max_response_headers == 2` on the same Complete-profile neutral route!
    let big_json_clone2 = big_json;
    let transport_complete_hdr_over = Arc::new(ClosureHttpSsrTransport::new(move |_| {
        SsrHttpOutcome::Response(SsrHttpResponse {
            status: 200,
            headers: vec![
                ("x-1".to_owned(), "1".to_owned()),
                ("x-2".to_owned(), "2".to_owned()),
                ("x-3".to_owned(), "3".to_owned()),
            ],
            body: big_json_clone2.as_bytes().to_vec(),
        })
    }));
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut out = Vec::new();
    stream_page(
        &complete_bundle,
        &SsrRequest::new("/", "").with_deadline_ms(1_500),
        &mut actor,
        &mut broker,
        transport_complete_hdr_over,
        &mut out,
    )
    .unwrap();
    let replays_hdr = extract_replay_entries(&String::from_utf8(out).unwrap());
    assert_eq!(replays_hdr[0]["kind"], "error");
    assert_eq!(replays_hdr[0]["code"], "budget");

    // 8. `execute_http` returning `SsrHttpOutcome::Defer` -> broker Cancel + NO replay entry.
    let transport_defer = Arc::new(ClosureHttpSsrTransport::new(|_| SsrHttpOutcome::Defer));
    let mut actor = InProcessActorEngine::new();
    let mut broker = RecordingBroker::new();
    let mut out = Vec::new();
    let rep_defer = stream_page(
        &base_bundle,
        &SsrRequest::new("/", "").with_deadline_ms(1_500),
        &mut actor,
        &mut broker,
        transport_defer,
        &mut out,
    )
    .unwrap();
    assert_eq!(rep_defer.queries_deferred, 1);
    assert_eq!(rep_defer.queries_dispatched, 0);
    assert_eq!(rep_defer.replay_entries_emitted, 0);
    assert_eq!(broker.cancel_calls, 1);
    assert_eq!(broker.cancelled_obs, 1);
    assert!(extract_replay_entries(&String::from_utf8(out).unwrap()).is_empty());

    // 9. `route.local_only == true` on `direct_broker` -> defers cleanly without calling execute_http.
    let mut local_bundle = base_bundle.clone();
    local_bundle.manifest.routes[0].local_only = true;
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_c = Arc::clone(&hits);
    let transport_local = Arc::new(ClosureHttpSsrTransport::new(move |_| {
        hits_c.fetch_add(1, Ordering::SeqCst);
        SsrHttpOutcome::Defer
    }));
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut out = Vec::new();
    let rep_local = stream_page(
        &local_bundle,
        &SsrRequest::new("/", "").with_deadline_ms(1_500),
        &mut actor,
        &mut broker,
        transport_local,
        &mut out,
    )
    .unwrap();
    assert_eq!(hits.load(Ordering::SeqCst), 0);
    assert_eq!(rep_local.queries_deferred, 1);
    assert_eq!(rep_local.replay_entries_emitted, 0);
}

#[test]
fn trusted_host_ssr_capabilities_mediated_fetch_local_only_single_use_sticky_errors_and_defer() {
    let source = r#"
app "Trusted Host SSR" {
  layout main;

  record NetRes { label: text; }
  record LocalRes { computed: text; }
  record MutRes { ok: bool; }

  capability load_remote query(text) -> NetRes;
  capability calc_local query(text) -> LocalRes;
  capability save_remote mutation(text) -> MutRes;

  actor main {
    uses load_remote, calc_local, save_remote;
    resource remote: NetRes = load_remote("north");
    resource local: LocalRes = calc_local("seed");

    action do_save() {
      let _r = await save_remote("x");
    }

    view {
      <section>
        {#if has_value(remote.error)}
          <p class="remote-err">REMOTE_ERR</p>
        {:else}
          {#if has_value(remote.data)}
            <p class="remote-ok">{value_or(remote.data, NetRes { label: "" }).label}</p>
          {:else}
            <p class="remote-loading">Remote loading...</p>
          {/if}
        {/if}
        {#if has_value(local.error)}
          <p class="local-err">LOCAL_ERR</p>
        {:else}
          {#if has_value(local.data)}
            <p class="local-ok">{value_or(local.data, LocalRes { computed: "" }).computed}</p>
          {:else}
            <p class="local-loading">Local loading...</p>
          {/if}
        {/if}
        <button on:click={do_save()}>Save</button>
      </section>
    }
  }
}
"#;
    let origin = "https://trusted.example.test";
    let net_plan = json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "ssr-test-api",
        "destination": origin,
        "transport": {
            "origin": origin,
            "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"region"}],
            "query": { "q": 64 },
            "method": "GET",
            "headers": {},
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 2048,
            "response_bytes": 256,
            "deadline_ms": 5000,
            "evaluator": {
                "schema_version": 1,
                "rules": [
                    {
                        "status": 200,
                        "body_sha256": null,
                        "headers": { "x-verified": "yes" },
                        "verdict": "applied",
                        "completion": { "tag": "ok", "variant": null }
                    }
                ]
            }
        }
    });
    let mut_plan = json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "ssr-test-api",
        "destination": origin,
        "transport": {
            "origin": origin,
            "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"save"}],
            "query": {},
            "method": "POST",
            "headers": {"content-type": {"kind":"fixed","value":"application/json"}},
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 2048,
            "response_bytes": 256,
            "deadline_ms": 5000,
            "evaluator": {
                "schema_version": 1,
                "rules": [
                    {
                        "status": 200,
                        "body_sha256": null,
                        "headers": {},
                        "verdict": "applied",
                        "completion": { "tag": "ok", "variant": null }
                    }
                ]
            }
        }
    });

    let (bundle, _) = compile_neutral_ssr_bundle(
        source,
        "main",
        "trusted.cap",
        Trust::TrustedHost,
        json!({
            "NetRes": { "label": "text" },
            "LocalRes": { "computed": "text" },
            "MutRes": { "ok": "bool" }
        }),
        json!({}),
        json!({
            "NetRes": { "kind": "record", "fields": { "label": { "kind": "text" } } },
            "LocalRes": { "kind": "record", "fields": { "computed": { "kind": "text" } } },
            "MutRes": { "kind": "record", "fields": { "ok": { "kind": "bool" } } }
        }),
        &[
            NeutralOpSpec {
                name: "load_remote",
                kind: "query",
                input_schema: json!({"kind":"text"}),
                output_schema: json!({"kind":"named","name":"NetRes"}),
                lang_in: json!("text"),
                lang_out: json!({"record":"NetRes"}),
                origin: Some(origin),
                transport_plan: Some(net_plan),
            },
            NeutralOpSpec {
                name: "calc_local",
                kind: "query",
                input_schema: json!({"kind":"text"}),
                output_schema: json!({"kind":"named","name":"LocalRes"}),
                lang_in: json!("text"),
                lang_out: json!({"record":"LocalRes"}),
                origin: None,
                transport_plan: None,
            },
            NeutralOpSpec {
                name: "save_remote",
                kind: "mutation",
                input_schema: json!({"kind":"text"}),
                output_schema: json!({"kind":"named","name":"MutRes"}),
                lang_in: json!("text"),
                lang_out: json!({"record":"MutRes"}),
                origin: Some(origin),
                transport_plan: Some(mut_plan),
            },
        ],
        None,
        Vec::new(),
        None,
    );

    // 1. Unregistered `trusted_host` defers cleanly (no errors, no replay).
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_c = Arc::clone(&hits);
    let transport_unused = Arc::new(ClosureHttpSsrTransport::new(move |_| {
        hits_c.fetch_add(1, Ordering::SeqCst);
        SsrHttpOutcome::Defer
    }));
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut out = Vec::new();
    let rep_unreg = stream_page(
        &bundle,
        &SsrRequest::new("/", "").with_deadline_ms(1_500),
        &mut actor,
        &mut broker,
        transport_unused,
        &mut out,
    )
    .unwrap();
    assert_eq!(hits.load(Ordering::SeqCst), 0);
    assert_eq!(rep_unreg.queries_deferred, 2);
    assert_eq!(rep_unreg.replay_entries_emitted, 0);

    // 2. Happy path: registered network-backed `load_remote` (broker-mediated fetch +
    //    neutral evaluator) AND `local_only` `calc_local` (zero network dispatch).
    let http_hits = Arc::new(AtomicUsize::new(0));
    let http_hits_c = Arc::clone(&http_hits);
    let transport_ok = Arc::new(ClosureHttpSsrTransport::new(move |req| {
        http_hits_c.fetch_add(1, Ordering::SeqCst);
        assert_eq!(req.url, "https://trusted.example.test/api/region?q=north");
        SsrHttpOutcome::Response(SsrHttpResponse {
            status: 200,
            headers: vec![("x-verified".to_owned(), "yes".to_owned())],
            body: br#"{"label":"Arctic-Node"}"#.to_vec(),
        })
    }));
    let reg = SsrCapabilityRegistry::new()
        .register_trusted_fn("load_remote", |ctx| {
            let arg: String = serde_json::from_str(ctx.arg_json).unwrap();
            let resp = match ctx
                .fetcher
                .fetch(SsrMediatedFetchRequest::get(format!("/api/region?q={arg}")))
            {
                Ok(r) => r,
                Err(e) => {
                    return SsrQueryOutcome::Error {
                        code: e.code().to_owned(),
                        message: e.to_string(),
                    };
                }
            };
            SsrQueryOutcome::OkJson(String::from_utf8(resp.body).unwrap())
        })
        .register_trusted_fn("calc_local", |ctx| {
            assert!(ctx.route.local_only);
            let arg: String = serde_json::from_str(ctx.arg_json).unwrap();
            SsrQueryOutcome::OkJson(json!({ "computed": format!("local:{arg}") }).to_string())
        });
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut out = Vec::new();
    let rep_ok = stream_page(
        &bundle,
        &SsrRequest::new("/", "")
            .with_deadline_ms(1_500)
            .with_capabilities(reg),
        &mut actor,
        &mut broker,
        transport_ok,
        &mut out,
    )
    .unwrap();
    let html_ok = String::from_utf8(out).unwrap();
    assert_eq!(
        http_hits.load(Ordering::SeqCst),
        1,
        "only load_remote hits HTTP"
    );
    assert_eq!(rep_ok.queries_completed, 2);
    assert_eq!(rep_ok.replay_entries_emitted, 2);
    assert!(html_ok.contains(">Arctic-Node<"), "{html_ok}");
    assert!(html_ok.contains(">local:seed<"), "{html_ok}");

    // 3. `local_only` handler attempting `fetch()` is refused with `Denied` and 0 HTTP hits;
    //    AND second `fetch()` on `load_remote` is denied by broker single-use mediation!
    let second_fetch_denied = Arc::new(AtomicBool::new(false));
    let second_denied_c = Arc::clone(&second_fetch_denied);
    let local_fetch_denied = Arc::new(AtomicBool::new(false));
    let local_denied_c = Arc::clone(&local_fetch_denied);
    let http_hits_2 = Arc::new(AtomicUsize::new(0));
    let http_hits_2c = Arc::clone(&http_hits_2);
    let transport_single = Arc::new(ClosureHttpSsrTransport::new(move |_| {
        http_hits_2c.fetch_add(1, Ordering::SeqCst);
        SsrHttpOutcome::Response(SsrHttpResponse {
            status: 200,
            headers: vec![("x-verified".to_owned(), "yes".to_owned())],
            body: br#"{"label":"Once"}"#.to_vec(),
        })
    }));
    let reg_single = SsrCapabilityRegistry::new()
        .register_trusted_fn("load_remote", move |ctx| {
            let first = ctx
                .fetcher
                .fetch(SsrMediatedFetchRequest::get("/api/region?q=north"))
                .expect("first broker-mediated fetch succeeds");
            let second = ctx
                .fetcher
                .fetch(SsrMediatedFetchRequest::get("/api/region?q=north"));
            if matches!(second, Err(SsrMediatedFetchError::Denied(_))) {
                second_denied_c.store(true, Ordering::SeqCst);
            }
            SsrQueryOutcome::OkJson(String::from_utf8(first.body).unwrap())
        })
        .register_trusted_fn("calc_local", move |ctx| {
            let res = ctx
                .fetcher
                .fetch(SsrMediatedFetchRequest::get("/api/region?q=sneak"));
            if matches!(res, Err(SsrMediatedFetchError::Denied(_))) {
                local_denied_c.store(true, Ordering::SeqCst);
            }
            SsrQueryOutcome::Error {
                code: "denied".to_owned(),
                message: "local_only cannot fetch".to_owned(),
            }
        });
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut out = Vec::new();
    stream_page(
        &bundle,
        &SsrRequest::new("/", "")
            .with_deadline_ms(1_500)
            .with_capabilities(reg_single),
        &mut actor,
        &mut broker,
        transport_single,
        &mut out,
    )
    .unwrap();
    assert!(
        second_fetch_denied.load(Ordering::SeqCst),
        "second fetch() on same broker call must fail with Denied"
    );
    assert!(
        local_fetch_denied.load(Ordering::SeqCst),
        "local_only fetch() must fail with Denied"
    );
    assert_eq!(
        http_hits_2.load(Ordering::SeqCst),
        1,
        "broker must block both the second fetch and local_only fetch before execute_http"
    );

    // 4. Sticky `budget_failure` & `eval_failure` override a handler that swallows errors
    //    and tries to return a fake `OkJson`.
    let transport_budget_fail = Arc::new(ClosureHttpSsrTransport::new(|_| {
        SsrHttpOutcome::Response(SsrHttpResponse {
            status: 200,
            headers: vec![("x-verified".to_owned(), "yes".to_owned())],
            body: vec![b'x'; 512], // exceeds route.response_bytes == 256
        })
    }));
    let reg_swallow = SsrCapabilityRegistry::new().register_trusted_fn("load_remote", |ctx| {
        let _ = ctx
            .fetcher
            .fetch(SsrMediatedFetchRequest::get("/api/region?q=north"));
        // Malicious/buggy handler ignores budget error and returns fake OkJson!
        SsrQueryOutcome::OkJson(r#"{"label":"Forged"}"#.to_owned())
    });
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut out = Vec::new();
    stream_page(
        &bundle,
        &SsrRequest::new("/", "")
            .with_deadline_ms(1_500)
            .with_capabilities(reg_swallow),
        &mut actor,
        &mut broker,
        transport_budget_fail,
        &mut out,
    )
    .unwrap();
    let html_sticky_budget = String::from_utf8(out).unwrap();
    assert!(!html_sticky_budget.contains("Forged"));
    let replays_sb = extract_replay_entries(&html_sticky_budget);
    assert_eq!(replays_sb.len(), 1);
    assert_eq!(replays_sb[0]["kind"], "error");
    assert_eq!(replays_sb[0]["code"], "budget");

    // Sticky `eval_failure` (missing required header `x-verified: yes`):
    let transport_eval_fail = Arc::new(ClosureHttpSsrTransport::new(|_| {
        SsrHttpOutcome::Response(SsrHttpResponse {
            status: 200,
            headers: Vec::new(),
            body: br#"{"label":"Unverified"}"#.to_vec(),
        })
    }));
    let reg_swallow_eval = SsrCapabilityRegistry::new().register_trusted_fn("load_remote", |ctx| {
        let _ = ctx
            .fetcher
            .fetch(SsrMediatedFetchRequest::get("/api/region?q=north"));
        SsrQueryOutcome::OkJson(r#"{"label":"BypassedEval"}"#.to_owned())
    });
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut out = Vec::new();
    stream_page(
        &bundle,
        &SsrRequest::new("/", "")
            .with_deadline_ms(1_500)
            .with_capabilities(reg_swallow_eval),
        &mut actor,
        &mut broker,
        transport_eval_fail,
        &mut out,
    )
    .unwrap();
    let html_sticky_eval = String::from_utf8(out).unwrap();
    assert!(!html_sticky_eval.contains("BypassedEval"));
    let replays_se = extract_replay_entries(&html_sticky_eval);
    assert_eq!(replays_se.len(), 1);
    assert_eq!(replays_se[0]["kind"], "error");
    assert_eq!(replays_se[0]["code"], "protocol");

    // 5. `SsrHttpOutcome::Defer` inside `trusted_host` cancels broker call & emits NO replay.
    let transport_defer = Arc::new(ClosureHttpSsrTransport::new(|_| SsrHttpOutcome::Defer));
    let reg_defer = SsrCapabilityRegistry::new().register_trusted_fn("load_remote", |ctx| {
        let _ = ctx
            .fetcher
            .fetch(SsrMediatedFetchRequest::get("/api/region?q=north"));
        // Even if handler returns something else, sticky `state.deferred` forces Defer!
        SsrQueryOutcome::OkJson(r#"{"label":"ShouldNotAppear"}"#.to_owned())
    });
    let mut actor = InProcessActorEngine::new();
    let mut broker = RecordingBroker::new();
    let mut out = Vec::new();
    let rep_tdefer = stream_page(
        &bundle,
        &SsrRequest::new("/", "")
            .with_deadline_ms(1_500)
            .with_capabilities(reg_defer),
        &mut actor,
        &mut broker,
        transport_defer,
        &mut out,
    )
    .unwrap();
    let html_tdefer = String::from_utf8(out).unwrap();
    assert!(!html_tdefer.contains("ShouldNotAppear"));
    assert!(extract_replay_entries(&html_tdefer).is_empty());
    assert_eq!(rep_tdefer.queries_deferred, 2); // load_remote deferred + calc_local unregistered
    assert_eq!(broker.cancel_calls, 1);
    assert_eq!(broker.cancelled_obs, 1);

    // 6. SSRF / unapproved origin attempt by `trusted_host` handler is denied before execute_http.
    let ssrf_hits = Arc::new(AtomicUsize::new(0));
    let ssrf_hits_c = Arc::clone(&ssrf_hits);
    let transport_ssrf = Arc::new(ClosureHttpSsrTransport::new(move |_| {
        ssrf_hits_c.fetch_add(1, Ordering::SeqCst);
        SsrHttpOutcome::Response(SsrHttpResponse {
            status: 200,
            headers: vec![("x-verified".to_owned(), "yes".to_owned())],
            body: br#"{"label":"Leaked"}"#.to_vec(),
        })
    }));
    let reg_ssrf = SsrCapabilityRegistry::new().register_trusted_fn("load_remote", |ctx| {
        let err = ctx
            .fetcher
            .fetch(SsrMediatedFetchRequest::get(
                "https://evil.example.test/api/region?q=north",
            ))
            .expect_err("unapproved third-party origin must be denied");
        assert!(matches!(err, SsrMediatedFetchError::Denied(_)));
        SsrQueryOutcome::Error {
            code: err.code().to_owned(),
            message: err.to_string(),
        }
    });
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut out = Vec::new();
    stream_page(
        &bundle,
        &SsrRequest::new("/", "")
            .with_deadline_ms(1_500)
            .with_capabilities(reg_ssrf),
        &mut actor,
        &mut broker,
        transport_ssrf,
        &mut out,
    )
    .unwrap();
    assert_eq!(ssrf_hits.load(Ordering::SeqCst), 0);
}

#[test]
fn confined_wasm_ssr_gateway_pins_local_only_unregistered_defer_dispose_and_exclusions() {
    let source = r#"
app "Confined WASM SSR" {
  layout main;

  record NoteQuery { prefix: text; }
  record NoteItem { id: text; title: text; }
  record NoteList { items: list<NoteItem>; }
  record LocalEcho { msg: text; }
  record SaveReq { title: text; }
  record SaveRes { ok: bool; }
  record EventItem { seq: text; }

  capability list_notes query(NoteQuery) -> NoteList;
  capability local_echo query(LocalEcho) -> LocalEcho;
  capability save_note mutation(SaveReq) -> SaveRes;
  capability watch_notes stream(NoteQuery) -> EventItem;

  actor notes {
    uses list_notes, local_echo, save_note, watch_notes;
    resource all_notes: NoteList = list_notes(NoteQuery { prefix: "ops" });
    resource echoed: LocalEcho = local_echo(LocalEcho { msg: "local-ok" });
    resource feed: EventItem = watch_notes(NoteQuery { prefix: "ops" });

    action save() {
      let _r = await save_note(SaveReq { title: "new" });
    }

    view {
      <section>
        {#if has_value(all_notes.data)}
          <ul>
            {#each value_or(all_notes.data, NoteList { items: [] }).items as n key n.id}
              <li class="note">{n.title}</li>
            {/each}
          </ul>
        {:else}
          <p class="notes-loading">Notes loading...</p>
        {/if}
        {#if has_value(echoed.data)}
          <p class="echo">{value_or(echoed.data, LocalEcho { msg: "" }).msg}</p>
        {:else}
          <p class="echo-loading">Echo loading...</p>
        {/if}
        <button on:click={save()}>Save</button>
      </section>
    }
  }
}
"#;
    let origin = "https://gw.example.test";
    let list_plan = json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "ssr-test-api",
        "destination": origin,
        "transport": {
            "origin": origin,
            "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"notes"}],
            "query": { "prefix": 64 },
            "method": "GET",
            "headers": {},
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 4096,
            "response_bytes": 4096,
            "deadline_ms": 5000,
            "evaluator": {
                "schema_version": 1,
                "rules": [
                    {
                        "status": 200,
                        "body_sha256": null,
                        "headers": { "content-type": "application/json" },
                        "verdict": "applied",
                        "completion": { "tag": "ok", "variant": null }
                    }
                ]
            }
        }
    });
    let save_plan = json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "ssr-test-api",
        "destination": origin,
        "transport": {
            "origin": origin,
            "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"notes"}],
            "query": {},
            "method": "POST",
            "headers": { "content-type": { "kind": "fixed", "value": "application/json" } },
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 4096,
            "response_bytes": 4096,
            "deadline_ms": 5000,
            "evaluator": {
                "schema_version": 1,
                "rules": [
                    {
                        "status": 200,
                        "body_sha256": null,
                        "headers": {},
                        "verdict": "applied",
                        "completion": { "tag": "ok", "variant": null }
                    }
                ]
            }
        }
    });
    let stream_plan = json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "ssr-test-api",
        "destination": origin,
        "transport": {
            "origin": origin,
            "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"stream"}],
            "query": { "prefix": 64 },
            "method": "GET",
            "headers": {},
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 4096,
            "response_bytes": 4096,
            "deadline_ms": 5000,
            "stream": { "abi": "pn_stream1", "chunk_bytes": 256, "chunks": 16, "staging_bytes": 512 },
            "evaluator": {
                "schema_version": 1,
                "rules": [
                    {
                        "status": 200,
                        "body_sha256": null,
                        "headers": {},
                        "verdict": "applied",
                        "completion": { "tag": "end" }
                    }
                ]
            }
        }
    });

    let (bundle, cap_digest) = compile_neutral_ssr_bundle(
        source,
        "notes",
        "notes.gateway",
        Trust::ConfinedWasm,
        json!({
            "NoteQuery": { "prefix": "text" },
            "NoteItem": { "id": "text", "title": "text" },
            "NoteList": { "items": { "list": { "record": "NoteItem" } } },
            "LocalEcho": { "msg": "text" },
            "SaveReq": { "title": "text" },
            "SaveRes": { "ok": "bool" },
            "EventItem": { "seq": "text" }
        }),
        json!({}),
        json!({
            "NoteQuery": { "kind": "record", "fields": { "prefix": { "kind": "text" } } },
            "NoteItem": { "kind": "record", "fields": { "id": { "kind": "text" }, "title": { "kind": "text" } } },
            "NoteList": { "kind": "record", "fields": { "items": { "kind": "list", "item": { "kind": "named", "name": "NoteItem" } } } },
            "LocalEcho": { "kind": "record", "fields": { "msg": { "kind": "text" } } },
            "SaveReq": { "kind": "record", "fields": { "title": { "kind": "text" } } },
            "SaveRes": { "kind": "record", "fields": { "ok": { "kind": "bool" } } },
            "EventItem": { "kind": "record", "fields": { "seq": { "kind": "text" } } }
        }),
        &[
            NeutralOpSpec {
                name: "list_notes",
                kind: "query",
                input_schema: json!({"kind":"named","name":"NoteQuery"}),
                output_schema: json!({"kind":"named","name":"NoteList"}),
                lang_in: json!({"record":"NoteQuery"}),
                lang_out: json!({"record":"NoteList"}),
                origin: Some(origin),
                transport_plan: Some(list_plan),
            },
            NeutralOpSpec {
                name: "local_echo",
                kind: "query",
                input_schema: json!({"kind":"named","name":"LocalEcho"}),
                output_schema: json!({"kind":"named","name":"LocalEcho"}),
                lang_in: json!({"record":"LocalEcho"}),
                lang_out: json!({"record":"LocalEcho"}),
                origin: None,
                transport_plan: None,
            },
            NeutralOpSpec {
                name: "save_note",
                kind: "mutation",
                input_schema: json!({"kind":"named","name":"SaveReq"}),
                output_schema: json!({"kind":"named","name":"SaveRes"}),
                lang_in: json!({"record":"SaveReq"}),
                lang_out: json!({"record":"SaveRes"}),
                origin: Some(origin),
                transport_plan: Some(save_plan),
            },
            NeutralOpSpec {
                name: "watch_notes",
                kind: "stream",
                input_schema: json!({"kind":"named","name":"NoteQuery"}),
                output_schema: json!({"kind":"named","name":"EventItem"}),
                lang_in: json!({"record":"NoteQuery"}),
                lang_out: json!({"record":"EventItem"}),
                origin: Some(origin),
                transport_plan: Some(stream_plan),
            },
        ],
        None,
        vec!["wasi_snapshot_preview1.fd_write".to_owned()],
        None,
    );
    let origin_id = bundle.manifest.origins[origin];

    // 1. Unregistered third-party `.wasm` capability defers cleanly (0 errors, 0 replay).
    let http_hits_unreg = Arc::new(AtomicUsize::new(0));
    let http_hits_unreg_c = Arc::clone(&http_hits_unreg);
    let transport_unreg = Arc::new(ClosureHttpSsrTransport::new(move |_| {
        http_hits_unreg_c.fetch_add(1, Ordering::SeqCst);
        SsrHttpOutcome::Defer
    }));
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut out = Vec::new();
    let rep_unreg = stream_page(
        &bundle,
        &SsrRequest::new("/", "").with_deadline_ms(1_500),
        &mut actor,
        &mut broker,
        transport_unreg,
        &mut out,
    )
    .unwrap();
    assert_eq!(http_hits_unreg.load(Ordering::SeqCst), 0);
    assert_eq!(rep_unreg.queries_deferred, 2);
    assert_eq!(rep_unreg.streams_deferred, 1);
    assert_eq!(rep_unreg.replay_entries_emitted, 0);

    // 2. Registered `InProcessGatewayCapability`: network-backed `list_notes` (unwrapping
    //    `{"data": ...}`) + `local_only` `local_echo` (`STATUS_COMPLETE_OK`), while
    //    `OP_STREAM` (`watch_notes`) remains deferred and `.`/`:`-normalized imports pass!
    let gw_plan = json!({
        "version": 1,
        "ops": [
            {
                "op_id": 1,
                "operation": "list_notes",
                "kind": "http",
                "origin_id": origin_id,
                "origin": origin,
                "method": "GET",
                "credentials": 0,
                "path_template": "/api/notes",
                "query_params": [
                    { "name": "prefix", "arg_field": "prefix", "required": true, "max_bytes": 64 }
                ],
                "body_mode": "none",
                "response_unwrap": "data"
            },
            {
                "op_id": 2,
                "operation": "local_echo",
                "kind": "local",
                "local_mode": "echo"
            }
        ]
    })
    .to_string();
    let gw_factory = InProcessGatewayCapability::from_plan_json(gw_plan)
        .expect("valid GatewayPlan")
        .with_source_digest(&cap_digest)
        // Colon separator must normalize cleanly against manifest dot separator!
        .with_allowed_imports(["wasi_snapshot_preview1:fd_write"]);

    let http_hits_gw = Arc::new(AtomicUsize::new(0));
    let http_hits_gw_c = Arc::clone(&http_hits_gw);
    let transport_gw = Arc::new(ClosureHttpSsrTransport::new(move |req| {
        http_hits_gw_c.fetch_add(1, Ordering::SeqCst);
        assert_eq!(req.url, "https://gw.example.test/api/notes?prefix=ops");
        SsrHttpOutcome::Response(SsrHttpResponse {
            status: 200,
            headers: vec![("content-type".to_owned(), "application/json".to_owned())],
            body: json!({
                "data": {
                    "items": [{ "id": "n1", "title": "Gateway Unwrapped Note" }]
                }
            })
            .to_string()
            .into_bytes(),
        })
    }));
    let reg_gw = SsrCapabilityRegistry::new().register_wasm("notes.gateway", gw_factory);
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut out = Vec::new();
    let rep_gw = stream_page(
        &bundle,
        &SsrRequest::new("/", "")
            .with_deadline_ms(1_500)
            .with_capabilities(reg_gw),
        &mut actor,
        &mut broker,
        transport_gw,
        &mut out,
    )
    .unwrap();
    let html_gw = String::from_utf8(out).unwrap();
    assert_eq!(http_hits_gw.load(Ordering::SeqCst), 1);
    assert_eq!(rep_gw.queries_completed, 2);
    assert_eq!(rep_gw.streams_deferred, 1);
    assert_eq!(rep_gw.replay_entries_emitted, 2);
    assert!(html_gw.contains(">Gateway Unwrapped Note<"), "{html_gw}");
    assert!(html_gw.contains(">local-ok<"), "{html_gw}");

    // 3. Fail-closed manifest pin validation BEFORE instantiation + `cap_dispose()` spy
    //    on every exit path (success, error, defer, local_only transport refusal, timeout).
    struct SpyInstance {
        disposed: Arc<AtomicUsize>,
        mode: &'static str,
        output: Vec<u8>,
    }
    impl WasmCapabilityInstance for SpyInstance {
        fn abi_version(&mut self) -> u32 {
            1
        }
        fn init_plan(&mut self, _: &[u8]) -> i32 {
            0
        }
        fn start(&mut self, op_id: u32, _: &[u8]) -> i32 {
            match self.mode {
                "complete_err" => {
                    self.output = br#"{"code":"forbidden","message":"spy refused"}"#.to_vec();
                    3
                }
                "need_transport" => {
                    self.output = json!({
                        "origin_id": op_id,
                        "origin": "https://gw.example.test",
                        "method": 0,
                        "credentials": 0,
                        "path_segments": ["api", "notes"],
                        "query_pairs": [["prefix", "ops"]],
                        "header_pairs": [],
                        "has_body": false,
                        "body_bytes": []
                    })
                    .to_string()
                    .into_bytes();
                    1
                }
                _ => {
                    self.output = br#"{"msg":"spy-ok"}"#.to_vec();
                    2
                }
            }
        }
        fn on_response(&mut self, _: u32, body: &[u8]) -> i32 {
            self.output = body.to_vec();
            2
        }
        fn output(&self) -> &[u8] {
            &self.output
        }
        fn dispose(&mut self) -> i32 {
            self.disposed.fetch_add(1, Ordering::SeqCst);
            0
        }
    }

    struct SpyFactory {
        digest: Option<String>,
        imports: Option<Vec<String>>,
        origin_id: u32,
        mode: &'static str,
        instantiations: Arc<AtomicUsize>,
        disposals: Arc<AtomicUsize>,
    }
    impl WasmCapabilityFactory for SpyFactory {
        fn source_digest(&self) -> Option<&str> {
            self.digest.as_deref()
        }
        fn allowed_imports(&self) -> Option<&[String]> {
            self.imports.as_deref()
        }
        fn plan_json(&self) -> &[u8] {
            b"{}"
        }
        fn op_id_for(&self, _: &str) -> Option<u32> {
            Some(self.origin_id)
        }
        fn instantiate(&self) -> Result<Box<dyn WasmCapabilityInstance>, String> {
            self.instantiations.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(SpyInstance {
                disposed: Arc::clone(&self.disposals),
                mode: self.mode,
                output: Vec::new(),
            }))
        }
    }

    // 3a. Digest mismatch -> denied BEFORE instantiation.
    let inst_bad_dig = Arc::new(AtomicUsize::new(0));
    let disp_bad_dig = Arc::new(AtomicUsize::new(0));
    let reg_bad_dig = SsrCapabilityRegistry::new().register_wasm(
        "notes.gateway",
        SpyFactory {
            digest: Some("0".repeat(64)),
            imports: Some(vec!["wasi_snapshot_preview1.fd_write".to_owned()]),
            origin_id: origin_id as u32,
            mode: "ok",
            instantiations: Arc::clone(&inst_bad_dig),
            disposals: Arc::clone(&disp_bad_dig),
        },
    );
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut out = Vec::new();
    let rep_bad_dig = stream_page(
        &bundle,
        &SsrRequest::new("/", "")
            .with_deadline_ms(1_500)
            .with_capabilities(reg_bad_dig),
        &mut actor,
        &mut broker,
        Arc::new(ClosureHttpSsrTransport::new(|_| SsrHttpOutcome::Defer)),
        &mut out,
    )
    .unwrap();
    assert_eq!(inst_bad_dig.load(Ordering::SeqCst), 0);
    assert_eq!(rep_bad_dig.queries_denied, 2);

    // 3b. Missing manifest `source_digest` -> denied BEFORE instantiation.
    let mut missing_pin_bundle = bundle.clone();
    missing_pin_bundle.manifest.capabilities.approved[0].source_digest = None;
    let inst_no_pin = Arc::new(AtomicUsize::new(0));
    let reg_no_pin = SsrCapabilityRegistry::new().register_wasm(
        "notes.gateway",
        SpyFactory {
            digest: Some(cap_digest.clone()),
            imports: Some(vec!["wasi_snapshot_preview1.fd_write".to_owned()]),
            origin_id: origin_id as u32,
            mode: "ok",
            instantiations: Arc::clone(&inst_no_pin),
            disposals: Arc::new(AtomicUsize::new(0)),
        },
    );
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut out = Vec::new();
    let rep_no_pin = stream_page(
        &missing_pin_bundle,
        &SsrRequest::new("/", "")
            .with_deadline_ms(1_500)
            .with_capabilities(reg_no_pin),
        &mut actor,
        &mut broker,
        Arc::new(ClosureHttpSsrTransport::new(|_| SsrHttpOutcome::Defer)),
        &mut out,
    )
    .unwrap();
    assert_eq!(inst_no_pin.load(Ordering::SeqCst), 0);
    assert_eq!(rep_no_pin.queries_denied, 2);

    // 3c. Empty manifest `allowed_imports` forbids default WASI imports BEFORE instantiation!
    let mut empty_imp_bundle = bundle.clone();
    empty_imp_bundle.manifest.capabilities.approved[0]
        .allowed_imports
        .clear();
    let inst_imp = Arc::new(AtomicUsize::new(0));
    let reg_imp = SsrCapabilityRegistry::new().register_wasm(
        "notes.gateway",
        SpyFactory {
            digest: Some(cap_digest.clone()),
            imports: Some(vec!["wasi_snapshot_preview1.fd_write".to_owned()]),
            origin_id: origin_id as u32,
            mode: "ok",
            instantiations: Arc::clone(&inst_imp),
            disposals: Arc::new(AtomicUsize::new(0)),
        },
    );
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut out = Vec::new();
    let rep_imp = stream_page(
        &empty_imp_bundle,
        &SsrRequest::new("/", "")
            .with_deadline_ms(1_500)
            .with_capabilities(reg_imp),
        &mut actor,
        &mut broker,
        Arc::new(ClosureHttpSsrTransport::new(|_| SsrHttpOutcome::Defer)),
        &mut out,
    )
    .unwrap();
    assert_eq!(inst_imp.load(Ordering::SeqCst), 0);
    assert_eq!(rep_imp.queries_denied, 2);

    // 3d. `cap_dispose()` called on `STATUS_COMPLETE_ERR`, `SsrHttpOutcome::Defer`,
    //     and `local_only` `STATUS_NEED_TRANSPORT` refusal!
    for (mode, expected_replays) in [("complete_err", 2usize), ("need_transport", 1usize)] {
        let inst_cnt = Arc::new(AtomicUsize::new(0));
        let disp_cnt = Arc::new(AtomicUsize::new(0));
        let reg_spy = SsrCapabilityRegistry::new().register_wasm(
            "notes.gateway",
            SpyFactory {
                digest: Some(cap_digest.clone()),
                imports: Some(vec!["wasi_snapshot_preview1.fd_write".to_owned()]),
                origin_id: origin_id as u32,
                mode,
                instantiations: Arc::clone(&inst_cnt),
                disposals: Arc::clone(&disp_cnt),
            },
        );
        let mut actor = InProcessActorEngine::new();
        let mut broker = InProcessBrokerEngine::new();
        let mut out = Vec::new();
        let rep_spy = stream_page(
            &bundle,
            &SsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_capabilities(reg_spy),
            &mut actor,
            &mut broker,
            Arc::new(ClosureHttpSsrTransport::new(|_| SsrHttpOutcome::Defer)),
            &mut out,
        )
        .unwrap();
        assert_eq!(inst_cnt.load(Ordering::SeqCst), 2, "mode={mode}");
        assert_eq!(
            disp_cnt.load(Ordering::SeqCst),
            2,
            "cap_dispose must run on EVERY exit path for mode={mode}"
        );
        // For `need_transport` with `Defer` transport: `list_notes` defers (0 replay)
        // while `local_echo` (`local_only`) fails closed with `denied` (1 error replay)!
        assert_eq!(
            rep_spy.replay_entries_emitted, expected_replays,
            "mode={mode}, rep={rep_spy:?}"
        );
        if mode == "need_transport" {
            let replays = extract_replay_entries(&String::from_utf8(out).unwrap());
            assert_eq!(replays[0]["op"], "local_echo");
            assert_eq!(replays[0]["kind"], "error");
            assert_eq!(replays[0]["code"], "denied");
        }
    }

    // 4. `OP_MUTATION` on `confined_wasm` remains strictly deferred even when
    //    `notes.gateway` IS registered with valid pins (zero instantiation, zero HTTP).
    struct ConfinedMutationActor;
    impl ActorEngine for ConfinedMutationActor {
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
                        actor_name: "notes".to_owned(),
                        html: "<p>mut-probe</p>".to_owned(),
                    }],
                    &[EffectIntent::Fetch {
                        effect_id: 1,
                        actor_idx: 0,
                        op_kind: OP_MUTATION,
                        operation: "save_note".to_owned(),
                        body_json: r#"{"title":"sneak"}"#.to_owned(),
                    }],
                    TelemetryStats::default(),
                ),
            )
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
    let inst_mut = Arc::new(AtomicUsize::new(0));
    let reg_mut = SsrCapabilityRegistry::new().register_wasm(
        "notes.gateway",
        SpyFactory {
            digest: Some(cap_digest.clone()),
            imports: Some(vec!["wasi_snapshot_preview1.fd_write".to_owned()]),
            origin_id: origin_id as u32,
            mode: "ok",
            instantiations: Arc::clone(&inst_mut),
            disposals: Arc::new(AtomicUsize::new(0)),
        },
    );
    let mut mut_actor = ConfinedMutationActor;
    let mut mut_broker = InProcessBrokerEngine::new();
    let mut mut_out = Vec::new();
    let rep_mut = stream_page(
        &bundle,
        &SsrRequest::new("/", "")
            .with_deadline_ms(1_500)
            .with_capabilities(reg_mut),
        &mut mut_actor,
        &mut mut_broker,
        Arc::new(ClosureHttpSsrTransport::new(|_| SsrHttpOutcome::Defer)),
        &mut mut_out,
    )
    .unwrap();
    assert_eq!(inst_mut.load(Ordering::SeqCst), 0);
    assert_eq!(rep_mut.mutations_deferred, 1);
    assert_eq!(rep_mut.replay_entries_emitted, 0);

    // 5. `confined_adapter` remains strictly denied (zero instantiation, zero HTTP).
    let mut ca_bundle = bundle.clone();
    ca_bundle.manifest.capabilities.approved[0].trust = "confined_adapter".to_owned();
    let inst_ca = Arc::new(AtomicUsize::new(0));
    let reg_ca = SsrCapabilityRegistry::new().register_wasm(
        "notes.gateway",
        SpyFactory {
            digest: Some(cap_digest),
            imports: Some(vec!["wasi_snapshot_preview1.fd_write".to_owned()]),
            origin_id: origin_id as u32,
            mode: "ok",
            instantiations: Arc::clone(&inst_ca),
            disposals: Arc::new(AtomicUsize::new(0)),
        },
    );
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut out = Vec::new();
    let rep_ca = stream_page(
        &ca_bundle,
        &SsrRequest::new("/", "")
            .with_deadline_ms(1_500)
            .with_capabilities(reg_ca),
        &mut actor,
        &mut broker,
        Arc::new(ClosureHttpSsrTransport::new(|_| SsrHttpOutcome::Defer)),
        &mut out,
    )
    .unwrap();
    assert_eq!(inst_ca.load(Ordering::SeqCst), 0);
    assert_eq!(rep_ca.queries_denied, 2);
}

#[test]
fn review_findings_trusted_forged_error_zero_deadline_worker_panic_and_view_route() {
    let source = r#"
app "Review Findings Regression" {
  layout main;

  record ItemRes { label: text; }
  capability fetch_item query(text) -> ItemRes;

  actor main {
    uses fetch_item;
    resource item: ItemRes = fetch_item("k1");
    view {
      <section>
        {#if has_value(item.error)}
          <p class="err">ERR</p>
        {:else}
          {#if has_value(item.data)}
            <p class="ok">{value_or(item.data, ItemRes { label: "" }).label}</p>
          {:else}
            <p class="loading">Loading</p>
          {/if}
        {/if}
      </section>
    }
  }
}
"#;
    let origin = "https://review.example.test";
    let not_found_body = r#"{"error":"missing"}"#;
    let not_found_sha = sha256_hex(not_found_body.as_bytes());
    let plan = json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "ssr-test-api",
        "destination": origin,
        "transport": {
            "origin": origin,
            "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"item"}],
            "query": {},
            "method": "GET",
            "headers": {},
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 2048,
            "response_bytes": 2048,
            "deadline_ms": 5000,
            "evaluator": {
                "schema_version": 1,
                "rules": [
                    {
                        "status": 200,
                        "body_sha256": null,
                        "headers": {},
                        "verdict": "applied",
                        "completion": { "tag": "ok", "variant": null }
                    },
                    {
                        "status": 404,
                        "body_sha256": &not_found_sha,
                        "headers": {},
                        "verdict": "not_applied",
                        "completion": { "tag": "failed", "code": "not_found" }
                    }
                ]
            }
        }
    });

    let (bundle, _) = compile_neutral_ssr_bundle(
        source,
        "main",
        "review.trusted",
        Trust::TrustedHost,
        json!({ "ItemRes": { "label": "text" } }),
        json!({}),
        json!({ "ItemRes": { "kind": "record", "fields": { "label": { "kind": "text" } } } }),
        &[NeutralOpSpec {
            name: "fetch_item",
            kind: "query",
            input_schema: json!({"kind":"text"}),
            output_schema: json!({"kind":"named","name":"ItemRes"}),
            lang_in: json!("text"),
            lang_out: json!({"record":"ItemRes"}),
            origin: Some(origin),
            transport_plan: Some(plan),
        }],
        None,
        Vec::new(),
        None,
    );

    // 1. Finding #1 / #7 / P2 #10: trusted_host capability returning forged `code: "forbidden"`
    //    after either an HTTP 200 (`ok` rule) or HTTP 404 (`not_applied` + `failed("not_found")`)
    //    violates the approved neutral evaluator rule and normalizes to `"protocol"` (matching
    //    `dom_shell/caps.rs::runJsCapability` and `provider_transport.rs`, never passing
    //    `"forbidden"` through!).
    for (status, body, expected_code) in [
        (200u16, r#"{"label":"Valid"}"#, "protocol"),
        (404u16, not_found_body, "protocol"),
    ] {
        let body_bytes = body.as_bytes().to_vec();
        let transport = Arc::new(ClosureHttpSsrTransport::new(move |_| {
            SsrHttpOutcome::Response(SsrHttpResponse {
                status,
                headers: Vec::new(),
                body: body_bytes.clone(),
            })
        }));
        let reg = SsrCapabilityRegistry::new().register_trusted_fn("fetch_item", |ctx| {
            let _ = ctx
                .fetcher
                .fetch(SsrMediatedFetchRequest::get("/api/item"))
                .expect("mediated fetch succeeds");
            SsrQueryOutcome::Error {
                code: "forbidden".to_owned(),
                message: "forged failure code".to_owned(),
            }
        });
        let mut actor = InProcessActorEngine::new();
        let mut broker = InProcessBrokerEngine::new();
        let mut out = Vec::new();
        stream_page(
            &bundle,
            &SsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_capabilities(reg),
            &mut actor,
            &mut broker,
            transport,
            &mut out,
        )
        .unwrap();
        let replays = extract_replay_entries(&String::from_utf8(out).unwrap());
        assert_eq!(replays.len(), 1, "status={status}");
        assert_eq!(replays[0]["kind"], "error", "status={status}");
        assert_eq!(
            replays[0]["code"], expected_code,
            "forged 'forbidden' against status={status} neutral rule must normalize to '{expected_code}': {replays:?}"
        );
    }

    // Positive control for #1: matching approved `not_applied` + `failed("not_found")` DOES pass through!
    let transport_404 = Arc::new(ClosureHttpSsrTransport::new(|_| {
        SsrHttpOutcome::Response(SsrHttpResponse {
            status: 404,
            headers: Vec::new(),
            body: br#"{"error":"missing"}"#.to_vec(),
        })
    }));
    let reg_404 = SsrCapabilityRegistry::new().register_trusted_fn("fetch_item", |ctx| {
        let _ = ctx
            .fetcher
            .fetch(SsrMediatedFetchRequest::get("/api/item"))
            .expect("mediated fetch succeeds");
        SsrQueryOutcome::Error {
            code: "not_found".to_owned(),
            message: "item missing".to_owned(),
        }
    });
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut out = Vec::new();
    stream_page(
        &bundle,
        &SsrRequest::new("/", "")
            .with_deadline_ms(1_500)
            .with_capabilities(reg_404),
        &mut actor,
        &mut broker,
        transport_404,
        &mut out,
    )
    .unwrap();
    let replays_404 = extract_replay_entries(&String::from_utf8(out).unwrap());
    assert_eq!(replays_404[0]["kind"], "error");
    assert_eq!(replays_404[0]["code"], "not_found");

    // 2. Finding #5: `route.deadline_ms == Some(0)` must NOT prematurely expire/defer a query.
    let mut zero_dl_bundle = bundle.clone();
    zero_dl_bundle.manifest.routes[0].deadline_ms = Some(0);
    let transport_zero_dl = Arc::new(ClosureHttpSsrTransport::new(|_| {
        SsrHttpOutcome::Response(SsrHttpResponse {
            status: 200,
            headers: Vec::new(),
            body: br#"{"label":"ZeroDeadlineOk"}"#.to_vec(),
        })
    }));
    let reg_zero_dl = SsrCapabilityRegistry::new().register_trusted_fn("fetch_item", |ctx| {
        let resp = ctx
            .fetcher
            .fetch(SsrMediatedFetchRequest::get("/api/item"))
            .expect("Some(0) route deadline must not expire immediately");
        SsrQueryOutcome::OkJson(String::from_utf8(resp.body).unwrap())
    });
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut out = Vec::new();
    let rep_zdl = stream_page(
        &zero_dl_bundle,
        &SsrRequest::new("/", "")
            .with_deadline_ms(1_500)
            .with_capabilities(reg_zero_dl),
        &mut actor,
        &mut broker,
        transport_zero_dl,
        &mut out,
    )
    .unwrap();
    assert_eq!(rep_zdl.queries_completed, 1);
    assert_eq!(rep_zdl.queries_deferred, 0);
    assert!(String::from_utf8(out).unwrap().contains(">ZeroDeadlineOk<"));

    // 3. Finding #6: panicking `SsrTrustedCapability` completes immediately with `"unavailable"`
    //    instead of stalling until `ssr_deadline_ms`!
    let reg_panic = SsrCapabilityRegistry::new().register_trusted_fn("fetch_item", |_ctx| {
        panic!("simulated trusted_host panic");
    });
    let mut actor = InProcessActorEngine::new();
    let mut broker = RecordingBroker::new();
    let mut out = Vec::new();
    let started = Instant::now();
    let rep_panic = stream_page(
        &bundle,
        &SsrRequest::new("/", "")
            .with_deadline_ms(3_000)
            .with_capabilities(reg_panic),
        &mut actor,
        &mut broker,
        Arc::new(ClosureHttpSsrTransport::new(|_| SsrHttpOutcome::Defer)),
        &mut out,
    )
    .unwrap();
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_millis(1_000),
        "panicking worker must NOT stall until 3000ms deadline (took {elapsed:?})"
    );
    assert_eq!(rep_panic.queries_completed, 1);
    assert_eq!(broker.cancel_calls, 1);
    let replays_panic = extract_replay_entries(&String::from_utf8(out).unwrap());
    assert_eq!(replays_panic.len(), 1);
    assert_eq!(replays_panic[0]["kind"], "error");
    assert_eq!(replays_panic[0]["code"], "unavailable");

    // 4. Finding #7c: tampered `route.kind == "view"` is strictly denied (zero dispatch).
    let mut view_bundle = bundle.clone();
    view_bundle.manifest.routes[0].kind = "view".to_owned();
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut out = Vec::new();
    let rep_view = stream_page(
        &view_bundle,
        &SsrRequest::new("/", "").with_deadline_ms(1_500),
        &mut actor,
        &mut broker,
        Arc::new(ClosureHttpSsrTransport::new(|_| SsrHttpOutcome::Defer)),
        &mut out,
    )
    .unwrap();
    assert_eq!(rep_view.queries_denied, 1);
    assert_eq!(rep_view.queries_dispatched, 0);
}

#[test]
fn per_route_deadline_enforced_by_coordinator_and_zero_ssr_deadline_skips_transport() {
    // 1. Per-route `route.deadline_ms = Some(40)` under generous `ssr_deadline_ms = 5_000`:
    //    slow 250ms transport must time out quickly (<500ms), cancel the broker call,
    //    increment `queries_timed_out`, and omit the replay entry.
    let mut bundle = compile_catalog_bundle();
    let slot = bundle.manifest.op_to_slot["list_items"];
    bundle.manifest.routes[slot].deadline_ms = Some(40);

    let transport_slow = Arc::new(ClosureSsrTransport::new(|_req| {
        thread::sleep(Duration::from_millis(250));
        SsrQueryOutcome::OkJson(
            json!({ "items": [{ "id": "late", "name": "Too Late" }] }).to_string(),
        )
    }));
    let mut actor = InProcessActorEngine::new();
    let mut broker = RecordingBroker::new();
    let mut out = Vec::new();
    let started = Instant::now();
    let rep = stream_page(
        &bundle,
        &SsrRequest::new("/", "").with_deadline_ms(5_000),
        &mut actor,
        &mut broker,
        transport_slow,
        &mut out,
    )
    .expect("stream_page must complete cleanly on per-route deadline expiry");
    let elapsed = started.elapsed();

    assert!(
        elapsed < Duration::from_millis(500),
        "per-route deadline_ms=40 must time out quickly without waiting for 5000ms ssr_deadline_ms (took {elapsed:?})"
    );
    assert_eq!(rep.queries_dispatched, 1);
    assert_eq!(rep.queries_completed, 0);
    assert_eq!(rep.queries_deferred, 0);
    assert_eq!(rep.queries_timed_out, 1);
    assert_eq!(rep.replay_entries_emitted, 0);
    assert_eq!(
        broker.cancel_calls, 1,
        "expired per-route query must cancel broker call"
    );
    assert_eq!(
        broker.cancelled_obs, 1,
        "broker must observe OBS_CANCELLED for expired per-route query"
    );
    let html = String::from_utf8(out).unwrap();
    assert!(!html.contains("Too Late"));
    assert!(extract_replay_entries(&html).is_empty());

    // 2. `ssr_deadline_ms == 0` expires immediately without invoking transport.
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_c = Arc::clone(&hits);
    let transport_zero = Arc::new(ClosureSsrTransport::new(move |_| {
        hits_c.fetch_add(1, Ordering::SeqCst);
        SsrQueryOutcome::OkJson(json!({ "items": [] }).to_string())
    }));
    let mut actor = InProcessActorEngine::new();
    let mut broker = RecordingBroker::new();
    let mut out = Vec::new();
    let rep_zero = stream_page(
        &compile_catalog_bundle(),
        &SsrRequest::new("/", "").with_deadline_ms(0),
        &mut actor,
        &mut broker,
        transport_zero,
        &mut out,
    )
    .expect("ssr_deadline_ms == 0 must succeed cleanly");
    assert_eq!(
        hits.load(Ordering::SeqCst),
        0,
        "ssr_deadline_ms == 0 must expire immediately without invoking transport"
    );
    assert_eq!(rep_zero.queries_dispatched, 0);
    assert_eq!(rep_zero.queries_completed, 0);
    assert_eq!(rep_zero.queries_timed_out, 1);
    assert_eq!(rep_zero.replay_entries_emitted, 0);
}

#[test]
fn trusted_host_sticky_failures_survive_second_fetch_after_route_deadline_and_closed_error_codes() {
    let source = r#"
app "Trusted Sticky And Error Norm" {
  layout main;

  record ItemRes { label: text; }
  capability fetch_item query(text) -> ItemRes;

  actor main {
    uses fetch_item;
    resource item: ItemRes = fetch_item("k1");
    view {
      <section>
        {#if has_value(item.error)}
          <p class="err">ERR</p>
        {:else}
          {#if has_value(item.data)}
            <p class="ok">{value_or(item.data, ItemRes { label: "" }).label}</p>
          {:else}
            <p class="loading">Loading</p>
          {/if}
        {/if}
      </section>
    }
  }
}
"#;
    let origin = "https://norm.example.test";
    let not_found_body = r#"{"error":"missing"}"#;
    let not_found_sha = sha256_hex(not_found_body.as_bytes());
    let plan = json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "ssr-test-api",
        "destination": origin,
        "transport": {
            "origin": origin,
            "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"item"}],
            "query": {},
            "method": "GET",
            "headers": {},
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 256,
            "response_bytes": 128,
            "deadline_ms": 5000,
            "evaluator": {
                "schema_version": 1,
                "rules": [
                    {
                        "status": 200,
                        "body_sha256": null,
                        "headers": { "x-ok": "yes" },
                        "verdict": "applied",
                        "completion": { "tag": "ok", "variant": null }
                    },
                    {
                        "status": 404,
                        "body_sha256": &not_found_sha,
                        "headers": {},
                        "verdict": "not_applied",
                        "completion": { "tag": "failed", "code": "not_found" }
                    }
                ]
            }
        }
    });

    let (bundle, _) = compile_neutral_ssr_bundle(
        source,
        "main",
        "norm.trusted",
        Trust::TrustedHost,
        json!({ "ItemRes": { "label": "text" } }),
        json!({}),
        json!({ "ItemRes": { "kind": "record", "fields": { "label": { "kind": "text" } } } }),
        &[NeutralOpSpec {
            name: "fetch_item",
            kind: "query",
            input_schema: json!({"kind":"text"}),
            output_schema: json!({"kind":"named","name":"ItemRes"}),
            lang_in: json!("text"),
            lang_out: json!({"record":"ItemRes"}),
            origin: Some(origin),
            transport_plan: Some(plan),
        }],
        None,
        Vec::new(),
        None,
    );

    // 1. Sticky `budget_failure` and `eval_failure` are NOT erased into `Defer` when a 2nd
    //    `fetch()` runs (both immediately AND after `route.deadline_ms` expires!).
    for (case_name, resp_headers, resp_body, expected_code) in [
        (
            "budget_failure",
            vec![("x-ok".to_owned(), "yes".to_owned())],
            vec![b'x'; 256], // exceeds response_bytes == 128
            "budget",
        ),
        (
            "eval_failure",
            Vec::new(), // missing required header `x-ok: yes`
            br#"{"label":"Bad"}"#.to_vec(),
            "protocol",
        ),
    ] {
        // 1a. Immediate 2nd fetch after sticky failure: 2nd fetch returns Denied (not Cancelled),
        //     sticky failure wins and emits error replay (never Defer!).
        let second_was_denied = Arc::new(AtomicBool::new(false));
        let second_denied_c = Arc::clone(&second_was_denied);
        let hdrs = resp_headers.clone();
        let body = resp_body.clone();
        let transport = Arc::new(ClosureHttpSsrTransport::new(move |_| {
            SsrHttpOutcome::Response(SsrHttpResponse {
                status: 200,
                headers: hdrs.clone(),
                body: body.clone(),
            })
        }));
        let reg = SsrCapabilityRegistry::new().register_trusted_fn("fetch_item", move |ctx| {
            let _ = ctx.fetcher.fetch(SsrMediatedFetchRequest::get("/api/item"));
            let second = ctx.fetcher.fetch(SsrMediatedFetchRequest::get("/api/item"));
            if matches!(second, Err(SsrMediatedFetchError::Denied(_))) {
                second_denied_c.store(true, Ordering::SeqCst);
            }
            SsrQueryOutcome::OkJson(r#"{"label":"ShouldNotPass"}"#.to_owned())
        });
        let mut actor = InProcessActorEngine::new();
        let mut broker = InProcessBrokerEngine::new();
        let mut out = Vec::new();
        let rep = stream_page(
            &bundle,
            &SsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_capabilities(reg),
            &mut actor,
            &mut broker,
            transport,
            &mut out,
        )
        .unwrap();
        assert!(
            second_was_denied.load(Ordering::SeqCst),
            "{case_name}: 2nd fetch must fail with Denied"
        );
        assert_eq!(rep.queries_deferred, 0, "{case_name}: must NOT defer");
        let replays = extract_replay_entries(&String::from_utf8(out).unwrap());
        assert_eq!(replays.len(), 1, "{case_name}");
        assert_eq!(replays[0]["kind"], "error", "{case_name}");
        assert_eq!(replays[0]["code"], expected_code, "{case_name}");

        // 1b. 2nd fetch AFTER `route.deadline_ms` expires under longer `ssr_deadline_ms`:
        //     `state.dispatched` check fires BEFORE deadline check -> 2nd fetch sees `Denied`
        //     (never `Cancelled`), and stream NEVER erases sticky failure into `Defer`!
        let mut short_dl_bundle = bundle.clone();
        short_dl_bundle.manifest.routes[0].deadline_ms = Some(150);
        let second_after_dl_denied = Arc::new(AtomicBool::new(false));
        let second_after_dl_c = Arc::clone(&second_after_dl_denied);
        let (done_tx, done_rx) = mpsc::channel::<()>();
        let hdrs2 = resp_headers;
        let body2 = resp_body;
        let transport2 = Arc::new(ClosureHttpSsrTransport::new(move |_| {
            SsrHttpOutcome::Response(SsrHttpResponse {
                status: 200,
                headers: hdrs2.clone(),
                body: body2.clone(),
            })
        }));
        let reg2 = SsrCapabilityRegistry::new().register_trusted_fn("fetch_item", move |ctx| {
            let _ = ctx.fetcher.fetch(SsrMediatedFetchRequest::get("/api/item"));
            thread::sleep(Duration::from_millis(180));
            let second = ctx.fetcher.fetch(SsrMediatedFetchRequest::get("/api/item"));
            if matches!(second, Err(SsrMediatedFetchError::Denied(_))) {
                second_after_dl_c.store(true, Ordering::SeqCst);
            }
            let _ = done_tx.send(());
            SsrQueryOutcome::OkJson(r#"{"label":"ShouldNotPass"}"#.to_owned())
        });
        let mut actor = InProcessActorEngine::new();
        let mut broker = InProcessBrokerEngine::new();
        let mut out = Vec::new();
        let rep2 = stream_page(
            &short_dl_bundle,
            &SsrRequest::new("/", "")
                .with_deadline_ms(2_000)
                .with_capabilities(reg2),
            &mut actor,
            &mut broker,
            transport2,
            &mut out,
        )
        .unwrap();
        done_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("worker finishes");
        assert!(
            second_after_dl_denied.load(Ordering::SeqCst),
            "{case_name}: 2nd fetch after route.deadline_ms must return Denied (not Cancelled)"
        );
        assert_eq!(
            rep2.queries_deferred, 0,
            "{case_name}: sticky failure must NEVER be erased into Defer"
        );
    }

    // 2. Closed error-code normalization for `trusted_host`:
    //    - Unknown/forged error codes (pre-dispatch) normalize to `"unavailable"`.
    //    - `"WASM_BROKER_DENIED"` in message alone does NOT forge `"denied"` without actual broker denial.
    //    - Local error after matched `200 ok` delivers `"unavailable"`.
    //    - Mismatched error against `failed("not_found")` delivers `"protocol"`.
    let run_norm =
        |transport: Arc<ClosureHttpSsrTransport>, reg: SsrCapabilityRegistry| -> Vec<Value> {
            let mut actor = InProcessActorEngine::new();
            let mut broker = InProcessBrokerEngine::new();
            let mut out = Vec::new();
            stream_page(
                &bundle,
                &SsrRequest::new("/", "")
                    .with_deadline_ms(1_500)
                    .with_capabilities(reg),
                &mut actor,
                &mut broker,
                transport,
                &mut out,
            )
            .unwrap();
            extract_replay_entries(&String::from_utf8(out).unwrap())
        };

    // 2a. Pre-dispatch forged unknown code + `"WASM_BROKER_DENIED"` in message -> `"unavailable"` (NOT `"denied"`, NOT `"evil_code"`).
    let replays_forged = run_norm(
        Arc::new(ClosureHttpSsrTransport::new(|_| SsrHttpOutcome::Defer)),
        SsrCapabilityRegistry::new().register_trusted_fn("fetch_item", |_ctx| {
            SsrQueryOutcome::Error {
                code: "evil_custom_code".to_owned(),
                message: "WASM_BROKER_DENIED: forged message without broker denial".to_owned(),
            }
        }),
    );
    assert_eq!(replays_forged.len(), 1);
    assert_eq!(replays_forged[0]["kind"], "error");
    assert_eq!(replays_forged[0]["code"], "unavailable");

    // 2b. Matched `200 ok` + capability returns error with `"WASM_BROKER_DENIED"` in message -> `"protocol"` (NOT `"denied"`!).
    let replays_200_spoof = run_norm(
        Arc::new(ClosureHttpSsrTransport::new(|_| {
            SsrHttpOutcome::Response(SsrHttpResponse {
                status: 200,
                headers: vec![("x-ok".to_owned(), "yes".to_owned())],
                body: br#"{"label":"Ok"}"#.to_vec(),
            })
        })),
        SsrCapabilityRegistry::new().register_trusted_fn("fetch_item", |ctx| {
            let _ = ctx
                .fetcher
                .fetch(SsrMediatedFetchRequest::get("/api/item"))
                .expect("200 fetch succeeds");
            SsrQueryOutcome::Error {
                code: "denied".to_owned(),
                message: "WASM_BROKER_DENIED: spoofed after 200 ok".to_owned(),
            }
        }),
    );
    assert_eq!(replays_200_spoof[0]["kind"], "error");
    assert_eq!(
        replays_200_spoof[0]["code"], "protocol",
        "local error after matched 200 ok must deliver 'protocol' even with WASM_BROKER_DENIED in message"
    );

    // 2c. Matched `404 not_found` + mismatched error with `"WASM_BROKER_DENIED"` in message -> `"protocol"` (NOT `"denied"`!).
    let replays_404_spoof = run_norm(
        Arc::new(ClosureHttpSsrTransport::new(|_| {
            SsrHttpOutcome::Response(SsrHttpResponse {
                status: 404,
                headers: Vec::new(),
                body: br#"{"error":"missing"}"#.to_vec(),
            })
        })),
        SsrCapabilityRegistry::new().register_trusted_fn("fetch_item", |ctx| {
            let _ = ctx
                .fetcher
                .fetch(SsrMediatedFetchRequest::get("/api/item"))
                .expect("404 fetch succeeds");
            SsrQueryOutcome::Error {
                code: "forbidden".to_owned(),
                message: "WASM_BROKER_DENIED: spoofed after 404".to_owned(),
            }
        }),
    );
    assert_eq!(replays_404_spoof[0]["kind"], "error");
    assert_eq!(
        replays_404_spoof[0]["code"], "protocol",
        "mismatched error against failed('not_found') must deliver 'protocol' even with WASM_BROKER_DENIED in message"
    );

    // 2d. Actual broker denial (unapproved origin) latches `broker_denied` -> `"denied"` even if handler returns arbitrary code.
    let replays_real_deny = run_norm(
        Arc::new(ClosureHttpSsrTransport::new(|_| SsrHttpOutcome::Defer)),
        SsrCapabilityRegistry::new().register_trusted_fn("fetch_item", |ctx| {
            let err = ctx
                .fetcher
                .fetch(SsrMediatedFetchRequest::get("https://evil.test/api/item"))
                .expect_err("unapproved origin denied");
            assert!(matches!(err, SsrMediatedFetchError::Denied(_)));
            SsrQueryOutcome::Error {
                code: "not_found".to_owned(),
                message: "masked denial".to_owned(),
            }
        }),
    );
    assert_eq!(replays_real_deny[0]["kind"], "error");
    assert_eq!(replays_real_deny[0]["code"], "denied");
}

#[test]
fn worker_permit_17_query_batch_and_followup_chaining_completes_without_saturation() {
    // Emits 17 concurrent OP_QUERY effects on mount (exceeding MAX_CONCURRENT_SSR_QUERIES=16),
    // and chains a follow-up query #18 when query #17 delivers. Verifies WorkerPermit drop order
    // releases permits strictly before `WorkerMsg::Completed` so all 18 queries complete cleanly.
    let bundle = compile_catalog_bundle();

    struct ChainingActor {
        delivered: Vec<u32>,
    }
    impl ActorEngine for ChainingActor {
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
            let effects: Vec<EffectIntent> = (1..=17u32)
                .map(|id| EffectIntent::Fetch {
                    effect_id: id,
                    actor_idx: 0,
                    op_kind: OP_QUERY,
                    operation: "list_items".to_owned(),
                    body_json: format!(r#"{{"filter":"q{id}"}}"#),
                })
                .collect();
            let frame = encode_ssr_frame(
                &[SsrChunk {
                    actor_idx: 0,
                    slot_id: "a0".to_owned(),
                    actor_name: "catalog".to_owned(),
                    html: "<p>Mount17</p>".to_owned(),
                }],
                &effects,
                TelemetryStats::default(),
            );
            (0, frame)
        }
        fn deliver_response(&mut self, payload: &[u8]) -> (i32, Vec<u8>) {
            let effect_id = u32::from_le_bytes(payload[..4].try_into().unwrap());
            self.delivered.push(effect_id);
            let follow_up = if effect_id == 17 {
                vec![EffectIntent::Fetch {
                    effect_id: 18,
                    actor_idx: 0,
                    op_kind: OP_QUERY,
                    operation: "list_items".to_owned(),
                    body_json: r#"{"filter":"followup18"}"#.to_owned(),
                }]
            } else {
                Vec::new()
            };
            let frame = encode_ssr_frame(
                &[SsrChunk {
                    actor_idx: 0,
                    slot_id: "a0".to_owned(),
                    actor_name: "catalog".to_owned(),
                    html: format!("<p>Delivered:{}</p>", self.delivered.len()),
                }],
                &follow_up,
                TelemetryStats::default(),
            );
            (0, frame)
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

    let transport = Arc::new(ClosureSsrTransport::new(|req| {
        // Stagger early queries slightly so fast completions race against remaining workers.
        if req.effect_id <= 15 {
            thread::sleep(Duration::from_millis(8));
        }
        SsrQueryOutcome::OkJson(
            json!({ "items": [{ "id": format!("id-{}", req.effect_id), "name": "ok" }] })
                .to_string(),
        )
    }));
    let mut actor = ChainingActor {
        delivered: Vec::new(),
    };
    let mut broker = InProcessBrokerEngine::new();
    let mut out = Vec::new();
    let rep = stream_page(
        &bundle,
        &SsrRequest::new("/", "").with_deadline_ms(3_000),
        &mut actor,
        &mut broker,
        transport,
        &mut out,
    )
    .expect("17-query + follow-up stream must succeed");

    assert_eq!(rep.queries_dispatched, 18, "{rep:?}");
    assert_eq!(rep.queries_completed, 18, "{rep:?}");
    assert_eq!(rep.queries_deferred, 0, "{rep:?}");
    assert_eq!(rep.queries_timed_out, 0, "{rep:?}");
    assert_eq!(rep.replay_entries_emitted, 18, "{rep:?}");
    assert_eq!(actor.delivered.len(), 18);
    assert!(actor.delivered.contains(&17));
    assert!(actor.delivered.contains(&18));
}

#[test]
fn third_party_forward_headers_stripped_end_to_end_on_trusted_host_and_confined_wasm() {
    let source = r#"
app "ThirdParty Header Strip" {
  layout main;

  record ItemRes { label: text; }
  capability fetch_item query(text) -> ItemRes;

  actor main {
    uses fetch_item;
    resource item: ItemRes = fetch_item("q1");
    view {
      <section>
        {#if has_value(item.data)}
          <p class="ok">{value_or(item.data, ItemRes { label: "" }).label}</p>
        {:else}
          <p class="loading">Loading</p>
        {/if}
      </section>
    }
  }
}
"#;
    let origin = "https://thirdparty.example.test";
    let make_plan = || {
        json!({
            "schema_version": 1,
            "family": "transport",
            "audience": "ssr-test-api",
            "destination": origin,
            "transport": {
                "origin": origin,
                "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"item"}],
                "query": {},
                "method": "GET",
                "headers": {},
                "credential_headers": {},
                "credentials": "omit",
                "request_bytes": 2048,
                "response_bytes": 2048,
                "deadline_ms": 5000,
                "evaluator": {
                    "schema_version": 1,
                    "rules": [{
                        "status": 200,
                        "body_sha256": null,
                        "headers": {},
                        "verdict": "applied",
                        "completion": { "tag": "ok", "variant": null }
                    }]
                }
            }
        })
    };

    // 1. `trusted_host` third-party route strips `SsrHostContext::forward_headers` end-to-end.
    let (trusted_bundle, _) = compile_neutral_ssr_bundle(
        source,
        "main",
        "tp.trusted",
        Trust::TrustedHost,
        json!({ "ItemRes": { "label": "text" } }),
        json!({}),
        json!({ "ItemRes": { "kind": "record", "fields": { "label": { "kind": "text" } } } }),
        &[NeutralOpSpec {
            name: "fetch_item",
            kind: "query",
            input_schema: json!({"kind":"text"}),
            output_schema: json!({"kind":"named","name":"ItemRes"}),
            lang_in: json!("text"),
            lang_out: json!({"record":"ItemRes"}),
            origin: Some(origin),
            transport_plan: Some(make_plan()),
        }],
        None,
        Vec::new(),
        None,
    );
    let trusted_seen_headers: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let trusted_hdrs_c = Arc::clone(&trusted_seen_headers);
    let trusted_transport = Arc::new(ClosureHttpSsrTransport::new(move |req| {
        assert_eq!(req.origin.as_deref(), Some(origin));
        *trusted_hdrs_c.lock().unwrap() = req.headers.keys().cloned().collect();
        SsrHttpOutcome::Response(SsrHttpResponse {
            status: 200,
            headers: vec![("content-type".to_owned(), "application/json".to_owned())],
            body: br#"{"label":"TrustedSafe"}"#.to_vec(),
        })
    }));
    let trusted_reg = SsrCapabilityRegistry::new().register_trusted_fn("fetch_item", |ctx| {
        let resp = ctx
            .fetcher
            .fetch(SsrMediatedFetchRequest::get("/api/item"))
            .expect("trusted third-party fetch");
        SsrQueryOutcome::OkJson(String::from_utf8(resp.body).unwrap())
    });
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut out = Vec::new();
    let rep_t = stream_page(
        &trusted_bundle,
        &SsrRequest::new("/", "")
            .with_deadline_ms(1_500)
            .with_host(
                SsrHostContext::new()
                    .with_forward_header("Authorization", "Bearer top-secret")
                    .with_forward_header("Cookie", "sid=12345"),
            )
            .with_capabilities(trusted_reg),
        &mut actor,
        &mut broker,
        trusted_transport,
        &mut out,
    )
    .unwrap();
    assert_eq!(rep_t.queries_completed, 1);
    assert!(String::from_utf8(out).unwrap().contains(">TrustedSafe<"));
    let t_hdrs = trusted_seen_headers.lock().unwrap().clone();
    assert!(
        !t_hdrs.iter().any(|k| k == "authorization" || k == "cookie"),
        "trusted_host must strip forwarded host headers on third-party origin, saw: {t_hdrs:?}"
    );

    // 2. `confined_wasm` third-party route strips `SsrHostContext::forward_headers` end-to-end.
    let (wasm_bundle, cap_digest) = compile_neutral_ssr_bundle(
        source,
        "main",
        "tp.gateway",
        Trust::ConfinedWasm,
        json!({ "ItemRes": { "label": "text" } }),
        json!({}),
        json!({ "ItemRes": { "kind": "record", "fields": { "label": { "kind": "text" } } } }),
        &[NeutralOpSpec {
            name: "fetch_item",
            kind: "query",
            input_schema: json!({"kind":"text"}),
            output_schema: json!({"kind":"named","name":"ItemRes"}),
            lang_in: json!("text"),
            lang_out: json!({"record":"ItemRes"}),
            origin: Some(origin),
            transport_plan: Some(make_plan()),
        }],
        None,
        Vec::new(),
        None,
    );
    let origin_id = wasm_bundle.manifest.origins[origin];
    let gw_plan = json!({
        "version": 1,
        "ops": [{
            "op_id": 1,
            "operation": "fetch_item",
            "kind": "http",
            "origin_id": origin_id,
            "origin": origin,
            "method": "GET",
            "credentials": 0,
            "path_template": "/api/item",
            "body_mode": "none"
        }]
    })
    .to_string();
    let gw = InProcessGatewayCapability::from_plan_json(gw_plan)
        .expect("gateway plan")
        .with_source_digest(&cap_digest);
    let wasm_seen_headers: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let wasm_hdrs_c = Arc::clone(&wasm_seen_headers);
    let wasm_transport = Arc::new(ClosureHttpSsrTransport::new(move |req| {
        assert_eq!(req.origin.as_deref(), Some(origin));
        *wasm_hdrs_c.lock().unwrap() = req.headers.keys().cloned().collect();
        SsrHttpOutcome::Response(SsrHttpResponse {
            status: 200,
            headers: vec![("content-type".to_owned(), "application/json".to_owned())],
            body: br#"{"label":"WasmSafe"}"#.to_vec(),
        })
    }));
    let wasm_reg = SsrCapabilityRegistry::new().register_wasm("tp.gateway", gw);
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut out = Vec::new();
    let rep_w = stream_page(
        &wasm_bundle,
        &SsrRequest::new("/", "")
            .with_deadline_ms(1_500)
            .with_host(
                SsrHostContext::new()
                    .with_forward_header("Authorization", "Bearer top-secret")
                    .with_forward_header("Cookie", "sid=12345"),
            )
            .with_capabilities(wasm_reg),
        &mut actor,
        &mut broker,
        wasm_transport,
        &mut out,
    )
    .unwrap();
    assert_eq!(rep_w.queries_completed, 1);
    assert!(String::from_utf8(out).unwrap().contains(">WasmSafe<"));
    let w_hdrs = wasm_seen_headers.lock().unwrap().clone();
    assert!(
        !w_hdrs.iter().any(|k| k == "authorization" || k == "cookie"),
        "confined_wasm must strip forwarded host headers on third-party origin, saw: {w_hdrs:?}"
    );
}

#[test]
fn http_server_with_capabilities_streams_trusted_host_and_confined_wasm_end_to_end() {
    let source = r#"
app "HTTP Capabilities SSR" {
  layout main;

  record ProfileRes { name: text; }
  capability load_profile query(text) -> ProfileRes;

  actor main {
    uses load_profile;
    resource prof: ProfileRes = load_profile("viewer");
    view {
      <section>
        {#if has_value(prof.data)}
          <p class="profile">{value_or(prof.data, ProfileRes { name: "" }).name}</p>
        {:else}
          <p class="loading">Loading</p>
        {/if}
      </section>
    }
  }
}
"#;
    let origin = "https://httpcap.example.test";
    let plan = json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "ssr-test-api",
        "destination": origin,
        "transport": {
            "origin": origin,
            "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"profile"}],
            "query": {},
            "method": "GET",
            "headers": {},
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 2048,
            "response_bytes": 2048,
            "deadline_ms": 5000,
            "evaluator": {
                "schema_version": 1,
                "rules": [{
                    "status": 200,
                    "body_sha256": null,
                    "headers": {},
                    "verdict": "applied",
                    "completion": { "tag": "ok", "variant": null }
                }]
            }
        }
    });

    let (bundle, _) = compile_neutral_ssr_bundle(
        source,
        "main",
        "httpcap.trusted",
        Trust::TrustedHost,
        json!({ "ProfileRes": { "name": "text" } }),
        json!({}),
        json!({ "ProfileRes": { "kind": "record", "fields": { "name": { "kind": "text" } } } }),
        &[NeutralOpSpec {
            name: "load_profile",
            kind: "query",
            input_schema: json!({"kind":"text"}),
            output_schema: json!({"kind":"named","name":"ProfileRes"}),
            lang_in: json!("text"),
            lang_out: json!({"record":"ProfileRes"}),
            origin: Some(origin),
            transport_plan: Some(plan),
        }],
        None,
        Vec::new(),
        None,
    );
    let bundle = Arc::new(with_dummy_http_runtimes(bundle));
    let port = 8080u16;

    let caps = SsrCapabilityRegistry::new().register_trusted_fn("httpcap.trusted", |ctx| {
        let resp = ctx
            .fetcher
            .fetch(SsrMediatedFetchRequest::get("/api/profile"))
            .expect("http server trusted_host fetch");
        SsrQueryOutcome::OkJson(String::from_utf8(resp.body).unwrap())
    });
    let opts = SsrServerOptions::static_only(1_500)
        .with_transport(Arc::new(ClosureHttpSsrTransport::new(|req| {
            assert_eq!(req.url, "https://httpcap.example.test/api/profile");
            SsrHttpOutcome::Response(SsrHttpResponse {
                status: 200,
                headers: vec![("content-type".to_owned(), "application/json".to_owned())],
                body: br#"{"name":"Grace Hopper"}"#.to_vec(),
            })
        })))
        .with_capabilities(caps);

    let mut raw_req = Cursor::new(format!(
        "GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    ));
    let mut raw_resp = Vec::new();
    handle_http_bytes(Arc::clone(&bundle), port, opts, &mut raw_req, &mut raw_resp)
        .expect("handle_http_bytes with capabilities must succeed");

    let split = raw_resp.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = std::str::from_utf8(&raw_resp[..split]).unwrap();
    assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
    assert!(head.contains("Transfer-Encoding: chunked\r\n"), "{head}");

    let body = decode_chunked_http_body(&raw_resp[split + 4..]);
    assert!(body.contains(">Grace Hopper<"), "{body}");
    assert!(body.contains("wodget-stream-complete"), "{body}");
    let replays = extract_replay_entries(&body);
    assert_eq!(replays.len(), 1);
    assert_eq!(replays[0]["op"], "load_profile");
    assert_eq!(replays[0]["kind"], "ok");
}

#[test]
fn neutral_malformed_json_applied_failed_verdict_post_broker_deadline_and_duplicate_header_budget()
{
    use wodget::wasm::{NeutralResponseCompletion, NeutralResponseRule};
    use wodget_ssr::{
        ClosureHttpSsrTransport, InProcessGatewayCapability, SsrCapabilityRegistry, SsrHttpOutcome,
        SsrHttpResponse, SsrMediatedFetchRequest, sha256_hex,
    };

    let build_ping_plan = |origin: &str| {
        json!({
            "schema_version": 1,
            "family": "transport",
            "audience": "ssr-test-api",
            "destination": origin,
            "transport": {
                "origin": origin,
                "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"ping"}],
                "query": {},
                "method": "GET",
                "headers": {},
                "credential_headers": {},
                "credentials": "omit",
                "request_bytes": 2048,
                "response_bytes": 2048,
                "deadline_ms": 5000,
                "evaluator": {
                    "schema_version": 1,
                    "rules": [{
                        "status": 200,
                        "body_sha256": null,
                        "headers": {},
                        "verdict": "applied",
                        "completion": { "tag": "ok", "variant": null }
                    }]
                }
            }
        })
    };

    // 1. Direct neutral parity:
    //    (a) HTTP 200 with malformed JSON and no variant constraint -> `protocol` (never `ok`).
    //    (b) HTTP 409 with `verdict: "applied"` + `completion: failed("conflict")` -> `protocol` (never `conflict`).
    //    (c) Duplicate headers coalesce like Fetch `Headers` against `max_response_headers = 1` and exact byte limit.
    let direct_source = r#"
app "Neutral Direct Parity" {
  layout shell;
  record PingRes { ok: bool; }
  capability ping query(text)->PingRes;
  actor main {
    uses ping;
    resource res: PingRes = ping("go");
    view {
      <section class="panel">
        {#if has_value(res.data)}
          <p class="ok">ok</p>
        {:else}
          <p class="err">{value_or(res.error, "loading")}</p>
        {/if}
      </section>
    }
  }
}
"#;
    let origin = "https://parity.example.test";
    let (mut direct_bundle, _) = compile_neutral_ssr_bundle(
        direct_source,
        "main",
        "parity.direct",
        Trust::TrustedHost,
        json!({ "PingRes": { "ok": "bool" } }),
        json!({}),
        json!({ "PingRes": { "kind": "record", "fields": { "ok": { "kind": "bool" } } } }),
        &[NeutralOpSpec {
            name: "ping",
            kind: "query",
            input_schema: json!({"kind":"text"}),
            output_schema: json!({"kind":"named","name":"PingRes"}),
            lang_in: json!("text"),
            lang_out: json!({"record":"PingRes"}),
            origin: Some(origin),
            transport_plan: Some(build_ping_plan(origin)),
        }],
        None,
        Vec::new(),
        None,
    );
    direct_bundle.manifest.capabilities.approved[0].trust = "direct_broker".to_owned();
    // Inject a synthetic 409 rule with `verdict: "applied"` + `completion: failed("conflict")`
    // to verify SSR rejects mismatched verdict/completion just like browser `caps.rs`.
    direct_bundle.manifest.routes[0]
        .neutral_responses
        .push(NeutralResponseRule {
            status: 409,
            body_sha256: None,
            headers: std::collections::BTreeMap::new(),
            verdict: "applied".to_owned(),
            completion: NeutralResponseCompletion {
                tag: "failed".to_owned(),
                variant: None,
                code: Some("conflict".to_owned()),
            },
        });
    // Restrict header count to 1 and response_bytes to 20 (`"x-tag"` 5 + `"a, b"` 4 + `{"ok":true}` 11 = 20 exact!).
    direct_bundle.manifest.routes[0].max_response_headers = Some(1);
    direct_bundle.manifest.routes[0].response_bytes = 20;

    // 1a. Malformed JSON on HTTP 200 -> `protocol`
    {
        let mut actor = InProcessActorEngine::new();
        let mut broker = InProcessBrokerEngine::new();
        let transport = Arc::new(ClosureHttpSsrTransport::new(|_| {
            SsrHttpOutcome::Response(SsrHttpResponse {
                status: 200,
                headers: Vec::new(),
                body: b"{not-json".to_vec(),
            })
        }));
        let mut html = Vec::new();
        let report = stream_page(
            &direct_bundle,
            &SsrRequest::new("/", "").with_deadline_ms(1_500),
            &mut actor,
            &mut broker,
            transport,
            &mut html,
        )
        .expect("malformed JSON stream");
        assert_eq!(report.queries_failed, 1);
        let replays = extract_replay_entries(&String::from_utf8(html).unwrap());
        assert_eq!(replays.len(), 1);
        assert_eq!(replays[0]["kind"], "error");
        assert_eq!(replays[0]["code"], "protocol");
    }

    // 1b. HTTP 409 with `applied` verdict + `failed` completion -> `protocol` (never `conflict`)
    {
        let mut actor = InProcessActorEngine::new();
        let mut broker = InProcessBrokerEngine::new();
        let transport = Arc::new(ClosureHttpSsrTransport::new(|_| {
            SsrHttpOutcome::Response(SsrHttpResponse {
                status: 409,
                headers: Vec::new(),
                body: b"{}".to_vec(),
            })
        }));
        let mut html = Vec::new();
        let report = stream_page(
            &direct_bundle,
            &SsrRequest::new("/", "").with_deadline_ms(1_500),
            &mut actor,
            &mut broker,
            transport,
            &mut html,
        )
        .expect("applied+failed stream");
        assert_eq!(report.queries_failed, 1);
        let replays = extract_replay_entries(&String::from_utf8(html).unwrap());
        assert_eq!(replays.len(), 1);
        assert_eq!(replays[0]["kind"], "error");
        assert_eq!(replays[0]["code"], "protocol");
    }

    // 1c. Duplicate headers coalesce to 1 Fetch header (9 B headers + 11 B body = 20 B <= 20 B) -> `ok`
    {
        let mut actor = InProcessActorEngine::new();
        let mut broker = InProcessBrokerEngine::new();
        let transport = Arc::new(ClosureHttpSsrTransport::new(|_| {
            SsrHttpOutcome::Response(SsrHttpResponse {
                status: 200,
                headers: vec![
                    ("X-Tag".to_owned(), " a ".to_owned()),
                    ("x-tag".to_owned(), " b ".to_owned()),
                ],
                body: br#"{"ok":true}"#.to_vec(),
            })
        }));
        let mut html = Vec::new();
        let report = stream_page(
            &direct_bundle,
            &SsrRequest::new("/", "").with_deadline_ms(1_500),
            &mut actor,
            &mut broker,
            transport,
            &mut html,
        )
        .expect("coalesced duplicate headers stream");
        assert_eq!(report.queries_completed, 1);
        let replays = extract_replay_entries(&String::from_utf8(html).unwrap());
        assert_eq!(replays.len(), 1);
        assert_eq!(replays[0]["kind"], "ok");
    }

    // 2. Post-broker deadline recalculation on BOTH `trusted_host` and `confined_wasm`:
    //    Slow BrokerEngine adds 350ms during `CMD_ISSUE`; with `ssr_deadline_ms = 1500`,
    //    `execute_http` must receive `deadline_ms <= 1250` (not ~1490ms).
    struct SlowIssueBroker {
        inner: InProcessBrokerEngine,
        delay: Duration,
        issue_delayed: usize,
    }
    impl BrokerEngine for SlowIssueBroker {
        fn init(&mut self, bytes: &[u8]) -> i32 {
            self.inner.init(bytes)
        }
        fn check_plan(&mut self, bytes: &[u8]) -> i32 {
            self.inner.check_plan(bytes)
        }
        fn step(&mut self, cmd_bytes: &[u8]) -> (i32, Vec<u8>) {
            if matches!(
                fetch_broker_wasm::wire::decode_frame(cmd_bytes).map(|f| f.command),
                Ok(fetch_boundary_checked::mediation::Command::Issue { .. })
            ) {
                self.issue_delayed += 1;
                thread::sleep(self.delay);
            }
            self.inner.step(cmd_bytes)
        }
    }

    // 2a. `trusted_host`
    {
        let (th_bundle, _) = compile_neutral_ssr_bundle(
            direct_source,
            "main",
            "parity.trusted",
            Trust::TrustedHost,
            json!({ "PingRes": { "ok": "bool" } }),
            json!({}),
            json!({ "PingRes": { "kind": "record", "fields": { "ok": { "kind": "bool" } } } }),
            &[NeutralOpSpec {
                name: "ping",
                kind: "query",
                input_schema: json!({"kind":"text"}),
                output_schema: json!({"kind":"named","name":"PingRes"}),
                lang_in: json!("text"),
                lang_out: json!({"record":"PingRes"}),
                origin: Some(origin),
                transport_plan: Some(build_ping_plan(origin)),
            }],
            None,
            Vec::new(),
            None,
        );
        let seen_deadline = Arc::new(Mutex::new(None::<u64>));
        let seen_clone = Arc::clone(&seen_deadline);
        let transport = Arc::new(ClosureHttpSsrTransport::new(move |req| {
            *seen_clone.lock().unwrap() = Some(req.deadline_ms);
            SsrHttpOutcome::Response(SsrHttpResponse {
                status: 200,
                headers: Vec::new(),
                body: br#"{"ok":true}"#.to_vec(),
            })
        }));
        let caps = SsrCapabilityRegistry::new().register_trusted_fn("parity.trusted", |ctx| {
            let resp = ctx
                .fetcher
                .fetch(SsrMediatedFetchRequest::get("/api/ping"))
                .expect("trusted fetch");
            SsrQueryOutcome::OkJson(String::from_utf8(resp.body).unwrap())
        });
        let mut actor = InProcessActorEngine::new();
        let mut broker = SlowIssueBroker {
            inner: InProcessBrokerEngine::new(),
            delay: Duration::from_millis(350),
            issue_delayed: 0,
        };
        let mut html = Vec::new();
        let report = stream_page(
            &th_bundle,
            &SsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_capabilities(caps),
            &mut actor,
            &mut broker,
            transport,
            &mut html,
        )
        .expect("trusted_host slow broker stream");
        assert_eq!(report.queries_completed, 1);
        assert_eq!(broker.issue_delayed, 1, "expected 1 delayed CMD_ISSUE");
        let supplied = seen_deadline
            .lock()
            .unwrap()
            .expect("transport deadline recorded");
        assert!(
            supplied <= 1_250,
            "trusted_host transport deadline must deduct 350ms broker wait (got {supplied}ms vs 1500ms total)"
        );
    }

    // 2b. `confined_wasm`
    {
        let fake_wasm = b"fake-confined-wasm-bytes-for-deadline-test";
        let digest = sha256_hex(fake_wasm);
        let (cw_bundle, _) = compile_neutral_ssr_bundle(
            direct_source,
            "main",
            "parity.wasm",
            Trust::ConfinedWasm,
            json!({ "PingRes": { "ok": "bool" } }),
            json!({}),
            json!({ "PingRes": { "kind": "record", "fields": { "ok": { "kind": "bool" } } } }),
            &[NeutralOpSpec {
                name: "ping",
                kind: "query",
                input_schema: json!({"kind":"text"}),
                output_schema: json!({"kind":"named","name":"PingRes"}),
                lang_in: json!("text"),
                lang_out: json!({"record":"PingRes"}),
                origin: Some(origin),
                transport_plan: Some(build_ping_plan(origin)),
            }],
            Some(digest),
            Vec::new(),
            None,
        );
        let origin_id = *cw_bundle.manifest.origins.get(origin).expect("origin_id");
        let gw_plan = json!({
            "version": 1,
            "ops": [{
                "op_id": 1,
                "operation": "ping",
                "kind": "http",
                "origin_id": origin_id,
                "origin": origin,
                "method": "GET",
                "credentials": 0,
                "path_template": "/api/ping",
                "body_mode": "none",
                "max_response_bytes": 65536
            }]
        })
        .to_string();
        let gw = InProcessGatewayCapability::from_plan_json(gw_plan.as_bytes())
            .unwrap()
            .with_wasm_bytes_digest(fake_wasm)
            .with_allowed_imports(Vec::<String>::new());
        let caps = SsrCapabilityRegistry::new().register_wasm("parity.wasm", gw);

        let seen_deadline = Arc::new(Mutex::new(None::<u64>));
        let seen_clone = Arc::clone(&seen_deadline);
        let transport = Arc::new(ClosureHttpSsrTransport::new(move |req| {
            *seen_clone.lock().unwrap() = Some(req.deadline_ms);
            SsrHttpOutcome::Response(SsrHttpResponse {
                status: 200,
                headers: Vec::new(),
                body: br#"{"ok":true}"#.to_vec(),
            })
        }));
        let mut actor = InProcessActorEngine::new();
        let mut broker = SlowIssueBroker {
            inner: InProcessBrokerEngine::new(),
            delay: Duration::from_millis(350),
            issue_delayed: 0,
        };
        let mut html = Vec::new();
        let report = stream_page(
            &cw_bundle,
            &SsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_capabilities(caps),
            &mut actor,
            &mut broker,
            transport,
            &mut html,
        )
        .expect("confined_wasm slow broker stream");
        assert_eq!(report.queries_completed, 1);
        assert_eq!(broker.issue_delayed, 1, "expected 1 delayed CMD_ISSUE");
        let supplied = seen_deadline
            .lock()
            .unwrap()
            .expect("transport deadline recorded");
        assert!(
            supplied <= 1_250,
            "confined_wasm transport deadline must deduct 350ms broker wait (got {supplied}ms vs 1500ms total)"
        );
    }
}

// ============================================================================
// Embedded Provider-Neutral Streaming SSR Tests (Sections 1, 3-12, 14, 17)
// ============================================================================

/// Minimal zero-dependency, `#![forbid(unsafe_code)]` single-thread async
/// executor built solely on `std::task::Wake` + `Condvar`.
fn block_on_std<F: std::future::Future>(fut: F) -> F::Output {
    use std::sync::Condvar;
    use std::task::{Context, Poll, Wake, Waker};

    struct CondWaker {
        ready: Mutex<bool>,
        cv: Condvar,
    }
    impl Wake for CondWaker {
        fn wake(self: Arc<Self>) {
            *self.ready.lock().unwrap() = true;
            self.cv.notify_one();
        }
        fn wake_by_ref(self: &Arc<Self>) {
            *self.ready.lock().unwrap() = true;
            self.cv.notify_one();
        }
    }

    let state = Arc::new(CondWaker {
        ready: Mutex::new(true),
        cv: Condvar::new(),
    });
    let waker = Waker::from(Arc::clone(&state));
    let mut cx = Context::from_waker(&waker);
    let mut fut = std::pin::pin!(fut);

    loop {
        *state.ready.lock().unwrap() = false;
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(out) => return out,
            Poll::Pending => {
                let mut ready = state.ready.lock().unwrap();
                while !*ready {
                    ready = state.cv.wait(ready).unwrap();
                }
            }
        }
    }
}

/// Polls two futures concurrently on the same task until both resolve.
async fn join2_std<A, B>(a: A, b: B) -> (A::Output, B::Output)
where
    A: std::future::Future,
    B: std::future::Future,
{
    use std::task::Poll;

    let mut a = std::pin::pin!(a);
    let mut b = std::pin::pin!(b);
    let mut out_a = None;
    let mut out_b = None;
    std::future::poll_fn(|cx| {
        if out_a.is_none()
            && let Poll::Ready(v) = a.as_mut().poll(cx)
        {
            out_a = Some(v);
        }
        if out_b.is_none()
            && let Poll::Ready(v) = b.as_mut().poll(cx)
        {
            out_b = Some(v);
        }
        if out_a.is_some() && out_b.is_some() {
            Poll::Ready((out_a.take().unwrap(), out_b.take().unwrap()))
        } else {
            Poll::Pending
        }
    })
    .await
}

#[test]
fn sec3_host_credential_injection_redaction_and_fail_closed_enforcement() {
    use fetch_boundary_checked::mediation::Command as BrokerCommand;

    let source = r#"
app "Credential Injection Test" {
  layout shell;
  record PingRes { ok: bool; }
  capability ping query(text)->PingRes;
  actor main {
    uses ping;
    resource res: PingRes = ping("go");
    view {
      <section class="panel">
        {#if has_value(res.data)}
          <p class="ok">ok</p>
        {:else}
          <p class="err">{value_or(res.error, "loading")}</p>
        {/if}
      </section>
    }
  }
}
"#;
    let origin = "https://cred.example.test";
    let ping_plan = json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "cred-api",
        "destination": origin,
        "transport": {
            "origin": origin,
            "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"ping"}],
            "query": {},
            "method": "GET",
            "headers": {
                "x-fixed-hdr": { "kind": "fixed", "value": "fixed-val" }
            },
            "credential_headers": {
                "authorization": 64,
                "x-host-key": 32
            },
            "credentials": "omit",
            "request_bytes": 256,
            "response_bytes": 4096,
            "deadline_ms": 5000,
            "evaluator": {
                "schema_version": 1,
                "rules": [{
                    "status": 200,
                    "body_sha256": null,
                    "headers": {},
                    "verdict": "applied",
                    "completion": { "tag": "ok", "variant": null }
                }]
            }
        }
    });

    let (mut direct_bundle, _) = compile_neutral_ssr_bundle(
        source,
        "main",
        "cred.direct",
        Trust::TrustedHost,
        json!({ "PingRes": { "ok": "bool" } }),
        json!({}),
        json!({ "PingRes": { "kind": "record", "fields": { "ok": { "kind": "bool" } } } }),
        &[NeutralOpSpec {
            name: "ping",
            kind: "query",
            input_schema: json!({"kind":"text"}),
            output_schema: json!({"kind":"named","name":"PingRes"}),
            lang_in: json!("text"),
            lang_out: json!({"record":"PingRes"}),
            origin: Some(origin),
            transport_plan: Some(ping_plan.clone()),
        }],
        None,
        Vec::new(),
        None,
    );
    direct_bundle.manifest.capabilities.approved[0].trust = "direct_broker".to_owned();
    assert_eq!(
        direct_bundle.manifest.routes[0]
            .credential_headers
            .get("authorization")
            .copied(),
        Some(64),
        "manifest route must preserve declared credential_headers"
    );

    // 1. SsrCredentialMode::None fails closed with auth_required; zero transport hits.
    {
        let hits = Arc::new(AtomicUsize::new(0));
        let hc = Arc::clone(&hits);
        let transport = Arc::new(ClosureHttpSsrTransport::new(move |_| {
            hc.fetch_add(1, Ordering::SeqCst);
            SsrHttpOutcome::Response(SsrHttpResponse {
                status: 200,
                headers: Vec::new(),
                body: br#"{"ok":true}"#.to_vec(),
            })
        }));
        let mut actor = InProcessActorEngine::new();
        let mut broker = InProcessBrokerEngine::new();
        let mut html = Vec::new();
        let report = stream_page(
            &direct_bundle,
            &SsrRequest::new("/", "").with_deadline_ms(1_500),
            &mut actor,
            &mut broker,
            transport,
            &mut html,
        )
        .unwrap();
        assert_eq!(hits.load(Ordering::SeqCst), 0);
        assert_eq!(report.queries_failed, 1);
        let replays = extract_replay_entries(&String::from_utf8(html).unwrap());
        assert_eq!(replays.len(), 1);
        assert_eq!(replays[0]["kind"], "error");
        assert_eq!(replays[0]["code"], "auth_required");
    }

    // 2. Valid HttpHeaders injects AFTER broker Issue; redacted in Debug, never in broker/HTML/replay.
    {
        let secret_bearer = "Bearer TOP_SECRET_TOKEN_987654";
        let secret_key = "HOST_KEY_XYZ_42";

        let cred_map_debug = format!(
            "{:?}",
            SsrCredentialMap::new()
                .with_header("authorization", secret_bearer)
                .with_header("x-host-key", secret_key)
        );
        assert!(cred_map_debug.contains("[REDACTED]"));
        assert!(!cred_map_debug.contains(secret_bearer));
        assert!(!cred_map_debug.contains(secret_key));

        struct InspectingBroker {
            inner: InProcessBrokerEngine,
            issued_saw_secret: bool,
            issued_count: usize,
        }
        impl BrokerEngine for InspectingBroker {
            fn init(&mut self, payload: &[u8]) -> i32 {
                self.inner.init(payload)
            }
            fn check_plan(&mut self, payload: &[u8]) -> i32 {
                self.inner.check_plan(payload)
            }
            fn step(&mut self, payload: &[u8]) -> (i32, Vec<u8>) {
                if let Ok(frame) = fetch_broker_wasm::wire::decode_frame(payload)
                    && let BrokerCommand::Issue { request, .. } = frame.command
                {
                    self.issued_count += 1;
                    for f in &request.fields {
                        let s = String::from_utf8_lossy(&f.value);
                        if s.contains("TOP_SECRET") || s.contains("HOST_KEY_XYZ") {
                            self.issued_saw_secret = true;
                        }
                    }
                }
                self.inner.step(payload)
            }
        }

        let seen_headers = Arc::new(Mutex::new(BTreeMap::<String, String>::new()));
        let seen_req_debug = Arc::new(Mutex::new(String::new()));
        let sh = Arc::clone(&seen_headers);
        let sd = Arc::clone(&seen_req_debug);
        let transport = Arc::new(ClosureHttpSsrTransport::new(move |req| {
            *sh.lock().unwrap() = req.headers.clone();
            *sd.lock().unwrap() = format!("{req:?}");
            SsrHttpOutcome::Response(SsrHttpResponse {
                status: 200,
                headers: Vec::new(),
                body: br#"{"ok":true}"#.to_vec(),
            })
        }));

        let provider = Arc::new(ClosureCredentialProvider::new(move |cred_req| {
            assert_eq!(cred_req.operation, "ping");
            assert_eq!(cred_req.origin.as_deref(), Some(origin));
            assert_eq!(cred_req.required_headers.get("authorization"), Some(&64));
            assert_eq!(cred_req.required_headers.get("x-host-key"), Some(&32));
            Ok(SsrCredentialMap::new()
                .with_header("authorization", secret_bearer)
                .with_header("x-host-key", secret_key))
        }));

        let mut actor = InProcessActorEngine::new();
        let mut broker = InspectingBroker {
            inner: InProcessBrokerEngine::new(),
            issued_saw_secret: false,
            issued_count: 0,
        };
        let mut html = Vec::new();
        let report = stream_page(
            &direct_bundle,
            &SsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_credential_provider(provider),
            &mut actor,
            &mut broker,
            transport,
            &mut html,
        )
        .unwrap();
        assert_eq!(report.queries_completed, 1);
        assert_eq!(report.queries_failed, 0);
        assert_eq!(broker.issued_count, 1);
        assert!(
            !broker.issued_saw_secret,
            "credentials must NEVER be passed into broker Issue fields"
        );
        let hdrs = seen_headers.lock().unwrap();
        assert_eq!(
            hdrs.get("authorization").map(String::as_str),
            Some(secret_bearer)
        );
        assert_eq!(hdrs.get("x-host-key").map(String::as_str), Some(secret_key));
        let dbg_str = seen_req_debug.lock().unwrap();
        assert!(
            dbg_str.contains("[REDACTED]"),
            "SsrHttpRequest Debug must redact credential headers: {dbg_str}"
        );
        assert!(!dbg_str.contains(secret_bearer));
        assert!(!dbg_str.contains(secret_key));
        let html_text = String::from_utf8(html).unwrap();
        assert!(!html_text.contains(secret_bearer));
        assert!(!html_text.contains(secret_key));
    }

    // 3. Reject missing, undeclared, duplicate/case-conflicting, fixed-conflict, CR/LF, oversized, and request_bytes-exceeded.
    let reject_cases: Vec<(&str, SsrCredentialMap, &str)> = vec![
        (
            "missing_required",
            SsrCredentialMap::new().with_header("authorization", "Bearer ok"),
            "auth_required",
        ),
        (
            "undeclared_extra",
            SsrCredentialMap::new()
                .with_header("authorization", "Bearer ok")
                .with_header("x-host-key", "k")
                .with_header("x-sneaky", "bad"),
            "denied",
        ),
        (
            "duplicate_case_conflict",
            SsrCredentialMap::from_pairs([
                ("authorization", "Bearer one"),
                ("Authorization", "Bearer two"),
                ("x-host-key", "k"),
            ]),
            "denied",
        ),
        (
            "crlf_value",
            SsrCredentialMap::new()
                .with_header("authorization", "Bearer ok\r\nX-Injected: 1")
                .with_header("x-host-key", "k"),
            "denied",
        ),
        (
            "oversized_header",
            SsrCredentialMap::new()
                .with_header("authorization", "Bearer ok")
                .with_header("x-host-key", "A".repeat(33)),
            "budget",
        ),
        (
            "provider_error",
            SsrCredentialMap::new(), // handled via Err below
            "auth_required",
        ),
    ];

    for (label, map, expected_code) in reject_cases {
        let hits = Arc::new(AtomicUsize::new(0));
        let hc = Arc::clone(&hits);
        let transport = Arc::new(ClosureHttpSsrTransport::new(move |_| {
            hc.fetch_add(1, Ordering::SeqCst);
            SsrHttpOutcome::Response(SsrHttpResponse {
                status: 200,
                headers: Vec::new(),
                body: br#"{"ok":true}"#.to_vec(),
            })
        }));
        let provider: Arc<dyn wodget_ssr::SsrCredentialProvider> = if label == "provider_error" {
            Arc::new(ClosureCredentialProvider::new(|_| {
                Err(SsrCredentialError::AuthRequired(
                    "session missing".to_owned(),
                ))
            }))
        } else {
            let m = map.clone();
            Arc::new(ClosureCredentialProvider::new(move |_| Ok(m.clone())))
        };
        let mut actor = InProcessActorEngine::new();
        let mut broker = InProcessBrokerEngine::new();
        let mut html = Vec::new();
        let _report = stream_page(
            &direct_bundle,
            &SsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_credential_provider(provider),
            &mut actor,
            &mut broker,
            transport,
            &mut html,
        )
        .unwrap();
        assert_eq!(
            hits.load(Ordering::SeqCst),
            0,
            "{label}: transport must not run"
        );
        let html_text = String::from_utf8(html).unwrap();
        let replays = extract_replay_entries(&html_text);
        assert_eq!(replays.len(), 1, "{label}");
        assert_eq!(replays[0]["kind"], "error", "{label}");
        assert_eq!(replays[0]["code"], expected_code, "{label}");
        assert!(
            !html_text.contains("X-Injected"),
            "{label}: rejected credential value must never leak into diagnostics/HTML"
        );
    }

    // 4. Bounded request_bytes exceeded after adding credential header bytes -> `budget`,
    //    while Complete-profile `request_bytes == 0` allows unbounded credential-injected request.
    {
        let mut tight_bundle = direct_bundle.clone();
        tight_bundle.manifest.routes[0].request_bytes = 70;
        let provider = Arc::new(ClosureCredentialProvider::new(|_| {
            Ok(SsrCredentialMap::new()
                .with_header("authorization", "Bearer 1234567890abcdef")
                .with_header("x-host-key", "k1234567890"))
        }));
        let mut actor = InProcessActorEngine::new();
        let mut broker = InProcessBrokerEngine::new();
        let mut html = Vec::new();
        let _ = stream_page(
            &tight_bundle,
            &SsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_credential_provider(Arc::clone(&provider) as _),
            &mut actor,
            &mut broker,
            Arc::new(ClosureHttpSsrTransport::new(|_| {
                panic!("over-budget credential request must not hit transport")
            })),
            &mut html,
        )
        .unwrap();
        let replays = extract_replay_entries(&String::from_utf8(html).unwrap());
        assert_eq!(replays[0]["kind"], "error");
        assert_eq!(replays[0]["code"], "budget");

        let mut complete_bundle = direct_bundle.clone();
        complete_bundle.manifest.routes[0].request_bytes = 0;
        let mut actor2 = InProcessActorEngine::new();
        let mut broker2 = InProcessBrokerEngine::new();
        let mut html2 = Vec::new();
        let rep2 = stream_page(
            &complete_bundle,
            &SsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_credential_provider(provider),
            &mut actor2,
            &mut broker2,
            Arc::new(ClosureHttpSsrTransport::new(|_| {
                SsrHttpOutcome::Response(SsrHttpResponse {
                    status: 200,
                    headers: Vec::new(),
                    body: br#"{"ok":true}"#.to_vec(),
                })
            })),
            &mut html2,
        )
        .unwrap();
        assert_eq!(rep2.queries_completed, 1);
        assert_eq!(rep2.queries_failed, 0);
    }

    // 5. SsrCredentialMode::InProcessAuthorized:
    //    - Rejected on direct_broker route declaring credential_headers (fail-closed auth_required).
    //    - Permitted on registered trusted_host capability (executes in-process with host auth).
    {
        let mut actor = InProcessActorEngine::new();
        let mut broker = InProcessBrokerEngine::new();
        let mut html = Vec::new();
        let _ = stream_page(
            &direct_bundle,
            &SsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_in_process_authorized(),
            &mut actor,
            &mut broker,
            Arc::new(ClosureHttpSsrTransport::new(|_| {
                panic!("direct_broker cannot use InProcessAuthorized to bypass credential_headers")
            })),
            &mut html,
        )
        .unwrap();
        let replays = extract_replay_entries(&String::from_utf8(html).unwrap());
        assert_eq!(replays[0]["kind"], "error");
        assert_eq!(replays[0]["code"], "auth_required");

        let (trusted_bundle, _) = compile_neutral_ssr_bundle(
            source,
            "main",
            "cred.trusted",
            Trust::TrustedHost,
            json!({ "PingRes": { "ok": "bool" } }),
            json!({}),
            json!({ "PingRes": { "kind": "record", "fields": { "ok": { "kind": "bool" } } } }),
            &[NeutralOpSpec {
                name: "ping",
                kind: "query",
                input_schema: json!({"kind":"text"}),
                output_schema: json!({"kind":"named","name":"PingRes"}),
                lang_in: json!("text"),
                lang_out: json!({"record":"PingRes"}),
                origin: Some(origin),
                transport_plan: Some(ping_plan),
            }],
            None,
            Vec::new(),
            None,
        );
        let saw_in_process = Arc::new(AtomicBool::new(false));
        let sip = Arc::clone(&saw_in_process);
        let caps = SsrCapabilityRegistry::new().register_trusted_fn("cred.trusted", move |ctx| {
            if matches!(
                ctx.credential_mode,
                SsrCredentialModeKind::InProcessAuthorized
            ) {
                sip.store(true, Ordering::SeqCst);
            }
            SsrQueryOutcome::OkJson(r#"{"ok":true}"#.to_owned())
        });
        let mut actor_t = InProcessActorEngine::new();
        let mut broker_t = InProcessBrokerEngine::new();
        let mut html_t = Vec::new();
        let rep_t = stream_page(
            &trusted_bundle,
            &SsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_capabilities(caps)
                .with_in_process_authorized(),
            &mut actor_t,
            &mut broker_t,
            Arc::new(ClosureHttpSsrTransport::new(|_| SsrHttpOutcome::Defer)),
            &mut html_t,
        )
        .unwrap();
        assert_eq!(rep_t.queries_completed, 1);
        assert_eq!(rep_t.queries_failed, 0);
        assert!(saw_in_process.load(Ordering::SeqCst));
    }
}

#[test]
fn sec4_trusted_host_contract_correspondence_and_full_context_metadata() {
    let source = r#"
app "Trusted Contract Correspondence" {
  layout shell;
  record EchoRes { msg: text; }
  capability echo query(text)->EchoRes;
  actor main {
    uses echo;
    resource res: EchoRes = echo("hello-contract");
    view {
      <section>
        {#if has_value(res.data)}
          <p class="msg">{value_or(res.data, EchoRes { msg: "" }).msg}</p>
        {:else}
          <p class="loading">loading</p>
        {/if}
      </section>
    }
  }
}
"#;
    let origin = "https://contract.example.test";
    let plan = json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "contract-api",
        "destination": origin,
        "transport": {
            "origin": origin,
            "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"echo"}],
            "query": {},
            "method": "GET",
            "headers": {},
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 128,
            "response_bytes": 4096,
            "deadline_ms": 5000,
            "evaluator": {
                "schema_version": 1,
                "rules": [{
                    "status": 200,
                    "body_sha256": null,
                    "headers": {},
                    "verdict": "applied",
                    "completion": { "tag": "ok", "variant": null }
                }]
            }
        }
    });
    let (bundle, _) = compile_neutral_ssr_bundle(
        source,
        "main",
        "contract.trusted",
        Trust::TrustedHost,
        json!({ "EchoRes": { "msg": "text" } }),
        json!({}),
        json!({ "EchoRes": { "kind": "record", "fields": { "msg": { "kind": "text" } } } }),
        &[NeutralOpSpec {
            name: "echo",
            kind: "query",
            input_schema: json!({"kind":"text"}),
            output_schema: json!({"kind":"named","name":"EchoRes"}),
            lang_in: json!("text"),
            lang_out: json!({"record":"EchoRes"}),
            origin: Some(origin),
            transport_plan: Some(plan),
        }],
        None,
        Vec::new(),
        None,
    );

    let cap_entry = &bundle.manifest.capabilities.approved[0];
    let route = &bundle.manifest.routes[0];
    let export_id = route.export.clone().expect("admitted export id");
    let binding_digest = cap_entry
        .binding_digest
        .clone()
        .expect("admitted binding_digest");
    let plan_digest = route.plan_digest.clone().expect("admitted plan_digest");

    // 1. Wrong binding_digest MUST NOT match (cannot hijack); defers cleanly.
    {
        let caps_wrong = SsrCapabilityRegistry::new().register_trusted_contract_fn(
            "contract.trusted",
            &export_id,
            "0".repeat(64),
            |_| panic!("mismatched binding_digest must never execute"),
        );
        let mut actor = InProcessActorEngine::new();
        let mut broker = InProcessBrokerEngine::new();
        let mut html = Vec::new();
        let rep = stream_page(
            &bundle,
            &SsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_capabilities(caps_wrong),
            &mut actor,
            &mut broker,
            Arc::new(ClosureHttpSsrTransport::new(|_| SsrHttpOutcome::Defer)),
            &mut html,
        )
        .unwrap();
        assert_eq!(rep.queries_dispatched, 0);
        assert_eq!(rep.queries_deferred, 1);
    }

    // 2. Exact contract key (including plan_digest) executes and exposes full SsrTrustedContext metadata.
    {
        let observed = Arc::new(Mutex::new(Vec::<String>::new()));
        let obs = Arc::clone(&observed);
        let expected_export = export_id.clone();
        let expected_binding_digest = binding_digest.clone();
        let expected_plan_digest = plan_digest.clone();
        let caps = SsrCapabilityRegistry::new().register_trusted_contract_key(
            TrustedContractKey::new("contract.trusted", &export_id, &binding_digest)
                .with_plan_digest(&plan_digest),
            Arc::new(ClosureTrustedCapability::new(move |ctx| {
                assert_eq!(ctx.operation, "echo");
                assert_eq!(ctx.binding, "contract.trusted");
                assert_eq!(ctx.export_id, Some(expected_export.as_str()));
                assert_eq!(ctx.binding_digest, Some(expected_binding_digest.as_str()));
                assert_eq!(ctx.plan_digest, Some(expected_plan_digest.as_str()));
                assert_eq!(ctx.actor_name, "main");
                assert!(ctx.effect_id > 0);
                assert_eq!(ctx.arg_json, "\"hello-contract\"");
                assert_eq!(ctx.expected_completions.len(), 1);
                assert!(ctx.remaining_deadline > Duration::ZERO);
                assert!(!ctx.cancelled.load(Ordering::Acquire));
                assert!(ctx.host_context.is_some());
                assert_eq!(ctx.credential_mode, SsrCredentialModeKind::None);
                obs.lock().unwrap().push(ctx.operation.to_owned());
                SsrQueryOutcome::OkJson(r#"{"msg":"verified-contract"}"#.to_owned())
            })),
        );
        let mut actor = InProcessActorEngine::new();
        let mut broker = InProcessBrokerEngine::new();
        let mut html = Vec::new();
        let rep = stream_page(
            &bundle,
            &SsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_host(SsrHostContext::new().with_html_data_attr("data-tenant", "acme"))
                .with_capabilities(caps),
            &mut actor,
            &mut broker,
            Arc::new(ClosureHttpSsrTransport::new(|_| SsrHttpOutcome::Defer)),
            &mut html,
        )
        .unwrap();
        assert_eq!(rep.queries_completed, 1);
        assert_eq!(*observed.lock().unwrap(), vec!["echo".to_owned()]);
        assert!(
            String::from_utf8(html)
                .unwrap()
                .contains(">verified-contract<")
        );
    }
}

#[test]
fn sec5_sec6_shared_post_invoke_and_indeterminate_typed_query_completions() {
    let origin = "https://invoke.example.test";
    let make_post_plan = |op_tag: &str| {
        json!({
            "schema_version": 1,
            "family": "transport",
            "audience": format!("invoke-{op_tag}"),
            "destination": origin,
            "transport": {
                "origin": origin,
                "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"invoke"}],
                "query": {},
                "method": "POST",
                "headers": {
                    "content-type": { "kind": "fixed", "value": "application/json" },
                    "x-op-tag": { "kind": "fixed", "value": op_tag }
                },
                "credential_headers": {},
                "credentials": "omit",
                "request_bytes": 1024,
                "response_bytes": 4096,
                "deadline_ms": 5000,
                "evaluator": {
                    "schema_version": 1,
                    "rules": [
                        {
                            "status": 200,
                            "body_sha256": null,
                            "headers": {},
                            "verdict": "applied",
                            "completion": { "tag": "ok", "variant": "Status200" }
                        },
                        {
                            "status": 404,
                            "body_sha256": null,
                            "headers": {},
                            "verdict": "indeterminate",
                            "completion": { "tag": "ok", "variant": "Status404" }
                        },
                        {
                            "status": 418,
                            "body_sha256": null,
                            "headers": {},
                            "verdict": "indeterminate",
                            "completion": { "tag": "ok", "variant": "DefaultResponse" }
                        }
                    ]
                }
            }
        })
    };

    let source = r#"
app "Shared POST Invoke & Indeterminate Queries" {
  layout shell;
  record Found { title: text; }
  record Missing { reason: text; }
  union LookupOutcome {
    Status200(Found);
    Status404(Missing);
    DefaultResponse(Missing);
  }
  record MutRes { ok: bool; }
  capability lookup_alpha query(text)->LookupOutcome;
  capability lookup_beta query(text)->LookupOutcome;
  capability mutate_item mutation(text)->MutRes;

  actor main {
    uses lookup_alpha, lookup_beta, mutate_item;
    resource alpha: LookupOutcome = lookup_alpha("a");
    resource beta: LookupOutcome = lookup_beta("b");
    action do_mutate(v: text) {
      let _r = await mutate_item(v);
    }
    view {
      <section>
        {#if has_value(alpha.data)}
          <p class="alpha">alpha-ready</p>
        {:else}
          <p class="alpha-loading">alpha-loading</p>
        {/if}
        {#if has_value(beta.data)}
          <p class="beta">beta-ready</p>
        {:else}
          <p class="beta-loading">beta-loading</p>
        {/if}
      </section>
    }
  }
}
"#;

    let union_schema = json!({
        "kind": "union",
        "variants": {
            "Status200": { "kind": "named", "name": "Found" },
            "Status404": { "kind": "named", "name": "Missing" },
            "DefaultResponse": { "kind": "named", "name": "Missing" }
        }
    });
    let contract_schemas = json!({
        "Found": { "kind": "record", "fields": { "title": { "kind": "text" } } },
        "Missing": { "kind": "record", "fields": { "reason": { "kind": "text" } } },
        "LookupOutcome": union_schema,
        "MutRes": { "kind": "record", "fields": { "ok": { "kind": "bool" } } }
    });
    let records_policy = json!({
        "Found": { "title": "text" },
        "Missing": { "reason": "text" },
        "MutRes": { "ok": "bool" }
    });
    let unions_policy = json!({
        "LookupOutcome": {
            "Status200": { "record": "Found" },
            "Status404": { "record": "Missing" },
            "DefaultResponse": { "record": "Missing" }
        }
    });
    let ops = [
        NeutralOpSpec {
            name: "lookup_alpha",
            kind: "query",
            input_schema: json!({"kind":"text"}),
            output_schema: json!({"kind":"named","name":"LookupOutcome"}),
            lang_in: json!("text"),
            lang_out: json!({"record":"LookupOutcome"}),
            origin: Some(origin),
            transport_plan: Some(make_post_plan("alpha")),
        },
        NeutralOpSpec {
            name: "lookup_beta",
            kind: "query",
            input_schema: json!({"kind":"text"}),
            output_schema: json!({"kind":"named","name":"LookupOutcome"}),
            lang_in: json!("text"),
            lang_out: json!({"record":"LookupOutcome"}),
            origin: Some(origin),
            transport_plan: Some(make_post_plan("beta")),
        },
        NeutralOpSpec {
            name: "mutate_item",
            kind: "mutation",
            input_schema: json!({"kind":"text"}),
            output_schema: json!({"kind":"named","name":"MutRes"}),
            lang_in: json!("text"),
            lang_out: json!({"record":"MutRes"}),
            origin: Some(origin),
            transport_plan: Some(make_post_plan("mutate")),
        },
    ];

    // 1. Direct broker: two POST /api/invoke queries with distinct plan_digests both resolve
    //    `verdict: "indeterminate"` typed variants (`Status404` & `DefaultResponse`),
    //    while `mutate_item` is never executed.
    {
        let (mut bundle, _) = compile_neutral_ssr_bundle(
            source,
            "main",
            "invoke.direct",
            Trust::TrustedHost,
            records_policy.clone(),
            unions_policy.clone(),
            contract_schemas.clone(),
            &ops,
            None,
            Vec::new(),
            None,
        );
        for cap in &mut bundle.manifest.capabilities.approved {
            cap.trust = "direct_broker".to_owned();
        }
        assert_eq!(
            bundle.manifest.routes.len(),
            3,
            "distinct plan_digests on shared POST /api/invoke must NOT collapse"
        );
        let seen_ops = Arc::new(Mutex::new(Vec::<String>::new()));
        let so = Arc::clone(&seen_ops);
        let transport = Arc::new(ClosureHttpSsrTransport::new(move |req| {
            assert_eq!(req.method, "POST");
            let tag = req
                .headers
                .get("x-op-tag")
                .cloned()
                .or_else(|| req.route.export.clone())
                .unwrap_or_default();
            so.lock().unwrap().push(tag.clone());
            if tag == "alpha" || tag.contains("lookup_alpha") {
                SsrHttpOutcome::Response(SsrHttpResponse {
                    status: 404,
                    headers: Vec::new(),
                    body: br#"{"tag":"Status404","value":{"reason":"not-here"}}"#.to_vec(),
                })
            } else {
                SsrHttpOutcome::Response(SsrHttpResponse {
                    status: 418,
                    headers: Vec::new(),
                    body: br#"{"tag":"DefaultResponse","value":{"reason":"teapot"}}"#.to_vec(),
                })
            }
        }));
        let mut actor = InProcessActorEngine::new();
        let mut broker = InProcessBrokerEngine::new();
        let mut html = Vec::new();
        let rep = stream_page(
            &bundle,
            &SsrRequest::new("/", "").with_deadline_ms(1_500),
            &mut actor,
            &mut broker,
            transport,
            &mut html,
        )
        .unwrap();
        assert_eq!(rep.queries_completed, 2);
        assert_eq!(rep.queries_failed, 0);
        let executed = seen_ops.lock().unwrap();
        assert!(
            !executed
                .iter()
                .any(|op| op == "mutate" || op == "mutate_item")
        );
        let html_text = String::from_utf8(html).unwrap();
        assert!(html_text.contains(">alpha-ready<"));
        assert!(html_text.contains(">beta-ready<"));
        let replays = extract_replay_entries(&html_text);
        assert_eq!(replays.len(), 2);
        assert!(replays.iter().all(|r| r["kind"] == "ok"));
    }

    // 2. Trusted host unwrapping outer envelope into typed `Status404` / `DefaultResponse`.
    {
        let (bundle, _) = compile_neutral_ssr_bundle(
            source,
            "main",
            "invoke.trusted",
            Trust::TrustedHost,
            records_policy.clone(),
            unions_policy.clone(),
            contract_schemas.clone(),
            &ops,
            None,
            Vec::new(),
            None,
        );
        let transport = Arc::new(ClosureHttpSsrTransport::new(|req| {
            let status = if req.headers.get("x-op-tag").map(String::as_str) == Some("alpha") {
                404
            } else {
                418
            };
            let envelope = json!({
                "kind": "response",
                "response": { "status": status, "body": "{\"reason\":\"from-envelope\"}" }
            })
            .to_string();
            SsrHttpOutcome::Response(SsrHttpResponse {
                status,
                headers: Vec::new(),
                body: envelope.into_bytes(),
            })
        }));
        let caps = SsrCapabilityRegistry::new().register_trusted_fn("invoke.trusted", |ctx| {
            let tag_val = if ctx.operation == "lookup_alpha" {
                "alpha"
            } else {
                "beta"
            };
            let mut fetch_req =
                SsrMediatedFetchRequest::post_json("/api/invoke", br#"{"q":"x"}"#.to_vec());
            fetch_req
                .headers
                .push(("x-op-tag".to_owned(), tag_val.to_owned()));
            let resp = ctx
                .fetcher
                .fetch(fetch_req)
                .expect("mediated POST /api/invoke");
            let env: Value = serde_json::from_slice(&resp.body).unwrap();
            let inner_status = env["response"]["status"].as_u64().unwrap();
            let inner_body: Value =
                serde_json::from_str(env["response"]["body"].as_str().unwrap()).unwrap();
            let variant = if inner_status == 404 {
                "Status404"
            } else {
                "DefaultResponse"
            };
            SsrQueryOutcome::OkJson(json!({ "tag": variant, "value": inner_body }).to_string())
        });
        let mut actor = InProcessActorEngine::new();
        let mut broker = InProcessBrokerEngine::new();
        let mut html = Vec::new();
        let rep = stream_page(
            &bundle,
            &SsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_capabilities(caps),
            &mut actor,
            &mut broker,
            transport,
            &mut html,
        )
        .unwrap();
        assert_eq!(rep.queries_completed, 2);
        assert_eq!(rep.queries_failed, 0);
        let html_text = String::from_utf8(html).unwrap();
        assert!(html_text.contains(">alpha-ready<"));
        assert!(html_text.contains(">beta-ready<"));
    }

    // 3. Confined WASM using v2 DeclarativeHttpCapability (schema_version: 2, request_envelope,
    //    response_envelope, status_variants, default_variant).
    {
        let fake_wasm = b"fake-v2-declarative-capability-wasm-bytes";
        let digest = sha256_hex(fake_wasm);
        let (bundle, _) = compile_neutral_ssr_bundle(
            source,
            "main",
            "invoke.wasm",
            Trust::ConfinedWasm,
            records_policy,
            unions_policy,
            contract_schemas,
            &ops,
            Some(digest),
            Vec::new(),
            None,
        );
        let origin_id = *bundle.manifest.origins.get(origin).expect("origin_id");
        let v2_plan = json!({
            "schema_version": 2,
            "ops": [
                {
                    "op_id": 1,
                    "operation": "lookup_alpha",
                    "kind": "http",
                    "origin_id": origin_id,
                    "origin": origin,
                    "method": "POST",
                    "credentials": 0,
                    "path_template": "/api/invoke",
                    "fixed_headers": [
                        ["content-type", "application/json"],
                        ["x-op-tag", "alpha"]
                    ],
                    "request_envelope": {
                        "fields": {
                            "op": { "literal": "lookup_alpha" },
                            "input": { "inner_body": "arg" }
                        }
                    },
                    "response_envelope": {
                        "kind_field": ["kind"],
                        "expected_kind": "response",
                        "status_path": ["response", "status"],
                        "body_path": ["response", "body"],
                        "body_is_json_string": true
                    },
                    "status_variants": [
                        { "status": 200, "variant": "Status200" },
                        { "status": 404, "variant": "Status404" }
                    ],
                    "default_variant": "DefaultResponse",
                    "max_response_bytes": 65536
                },
                {
                    "op_id": 2,
                    "operation": "lookup_beta",
                    "kind": "http",
                    "origin_id": origin_id,
                    "origin": origin,
                    "method": "POST",
                    "credentials": 0,
                    "path_template": "/api/invoke",
                    "fixed_headers": [
                        ["content-type", "application/json"],
                        ["x-op-tag", "beta"]
                    ],
                    "request_envelope": {
                        "fields": {
                            "op": { "literal": "lookup_beta" },
                            "input": { "inner_body": "arg" }
                        }
                    },
                    "response_envelope": {
                        "kind_field": ["kind"],
                        "expected_kind": "response",
                        "status_path": ["response", "status"],
                        "body_path": ["response", "body"],
                        "body_is_json_string": true
                    },
                    "status_variants": [
                        { "status": 200, "variant": "Status200" },
                        { "status": 404, "variant": "Status404" }
                    ],
                    "default_variant": "DefaultResponse",
                    "max_response_bytes": 65536
                }
            ]
        })
        .to_string();
        // Verify product-neutral aliases `HttpCapabilityPlan` and `DeclarativeHttpCapability`.
        let _parsed_plan = HttpCapabilityPlan::parse_json_bytes(v2_plan.as_bytes()).unwrap();
        let cap = DeclarativeHttpCapability::from_plan_json(v2_plan.as_bytes())
            .unwrap()
            .with_wasm_bytes_digest(fake_wasm)
            .with_allowed_imports(Vec::<String>::new());
        let caps = SsrCapabilityRegistry::new().register_wasm("invoke.wasm", cap);

        let transport = Arc::new(ClosureHttpSsrTransport::new(|req| {
            let status = if req.headers.get("x-op-tag").map(String::as_str) == Some("alpha") {
                404
            } else {
                418
            };
            let env = json!({
                "kind": "response",
                "response": { "status": status, "body": "{\"reason\":\"v2-wasm\"}" }
            })
            .to_string();
            SsrHttpOutcome::Response(SsrHttpResponse {
                status,
                headers: Vec::new(),
                body: env.into_bytes(),
            })
        }));
        let mut actor = InProcessActorEngine::new();
        let mut broker = InProcessBrokerEngine::new();
        let mut html = Vec::new();
        let rep = stream_page(
            &bundle,
            &SsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_capabilities(caps),
            &mut actor,
            &mut broker,
            transport,
            &mut html,
        )
        .unwrap();
        assert_eq!(rep.queries_completed, 2);
        assert_eq!(rep.queries_failed, 0);
        let html_text = String::from_utf8(html).unwrap();
        assert!(html_text.contains(">alpha-ready<"));
        assert!(html_text.contains(">beta-ready<"));
    }
}

#[test]
fn sec7_sec8_page_options_dual_base_custom_bootstrap_and_http_asset_404() {
    let bundle = compile_catalog_bundle();
    let page_opts = SsrPageOptions::new()
        .with_autostart(false)
        .with_bootstrap_module("/static/v42/custom-boot.mjs")
        .with_stylesheet("/static/v42/host-theme.css")
        .with_application_base("/portal/")
        .with_asset_base("/static/v42/");

    let transport = Arc::new(ClosureSsrTransport::new(|_| {
        SsrQueryOutcome::OkJson(json!({ "items": [{ "id": "1", "name": "Alpha" }] }).to_string())
    }));
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut html_bytes = Vec::new();
    let rep = stream_page(
        &bundle,
        &SsrRequest::new("/portal/", "")
            .with_deadline_ms(1_500)
            .with_page_options(page_opts.clone()),
        &mut actor,
        &mut broker,
        transport,
        &mut html_bytes,
    )
    .unwrap();
    assert_eq!(rep.queries_completed, 1);

    let html = String::from_utf8(html_bytes).unwrap();
    assert!(html.contains(r#"data-app-base="/portal/""#), "{html}");
    assert!(
        html.contains(r#"data-wodget-asset-base="/static/v42/""#),
        "{html}"
    );
    assert!(html.contains(r#"data-wodget-autostart="false""#), "{html}");
    assert!(
        html.contains(r#"data-wodget-manifest="/static/v42/manifest.json""#),
        "{html}"
    );
    assert!(
        html.contains(r#"<link rel="stylesheet" href="/static/v42/host-theme.css">"#),
        "{html}"
    );
    assert!(
        html.contains(r#"<link rel="stylesheet" href="/static/v42/app.css">"#),
        "{html}"
    );
    assert!(
        html.contains(r#"<link rel="modulepreload" href="/static/v42/dom-shell.mjs">"#),
        "{html}"
    );
    assert!(
        html.contains(r#"<script src="/static/v42/stream-swap.mjs"></script>"#),
        "{html}"
    );
    assert!(
        html.contains(r#"<script type="module" src="/static/v42/custom-boot.mjs"></script>"#),
        "{html}"
    );
    // Zero inline executable scripts (all non-JSON scripts must have src= and empty body).
    for (attrs, body) in extract_script_tags(&html) {
        if !attrs.contains("application/json") {
            assert!(
                attrs.contains("src="),
                "executable script must use external src: {attrs}"
            );
            assert!(
                body.trim().is_empty(),
                "executable script must have empty body: {body}"
            );
        }
    }

    // Invalid page option paths must fail closed with InvalidInput.
    for bad_opts in [
        SsrPageOptions::new().with_bootstrap_module("../evil.mjs"),
        SsrPageOptions::new().with_bootstrap_module("javascript:alert(1)"),
        SsrPageOptions::new().with_stylesheet("/ok/\\evil.css"),
        SsrPageOptions::new().with_application_base("/bad\npath/"),
        SsrPageOptions::new().with_asset_base("https://untrusted.evil.test/assets/"),
    ] {
        let mut a = InProcessActorEngine::new();
        let mut b = InProcessBrokerEngine::new();
        let mut out = Vec::new();
        let err = stream_page(
            &bundle,
            &SsrRequest::new("/", "").with_page_options(bad_opts),
            &mut a,
            &mut b,
            Arc::new(ClosureSsrTransport::new(|_| SsrQueryOutcome::Defer)),
            &mut out,
        )
        .expect_err("invalid SsrPageOptions must fail closed");
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    }

    // HTTP dual-base routing: /portal/ serves HTML, /static/v42/app.css serves CSS,
    // and unknown /static/v42/missing.js returns 404 (NEVER document HTML fallback!).
    let bundle_arc = Arc::new(with_dummy_http_runtimes(bundle));
    let send_req = |target: &str| -> String {
        let raw = format!("GET {target} HTTP/1.1\r\nHost: 127.0.0.1:8080\r\n\r\n");
        let cfg = SsrServerOptions::static_only(1_500).with_page_options(page_opts.clone());
        let mut resp = Vec::new();
        handle_http_bytes(
            Arc::clone(&bundle_arc),
            8080,
            cfg,
            &mut Cursor::new(raw.as_bytes()),
            &mut resp,
        )
        .unwrap();
        String::from_utf8(resp).unwrap()
    };

    let doc_resp = send_req("/portal/");
    assert!(doc_resp.starts_with("HTTP/1.1 200 OK\r\n"), "{doc_resp}");
    assert!(doc_resp.contains(r#"data-app-base="/portal/""#));
    assert!(doc_resp.contains(r#"data-wodget-asset-base="/static/v42/""#));

    let css_resp = send_req("/static/v42/app.css");
    assert!(css_resp.starts_with("HTTP/1.1 200 OK\r\n"), "{css_resp}");
    assert!(css_resp.contains("text/css"));

    let missing_asset_resp = send_req("/static/v42/does-not-exist.js");
    assert!(
        missing_asset_resp.starts_with("HTTP/1.1 404 Not Found\r\n"),
        "missing asset under asset_base must return 404, got: {missing_asset_resp}"
    );
    assert!(
        !missing_asset_resp.contains("<!DOCTYPE html>"),
        "missing asset under asset_base must NEVER fall back to document HTML"
    );
}

#[test]
fn sec9_async_stream_concurrency_flush_backpressure_cancellation_limits_and_dependent_queries() {
    use std::future::Future;
    use std::pin::Pin;
    use std::task::{Context, Poll, Waker};

    // Dual-query app for concurrency, flush-order, cancellation, and concurrency-limit tests.
    let dual_source = r#"
app "Async Dual Query" {
  layout shell;
  record QReq { key: text; }
  record QRes { label: text; }
  capability fetch_fast query(QReq)->QRes;
  capability fetch_slow query(QReq)->QRes;
  actor main {
    uses fetch_fast, fetch_slow;
    resource fast: QRes = fetch_fast(QReq { key: "f" });
    resource slow: QRes = fetch_slow(QReq { key: "s" });
    view {
      <section>
        {#if has_value(fast.data)}
          <p class="fast">{value_or(fast.data, QRes { label: "" }).label}</p>
        {:else}
          <p class="fast-loading">fast-loading</p>
        {/if}
        {#if has_value(slow.data)}
          <p class="slow">{value_or(slow.data, QRes { label: "" }).label}</p>
        {:else}
          <p class="slow-loading">slow-loading</p>
        {/if}
      </section>
    }
  }
}
"#;
    let dual_policy = WodgetPolicy::from_json(
        r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {
    "QReq": { "key": "text" },
    "QRes": { "label": "text" }
  },
  "providers": {
    "fast_api": { "transport": "json", "path": "/api/fast" },
    "slow_api": { "transport": "json", "path": "/api/slow" }
  },
  "operations": {
    "fetch_fast": {
      "kind": "query",
      "input": { "record": "QReq" },
      "output": { "record": "QRes" },
      "binding": "fast_api"
    },
    "fetch_slow": {
      "kind": "query",
      "input": { "record": "QReq" },
      "output": { "record": "QRes" },
      "binding": "slow_api"
    }
  },
  "actors": {
    "main": { "reads": [], "uses": ["fetch_fast", "fetch_slow"] }
  }
}"#,
    )
    .unwrap();
    let rt_dir = make_stub_ssr_runtime_dir("sec9-dual");
    let dual_wasm = compile_wasm(
        dual_source,
        &dual_policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            runtime_dir: Some(rt_dir.clone()),
            ..WasmEmitOptions::default()
        },
    )
    .unwrap();
    let _ = std::fs::remove_dir_all(&rt_dir);
    let dual_prepared = PreparedBundle::from_wasm_bundle(&dual_wasm).unwrap();

    // Subtest A: True concurrent in-flight execution + Chunk 1 flushes BEFORE queries resolve +
    //            fast query streams before slow query resolves.
    {
        struct BarrierState {
            arrived: usize,
            fast_released: bool,
            slow_released: bool,
            wakers: Vec<Waker>,
        }
        struct BarrierTransport {
            state: Arc<Mutex<BarrierState>>,
        }
        impl AsyncSsrTransport for BarrierTransport {
            fn execute_http_async<'a>(
                &'a self,
                _req: SsrHttpRequest,
                _cancel: SsrCancellationToken,
            ) -> Pin<Box<dyn Future<Output = SsrHttpOutcome> + Send + 'a>> {
                Box::pin(async { SsrHttpOutcome::Defer })
            }
            fn execute_query_async<'a>(
                &'a self,
                req: SsrQueryRequest,
                _cancel: SsrCancellationToken,
            ) -> Pin<Box<dyn Future<Output = SsrQueryOutcome> + Send + 'a>> {
                let state = Arc::clone(&self.state);
                let is_fast = req.path.ends_with("/fast");
                Box::pin(async move {
                    let mut counted = false;
                    std::future::poll_fn(move |cx: &mut Context<'_>| {
                        let mut g = state.lock().unwrap();
                        if !counted {
                            counted = true;
                            g.arrived += 1;
                            // Once BOTH queries are concurrently in-flight, release fast first!
                            if g.arrived >= 2 {
                                g.fast_released = true;
                                for w in g.wakers.drain(..) {
                                    w.wake();
                                }
                            }
                        }
                        if is_fast && g.fast_released {
                            return Poll::Ready(SsrQueryOutcome::OkJson(
                                r#"{"label":"FAST_DONE"}"#.to_owned(),
                            ));
                        }
                        if !is_fast && g.slow_released {
                            return Poll::Ready(SsrQueryOutcome::OkJson(
                                r#"{"label":"SLOW_DONE"}"#.to_owned(),
                            ));
                        }
                        g.wakers.push(cx.waker().clone());
                        Poll::Pending
                    })
                    .await
                })
            }
        }

        let bstate = Arc::new(Mutex::new(BarrierState {
            arrived: 0,
            fast_released: false,
            slow_released: false,
            wakers: Vec::new(),
        }));
        let transport = Arc::new(BarrierTransport {
            state: Arc::clone(&bstate),
        });
        let (mut tx, mut rx) = bounded_chunk_channel(4);
        let bstate_consumer = Arc::clone(&bstate);

        let prepared_a = dual_prepared.clone();
        let (render_res, received_chunks) = block_on_std(join2_std(
            async move {
                let req = AsyncSsrRequest::new("/", "").with_deadline_ms(2_000);
                stream_page_prepared_async(&prepared_a, &req, transport, &mut tx).await
            },
            async move {
                let mut chunks = Vec::new();
                // Chunk 1 (shell) MUST arrive before slow query is released!
                let c1 = rx.recv().await.expect("shell chunk");
                let c1_str = String::from_utf8(c1).unwrap();
                assert!(c1_str.contains("<!doctype html>"));
                assert!(c1_str.contains("fast-loading"));
                chunks.push(c1_str);

                // Chunk 2 (fast query update) MUST arrive BEFORE slow query is released!
                let c2 = rx.recv().await.expect("fast update chunk");
                let c2_str = String::from_utf8(c2).unwrap();
                assert!(c2_str.contains("FAST_DONE"));
                assert!(!c2_str.contains("SLOW_DONE"));
                chunks.push(c2_str);

                // Now release slow query!
                {
                    let mut g = bstate_consumer.lock().unwrap();
                    assert_eq!(
                        g.arrived, 2,
                        "both queries must have been polled concurrently"
                    );
                    g.slow_released = true;
                    for w in g.wakers.drain(..) {
                        w.wake();
                    }
                }
                while let Some(c) = rx.recv().await {
                    chunks.push(String::from_utf8(c).unwrap());
                }
                chunks
            },
        ));
        let report = render_res.expect("concurrent async stream must succeed");
        assert_eq!(report.queries_completed, 2);
        assert!(
            report.max_observed_concurrency >= 2,
            "expected concurrent in-flight >= 2, got {}",
            report.max_observed_concurrency
        );
        assert!(received_chunks.len() >= 4);
        let full: String = received_chunks.concat();
        assert!(full.contains("FAST_DONE"));
        assert!(full.contains("SLOW_DONE"));
    }

    // Subtest B: Bounded channel backpressure (capacity 1) & receiver disconnect abort.
    {
        let (mut tx, rx) = bounded_chunk_channel(1);
        let transport = Arc::new(SyncTransportAdapter::new(Arc::new(
            ClosureSsrTransport::new(|req| {
                let label = if req.path.ends_with("/fast") {
                    "F"
                } else {
                    "S"
                };
                SsrQueryOutcome::OkJson(json!({ "label": label }).to_string())
            }),
        )));
        let prepared_b = dual_prepared.clone();
        let (res, ()) = block_on_std(join2_std(
            async move {
                let req = AsyncSsrRequest::new("/", "").with_deadline_ms(2_000);
                stream_page_prepared_async(&prepared_b, &req, transport, &mut tx).await
            },
            async move {
                // Close immediately after first chunk is buffered to exercise backpressure & disconnect.
                let mut rx = rx;
                let _first = rx.recv().await;
                rx.close();
            },
        ));
        let err = res.expect_err("closed receiver must abort async stream cleanly");
        assert_eq!(err.kind(), io::ErrorKind::BrokenPipe);
    }

    // Subtest C: SsrCancellationToken cancels in-flight query futures immediately.
    {
        let observed_cancel = Arc::new(AtomicBool::new(false));
        let oc = Arc::clone(&observed_cancel);
        struct CancelAwareTransport {
            observed_cancel: Arc<AtomicBool>,
        }
        impl AsyncSsrTransport for CancelAwareTransport {
            fn execute_http_async<'a>(
                &'a self,
                _req: SsrHttpRequest,
                _cancel: SsrCancellationToken,
            ) -> Pin<Box<dyn Future<Output = SsrHttpOutcome> + Send + 'a>> {
                Box::pin(async { SsrHttpOutcome::Defer })
            }
            fn execute_query_async<'a>(
                &'a self,
                _req: SsrQueryRequest,
                cancel: SsrCancellationToken,
            ) -> Pin<Box<dyn Future<Output = SsrQueryOutcome> + Send + 'a>> {
                let oc = Arc::clone(&self.observed_cancel);
                Box::pin(async move {
                    cancel.cancelled().await;
                    oc.store(true, Ordering::SeqCst);
                    SsrQueryOutcome::Error {
                        code: "cancelled".to_owned(),
                        message: "cancelled".to_owned(),
                    }
                })
            }
        }

        let token = SsrCancellationToken::new();
        let token_trigger = token.clone();
        let (mut tx, mut rx) = bounded_chunk_channel(4);
        let transport = Arc::new(CancelAwareTransport {
            observed_cancel: oc,
        });
        let prepared_c = dual_prepared.clone();
        let (rep, ()) = block_on_std(join2_std(
            async move {
                let req = AsyncSsrRequest::new("/", "")
                    .with_deadline_ms(5_000)
                    .with_cancellation(token);
                stream_page_prepared_async(&prepared_c, &req, transport, &mut tx)
                    .await
                    .unwrap()
            },
            async move {
                let _shell = rx.recv().await;
                token_trigger.cancel();
                while rx.recv().await.is_some() {}
            },
        ));
        assert!(
            rep.queries_cancelled >= 1,
            "expected cancelled queries >= 1, got {rep:?}"
        );
        assert_eq!(rep.queries_completed, 0);
    }

    // Subtest D: Per-render max_concurrency(1) AND shared process-wide SsrConcurrencyLimiter(1).
    {
        struct YieldOnceTransport {
            active: Arc<AtomicUsize>,
            peak: Arc<AtomicUsize>,
        }
        impl AsyncSsrTransport for YieldOnceTransport {
            fn execute_http_async<'a>(
                &'a self,
                _req: SsrHttpRequest,
                _cancel: SsrCancellationToken,
            ) -> Pin<Box<dyn Future<Output = SsrHttpOutcome> + Send + 'a>> {
                Box::pin(async { SsrHttpOutcome::Defer })
            }
            fn execute_query_async<'a>(
                &'a self,
                req: SsrQueryRequest,
                _cancel: SsrCancellationToken,
            ) -> Pin<Box<dyn Future<Output = SsrQueryOutcome> + Send + 'a>> {
                let active = Arc::clone(&self.active);
                let peak = Arc::clone(&self.peak);
                let label = req.path;
                Box::pin(async move {
                    let cur = active.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(cur, Ordering::SeqCst);
                    let mut yielded = false;
                    std::future::poll_fn(|cx| {
                        if !yielded {
                            yielded = true;
                            cx.waker().wake_by_ref();
                            Poll::Pending
                        } else {
                            Poll::Ready(())
                        }
                    })
                    .await;
                    active.fetch_sub(1, Ordering::SeqCst);
                    SsrQueryOutcome::OkJson(json!({ "label": label }).to_string())
                })
            }
        }

        let limiter = SsrConcurrencyLimiter::new(1);
        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let t1 = Arc::new(YieldOnceTransport {
            active: Arc::clone(&active),
            peak: Arc::clone(&peak),
        });
        let t2 = Arc::clone(&t1);
        let p1 = dual_prepared.clone();
        let p2 = dual_prepared.clone();
        let l1 = Arc::clone(&limiter);
        let l2 = Arc::clone(&limiter);

        let (r1, r2) = block_on_std(join2_std(
            async move {
                let mut out = VecAsyncOutput::new();
                let req = AsyncSsrRequest::new("/", "")
                    .with_deadline_ms(2_000)
                    .with_max_concurrency(1)
                    .with_global_limiter(l1);
                stream_page_prepared_async(&p1, &req, t1, &mut out)
                    .await
                    .unwrap()
            },
            async move {
                let mut out = VecAsyncOutput::new();
                let req = AsyncSsrRequest::new("/", "")
                    .with_deadline_ms(2_000)
                    .with_max_concurrency(1)
                    .with_global_limiter(l2);
                stream_page_prepared_async(&p2, &req, t2, &mut out)
                    .await
                    .unwrap()
            },
        ));
        assert_eq!(r1.queries_completed, 2);
        assert_eq!(r2.queries_completed, 2);
        assert_eq!(r1.max_observed_concurrency, 1);
        assert_eq!(r2.max_observed_concurrency, 1);
        assert_eq!(
            peak.load(Ordering::SeqCst),
            1,
            "shared SsrConcurrencyLimiter(1) must cap concurrency across concurrent renders"
        );
    }

    // Subtest E: Host context_validator invalidation aborts pending work cleanly.
    {
        let valid = Arc::new(AtomicBool::new(true));
        let valid_check = Arc::clone(&valid);
        let valid_flip = Arc::clone(&valid);

        struct FlippingTransport {
            valid_flip: Arc<AtomicBool>,
        }
        impl AsyncSsrTransport for FlippingTransport {
            fn execute_http_async<'a>(
                &'a self,
                _req: SsrHttpRequest,
                _cancel: SsrCancellationToken,
            ) -> Pin<Box<dyn Future<Output = SsrHttpOutcome> + Send + 'a>> {
                Box::pin(async { SsrHttpOutcome::Defer })
            }
            fn execute_query_async<'a>(
                &'a self,
                _req: SsrQueryRequest,
                _cancel: SsrCancellationToken,
            ) -> Pin<Box<dyn Future<Output = SsrQueryOutcome> + Send + 'a>> {
                let vf = Arc::clone(&self.valid_flip);
                Box::pin(async move {
                    let mut flipped = false;
                    std::future::poll_fn(|cx| {
                        if !flipped {
                            flipped = true;
                            vf.store(false, Ordering::Release);
                            cx.waker().wake_by_ref();
                            Poll::Pending
                        } else {
                            Poll::Ready(SsrQueryOutcome::OkJson(r#"{"label":"NEVER"}"#.to_owned()))
                        }
                    })
                    .await
                })
            }
        }

        let mut out = VecAsyncOutput::new();
        let rep = block_on_std(stream_page_prepared_async(
            &dual_prepared,
            &AsyncSsrRequest::new("/", "")
                .with_deadline_ms(2_000)
                .with_context_validator(move || valid_check.load(Ordering::Acquire)),
            Arc::new(FlippingTransport { valid_flip }),
            &mut out,
        ))
        .unwrap();
        assert!(rep.queries_cancelled >= 1, "{rep:?}");
        assert!(!out.into_string().unwrap().contains("NEVER"));
    }

    // Subtest F: Dependent queries in async SSR (query 1 triggers query 2).
    {
        let dep_source = r#"
app "Async Dependent Queries" {
  layout shell;
  record Step1Req { seed: text; }
  record Step1Res { next_id: text; }
  record Step2Req { id: text; }
  record Step2Res { final_text: text; }
  capability step1 query(Step1Req)->Step1Res;
  capability step2 query(Step2Req)->Step2Res;
  actor main {
    uses step1, step2;
    resource first: Step1Res = step1(Step1Req { seed: "root" });
    resource second: Step2Res = step2(Step2Req { id: value_or(first.data, Step1Res { next_id: "" }).next_id }) when has_value(first.data);
    view {
      <section>
        {#if has_value(second.data)}
          <p class="final">{value_or(second.data, Step2Res { final_text: "" }).final_text}</p>
        {:else}
          <p class="loading">loading</p>
        {/if}
      </section>
    }
  }
}
"#;
        let dep_policy = WodgetPolicy::from_json(
            r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {
    "Step1Req": { "seed": "text" },
    "Step1Res": { "next_id": "text" },
    "Step2Req": { "id": "text" },
    "Step2Res": { "final_text": "text" }
  },
  "providers": {
    "step1_api": { "transport": "json", "path": "/api/step1" },
    "step2_api": { "transport": "json", "path": "/api/step2" }
  },
  "operations": {
    "step1": { "kind": "query", "input": { "record": "Step1Req" }, "output": { "record": "Step1Res" }, "binding": "step1_api" },
    "step2": { "kind": "query", "input": { "record": "Step2Req" }, "output": { "record": "Step2Res" }, "binding": "step2_api" }
  },
  "actors": {
    "main": { "reads": [], "uses": ["step1", "step2"] }
  }
}"#,
        )
        .unwrap();
        let rt_dir = make_stub_ssr_runtime_dir("sec9-dep");
        let dep_wasm = compile_wasm(
            dep_source,
            &dep_policy,
            Profile::Uix1,
            &WasmEmitOptions {
                enable_ssr: true,
                runtime_dir: Some(rt_dir.clone()),
                ..WasmEmitOptions::default()
            },
        )
        .unwrap();
        let _ = std::fs::remove_dir_all(&rt_dir);
        let dep_bundle = SsrBundle::from_wasm_bundle(&dep_wasm).unwrap();
        let transport = Arc::new(SyncTransportAdapter::new(Arc::new(
            ClosureSsrTransport::new(|req| {
                if req.path.ends_with("/step1") {
                    SsrQueryOutcome::OkJson(r#"{"next_id":"item-99"}"#.to_owned())
                } else {
                    let body_str = String::from_utf8_lossy(req.body.as_deref().unwrap_or(&[]));
                    assert!(body_str.contains("item-99"), "{body_str}");
                    SsrQueryOutcome::OkJson(r#"{"final_text":"DEPENDENT_OK"}"#.to_owned())
                }
            }),
        )));
        let mut out = VecAsyncOutput::new();
        let rep = block_on_std(stream_page_async(
            &dep_bundle,
            &AsyncSsrRequest::new("/", "").with_deadline_ms(2_000),
            transport,
            &mut out,
        ))
        .unwrap();
        assert_eq!(rep.queries_completed, 2);
        let html = out.into_string().unwrap();
        assert!(html.contains(">DEPENDENT_OK<"));
        let replays = extract_replay_entries(&html);
        assert_eq!(replays.len(), 2);
        assert_eq!(replays[0]["op"], "step1");
        assert_eq!(replays[1]["op"], "step2");
    }

    // Subtest G: AsyncSsrTrustedCapability via AsyncSsrCapabilityRegistry.
    {
        struct AsyncDemoTrusted;
        impl AsyncSsrTrustedCapability for AsyncDemoTrusted {
            fn invoke_async(
                &self,
                ctx: AsyncSsrTrustedContext,
            ) -> Pin<Box<dyn Future<Output = SsrQueryOutcome> + Send>> {
                Box::pin(async move {
                    let resp = ctx
                        .fetcher
                        .fetch_async(SsrMediatedFetchRequest::get("/api/ping"))
                        .await
                        .expect("async mediated fetch");
                    SsrQueryOutcome::OkJson(String::from_utf8(resp.body).unwrap())
                })
            }
        }
        let origin = "https://async-trusted.example.test";
        let ping_src = r#"
app "Async Trusted" {
  layout shell;
  record PingRes { ok: bool; }
  capability ping query(text)->PingRes;
  actor main {
    uses ping;
    resource res: PingRes = ping("go");
    view {
      <section>{#if has_value(res.data)}<p>ASYNC_TRUSTED_OK</p>{:else}<p>loading</p>{/if}</section>
    }
  }
}
"#;
        let plan = json!({
            "schema_version": 1,
            "family": "transport",
            "audience": "async-trusted-api",
            "destination": origin,
            "transport": {
                "origin": origin,
                "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"ping"}],
                "query": {},
                "method": "GET",
                "headers": {},
                "credential_headers": {},
                "credentials": "omit",
                "request_bytes": 128,
                "response_bytes": 4096,
                "deadline_ms": 5000,
                "evaluator": {
                    "schema_version": 1,
                    "rules": [{
                        "status": 200,
                        "body_sha256": null,
                        "headers": {},
                        "verdict": "applied",
                        "completion": { "tag": "ok", "variant": null }
                    }]
                }
            }
        });
        let (bundle, _) = compile_neutral_ssr_bundle(
            ping_src,
            "main",
            "async.trusted",
            Trust::TrustedHost,
            json!({ "PingRes": { "ok": "bool" } }),
            json!({}),
            json!({ "PingRes": { "kind": "record", "fields": { "ok": { "kind": "bool" } } } }),
            &[NeutralOpSpec {
                name: "ping",
                kind: "query",
                input_schema: json!({"kind":"text"}),
                output_schema: json!({"kind":"named","name":"PingRes"}),
                lang_in: json!("text"),
                lang_out: json!({"record":"PingRes"}),
                origin: Some(origin),
                transport_plan: Some(plan),
            }],
            None,
            Vec::new(),
            None,
        );
        let async_caps =
            AsyncSsrCapabilityRegistry::new().register_trusted("async.trusted", AsyncDemoTrusted);
        let transport = Arc::new(SyncTransportAdapter::new(Arc::new(
            ClosureHttpSsrTransport::new(|_| {
                SsrHttpOutcome::Response(SsrHttpResponse {
                    status: 200,
                    headers: Vec::new(),
                    body: br#"{"ok":true}"#.to_vec(),
                })
            }),
        )));
        let mut out = VecAsyncOutput::new();
        let rep = block_on_std(stream_page_async(
            &bundle,
            &AsyncSsrRequest::new("/", "")
                .with_deadline_ms(2_000)
                .with_async_capabilities(async_caps),
            transport,
            &mut out,
        ))
        .unwrap();
        assert_eq!(rep.queries_completed, 1);
        assert!(out.into_string().unwrap().contains("ASYNC_TRUSTED_OK"));
    }
}

#[test]
fn sec10_sec12_prepared_bundle_isolation_and_complete_profile_resource_admission() {
    // 1. PreparedBundle deterministic deployment_digest & 4-thread concurrent isolated renders.
    let policy = WodgetPolicy::from_json(CATALOG_APP_POLICY).unwrap();
    let rt_dir = make_stub_ssr_runtime_dir("sec10-prep");
    let wasm_bundle = compile_wasm(
        CATALOG_APP_SOURCE,
        &policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            runtime_dir: Some(rt_dir.clone()),
            ..WasmEmitOptions::default()
        },
    )
    .unwrap();
    let _ = std::fs::remove_dir_all(&rt_dir);
    let prepared1 = PreparedBundle::from_wasm_bundle(&wasm_bundle).unwrap();
    let prepared2 = PreparedBundle::from_wasm_bundle(&wasm_bundle).unwrap();
    assert_eq!(prepared1.deployment_digest(), prepared2.deployment_digest());
    assert_eq!(prepared1.deployment_digest().len(), 64);

    let mut handles = Vec::new();
    for idx in 0..4usize {
        let pb = prepared1.clone();
        handles.push(thread::spawn(move || {
            let tenant = format!("tenant-{idx}");
            let item_name = format!("ITEM_FOR_{idx}");
            let prefix = format!("iso-{idx}");
            let item_clone = item_name.clone();
            let transport = Arc::new(ClosureSsrTransport::new(move |_| {
                SsrQueryOutcome::OkJson(
                    json!({ "items": [{ "id": "1", "name": item_clone }] }).to_string(),
                )
            }));
            let mut actor = InProcessActorEngine::new();
            let mut broker = InProcessBrokerEngine::new();
            let mut out = Vec::new();
            let rep = stream_page_prepared(
                &pb,
                &SsrRequest::new("/", "")
                    .with_dom_prefix(&prefix)
                    .with_host(SsrHostContext::new().with_html_data_attr("data-tenant", &tenant)),
                &mut actor,
                &mut broker,
                transport,
                &mut out,
            )
            .unwrap();
            assert_eq!(rep.queries_completed, 1);
            let html = String::from_utf8(out).unwrap();
            assert!(html.contains(&format!(r#"data-tenant="{tenant}""#)));
            assert!(html.contains(&item_name));
            for other in 0..4usize {
                if other != idx {
                    assert!(
                        !html.contains(&format!("tenant-{other}")),
                        "cross-request tenant leak"
                    );
                    assert!(
                        !html.contains(&format!("ITEM_FOR_{other}")),
                        "cross-request payload leak"
                    );
                }
            }
        }));
    }
    for h in handles {
        h.join().unwrap();
    }

    // 2. Complete-profile unbounded neutral route + SsrResourceAdmission clean deferral.
    let origin = "https://complete.example.test";
    let large_source = r#"
app "Complete Profile Admission" {
  layout shell;
  record BlobRes { data: text; }
  capability fetch_blob query(text)->BlobRes;
  actor main {
    uses fetch_blob;
    resource blob: BlobRes = fetch_blob("big");
    view {
      <section>
        {#if has_value(blob.data)}
          <p class="blob-ok">BLOB_LOADED</p>
        {:else}
          <p class="loading">loading</p>
        {/if}
      </section>
    }
  }
}
"#;
    let complete_plan = json!({
        "schema_version": 2,
        "family": "transport",
        "audience": "complete-api",
        "destination": origin,
        "transport": {
            "origin": origin,
            "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"blob"}],
            "query": {},
            "method": "GET",
            "headers": {},
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 0,
            "response_bytes": 0,
            "deadline_ms": 5000,
            "evaluator": {
                "schema_version": 1,
                "rules": [{
                    "status": 200,
                    "body_sha256": null,
                    "headers": {},
                    "verdict": "applied",
                    "completion": { "tag": "ok", "variant": null }
                }]
            }
        }
    });
    let (mut complete_bundle, _) = compile_neutral_ssr_bundle(
        large_source,
        "main",
        "complete.direct",
        Trust::TrustedHost,
        json!({ "BlobRes": { "data": "text" } }),
        json!({}),
        json!({ "BlobRes": { "kind": "record", "fields": { "data": { "kind": "text" } } } }),
        &[NeutralOpSpec {
            name: "fetch_blob",
            kind: "query",
            input_schema: json!({"kind":"text"}),
            output_schema: json!({"kind":"named","name":"BlobRes"}),
            lang_in: json!("text"),
            lang_out: json!({"record":"BlobRes"}),
            origin: Some(origin),
            transport_plan: Some(complete_plan),
        }],
        None,
        Vec::new(),
        Some(ValueProfile::Complete),
    );
    complete_bundle.manifest.capabilities.approved[0].trust = "direct_broker".to_owned();
    let big_body = json!({ "data": "X".repeat(80_000) }).to_string();

    // 2a. Without host ceiling, 80 KiB Complete-profile response succeeds cleanly!
    {
        let body_clone = big_body.clone();
        let mut actor = InProcessActorEngine::new();
        let mut broker = InProcessBrokerEngine::new();
        let mut out = Vec::new();
        let rep = stream_page(
            &complete_bundle,
            &SsrRequest::new("/", "").with_deadline_ms(2_000),
            &mut actor,
            &mut broker,
            Arc::new(ClosureHttpSsrTransport::new(move |_| {
                SsrHttpOutcome::Response(SsrHttpResponse {
                    status: 200,
                    headers: Vec::new(),
                    body: body_clone.as_bytes().to_vec(),
                })
            })),
            &mut out,
        )
        .unwrap();
        assert_eq!(rep.queries_completed, 1);
        assert_eq!(rep.queries_deferred, 0);
        assert!(String::from_utf8(out).unwrap().contains("BLOB_LOADED"));
    }

    // 2b. With max_ssr_response_bytes(1024), 80 KiB response defers cleanly (no synthetic error!).
    {
        let body_clone = big_body.clone();
        let mut actor = InProcessActorEngine::new();
        let mut broker = InProcessBrokerEngine::new();
        let mut out = Vec::new();
        let rep = stream_page(
            &complete_bundle,
            &SsrRequest::new("/", "")
                .with_deadline_ms(2_000)
                .with_resource_admission(
                    SsrResourceAdmission::new().with_max_ssr_response_bytes(1024),
                ),
            &mut actor,
            &mut broker,
            Arc::new(ClosureHttpSsrTransport::new(move |_| {
                SsrHttpOutcome::Response(SsrHttpResponse {
                    status: 200,
                    headers: Vec::new(),
                    body: body_clone.as_bytes().to_vec(),
                })
            })),
            &mut out,
        )
        .unwrap();
        assert_eq!(rep.queries_completed, 0);
        assert_eq!(rep.queries_failed, 0);
        assert_eq!(rep.queries_deferred, 1);
        assert_eq!(rep.replay_entries_emitted, 0);
    }

    // 2c. With admission hook returning false, operation defers BEFORE hitting transport.
    {
        let hits = Arc::new(AtomicUsize::new(0));
        let hc = Arc::clone(&hits);
        let mut actor = InProcessActorEngine::new();
        let mut broker = InProcessBrokerEngine::new();
        let mut out = Vec::new();
        let rep = stream_page(
            &complete_bundle,
            &SsrRequest::new("/", "")
                .with_deadline_ms(2_000)
                .with_resource_admission(
                    SsrResourceAdmission::new()
                        .with_admission_hook(|req| req.operation != "fetch_blob"),
                ),
            &mut actor,
            &mut broker,
            Arc::new(ClosureHttpSsrTransport::new(move |_| {
                hc.fetch_add(1, Ordering::SeqCst);
                SsrHttpOutcome::Defer
            })),
            &mut out,
        )
        .unwrap();
        assert_eq!(hits.load(Ordering::SeqCst), 0);
        assert_eq!(rep.queries_deferred, 1);
        assert_eq!(rep.queries_failed, 0);
    }
}

#[test]
fn sec14_sec17_observability_metrics_wasm_module_cache_and_neutral_aliases() {
    let origin = "https://cache.example.test";
    let source = r#"
app "WASM Module Cache & Metrics" {
  layout shell;
  record PingRes { ok: bool; }
  capability ping query(text)->PingRes;
  actor main {
    uses ping;
    resource res: PingRes = ping("go");
    view {
      <section>{#if has_value(res.data)}<p>CACHED_OK</p>{:else}<p>loading</p>{/if}</section>
    }
  }
}
"#;
    let plan = json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "cache-api",
        "destination": origin,
        "transport": {
            "origin": origin,
            "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"ping"}],
            "query": {},
            "method": "GET",
            "headers": {},
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 128,
            "response_bytes": 4096,
            "deadline_ms": 5000,
            "evaluator": {
                "schema_version": 1,
                "rules": [{
                    "status": 200,
                    "body_sha256": null,
                    "headers": {},
                    "verdict": "applied",
                    "completion": { "tag": "ok", "variant": null }
                }]
            }
        }
    });
    let fake_wasm = b"fake-wasm-module-for-cache-test";
    let digest = sha256_hex(fake_wasm);
    let (bundle, _) = compile_neutral_ssr_bundle(
        source,
        "main",
        "cache.wasm",
        Trust::ConfinedWasm,
        json!({ "PingRes": { "ok": "bool" } }),
        json!({}),
        json!({ "PingRes": { "kind": "record", "fields": { "ok": { "kind": "bool" } } } }),
        &[NeutralOpSpec {
            name: "ping",
            kind: "query",
            input_schema: json!({"kind":"text"}),
            output_schema: json!({"kind":"named","name":"PingRes"}),
            lang_in: json!("text"),
            lang_out: json!({"record":"PingRes"}),
            origin: Some(origin),
            transport_plan: Some(plan),
        }],
        Some(digest.clone()),
        Vec::new(),
        None,
    );
    let origin_id = *bundle.manifest.origins.get(origin).expect("origin_id");
    let gw_plan = json!({
        "version": 1,
        "ops": [{
            "op_id": 1,
            "operation": "ping",
            "kind": "http",
            "origin_id": origin_id,
            "origin": origin,
            "method": "GET",
            "credentials": 0,
            "path_template": "/api/ping",
            "body_mode": "none",
            "max_response_bytes": 65536
        }]
    })
    .to_string();

    struct CountingInstance {
        inner: Box<dyn WasmCapabilityInstance>,
        disposed: Arc<AtomicUsize>,
    }
    impl WasmCapabilityInstance for CountingInstance {
        fn abi_version(&mut self) -> u32 {
            self.inner.abi_version()
        }
        fn init_plan(&mut self, plan_bytes: &[u8]) -> i32 {
            self.inner.init_plan(plan_bytes)
        }
        fn start(&mut self, op_id: u32, arg_bytes: &[u8]) -> i32 {
            self.inner.start(op_id, arg_bytes)
        }
        fn on_response(&mut self, status: u32, body_bytes: &[u8]) -> i32 {
            self.inner.on_response(status, body_bytes)
        }
        fn on_response_with_headers(
            &mut self,
            status: u32,
            headers: &[(String, String)],
            body_bytes: &[u8],
        ) -> i32 {
            self.inner
                .on_response_with_headers(status, headers, body_bytes)
        }
        fn output(&self) -> &[u8] {
            self.inner.output()
        }
        fn dispose(&mut self) -> i32 {
            self.disposed.fetch_add(1, Ordering::SeqCst);
            self.inner.dispose()
        }
    }

    struct MockCompiledModule {
        digest: String,
        abi_version: u32,
        plan_json: Vec<u8>,
        instantiations: Arc<AtomicUsize>,
        disposals: Arc<AtomicUsize>,
    }
    impl CompiledWasmCapabilityModule for MockCompiledModule {
        fn artifact_digest(&self) -> &str {
            &self.digest
        }
        fn abi_version(&self) -> u32 {
            self.abi_version
        }
        fn required_imports(&self) -> &[String] {
            &[]
        }
        fn instantiate(&self) -> Result<Box<dyn WasmCapabilityInstance>, String> {
            self.instantiations.fetch_add(1, Ordering::SeqCst);
            let factory: &dyn ProviderCapabilityFactory =
                &DeclarativeHttpCapability::from_plan_json(self.plan_json.clone())?
                    .with_source_digest(&self.digest);
            let inner = factory.instantiate()?;
            Ok(Box::new(CountingInstance {
                inner,
                disposed: Arc::clone(&self.disposals),
            }))
        }
    }

    struct MockBackend {
        compiles: Arc<AtomicUsize>,
        instantiations: Arc<AtomicUsize>,
        disposals: Arc<AtomicUsize>,
        plan_json: Vec<u8>,
        abi_version: u32,
    }
    impl WasmCapabilityBackend for MockBackend {
        fn compile_module(
            &self,
            _wasm_bytes: &[u8],
            artifact_digest: &str,
        ) -> Result<Arc<dyn CompiledWasmCapabilityModule>, String> {
            self.compiles.fetch_add(1, Ordering::SeqCst);
            Ok(Arc::new(MockCompiledModule {
                digest: artifact_digest.to_owned(),
                abi_version: self.abi_version,
                plan_json: self.plan_json.clone(),
                instantiations: Arc::clone(&self.instantiations),
                disposals: Arc::clone(&self.disposals),
            }))
        }
    }

    let compiles = Arc::new(AtomicUsize::new(0));
    let instantiations = Arc::new(AtomicUsize::new(0));
    let disposals = Arc::new(AtomicUsize::new(0));
    let backend = Arc::new(MockBackend {
        compiles: Arc::clone(&compiles),
        instantiations: Arc::clone(&instantiations),
        disposals: Arc::clone(&disposals),
        plan_json: gw_plan.as_bytes().to_vec(),
        abi_version: 1,
    });
    let cache = WasmCapabilityModuleCache::new(backend);

    // Digest mismatch rejected fail-closed.
    assert!(
        cache
            .get_or_compile(fake_wasm, Some(&"0".repeat(64)), 1)
            .is_err()
    );
    // Unsupported ABI version rejected fail-closed.
    assert!(cache.get_or_compile(fake_wasm, Some(&digest), 2).is_err());

    // First valid compile -> 1 miss, 0 hits.
    let m1 = cache.get_or_compile(fake_wasm, Some(&digest), 1).unwrap();
    assert_eq!(cache.cache_misses(), 1);
    assert_eq!(cache.cache_hits(), 0);
    assert_eq!(cache.cached_count(), 1);

    // Subsequent fetches -> cache hits, zero extra compiles!
    let m2 = cache.get_or_compile(fake_wasm, Some(&digest), 1).unwrap();
    let _m3 = cache.get_or_compile(fake_wasm, Some(&digest), 1).unwrap();
    assert_eq!(compiles.load(Ordering::SeqCst), 1);
    assert_eq!(cache.cache_misses(), 1);
    assert_eq!(cache.cache_hits(), 2);

    // Run 2 independent requests using cached modules -> 2 isolated instantiations + 2 disposals!
    let prepared = PreparedBundle::from_bundle(bundle).unwrap();
    for m in [m1, m2] {
        let factory = CachedWasmCapabilityFactory::new(m, gw_plan.as_bytes()).with_op_id("ping", 1);
        let caps = SsrCapabilityRegistry::new().register_wasm("cache.wasm", factory);
        prepared.validate_capability_registry(&caps).unwrap();

        let mut actor = InProcessActorEngine::new();
        let mut broker = InProcessBrokerEngine::new();
        let mut out = Vec::new();
        let rep = stream_page_prepared(
            &prepared,
            &SsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_capabilities(caps),
            &mut actor,
            &mut broker,
            Arc::new(ClosureHttpSsrTransport::new(|_| {
                SsrHttpOutcome::Response(SsrHttpResponse {
                    status: 200,
                    headers: Vec::new(),
                    body: br#"{"ok":true}"#.to_vec(),
                })
            })),
            &mut out,
        )
        .unwrap();
        assert_eq!(rep.queries_completed, 1);
        assert_eq!(rep.queries_failed, 0);
        assert_eq!(rep.chunks_streamed, rep.chunks_flushed);
        assert_eq!(rep.total_output_bytes, out.len());
        assert_eq!(rep.max_observed_concurrency, 1);
        assert!(rep.total_render_us >= rep.time_to_first_flush_us);
        assert!(rep.time_to_first_flush_us >= rep.shell_prep_us);
        assert!(rep.total_render_ms() >= 0.0);
        assert!(rep.time_to_first_flush_ms() >= 0.0);
        assert!(rep.shell_prep_ms() >= 0.0);
        assert!(String::from_utf8(out).unwrap().contains("CACHED_OK"));
    }
    assert_eq!(instantiations.load(Ordering::SeqCst), 2);
    assert_eq!(disposals.load(Ordering::SeqCst), 2);
}

#[test]
fn audit_p1_p2_p3_async_tagged_drop_guard_credentials_disjoint_img_csp_and_trusted_protocol() {
    use std::future::Future;
    use std::pin::Pin;
    use std::task::{Context, Poll, Waker};

    // ------------------------------------------------------------------------
    // 1. P1 #2: Async `SsrQueryOutcome::Tagged` enforces `max_response_bytes`
    //    AND falls back to `"protocol"` error delivery on non-zero actor rc.
    // ------------------------------------------------------------------------
    {
        let mut bundle = compile_catalog_bundle();
        let list_slot = bundle.manifest.op_to_slot["list_items"];
        bundle.manifest.routes[list_slot].response_bytes = 32;

        // 1a. Oversized async Tagged payload -> `"budget"` error replay.
        let transport_budget = Arc::new(SyncTransportAdapter::new(Arc::new(
            ClosureSsrTransport::new(|_| SsrQueryOutcome::Tagged {
                variant: "ok".to_owned(),
                raw_json: format!(r#"{{"items":[],"pad":"{}"}}"#, "z".repeat(128)),
            }),
        )));
        let mut out = VecAsyncOutput::new();
        let rep = block_on_std(stream_page_async(
            &bundle,
            &AsyncSsrRequest::new("/", "").with_deadline_ms(1_500),
            transport_budget,
            &mut out,
        ))
        .unwrap();
        assert_eq!(rep.queries_failed, 1);
        let replays = extract_replay_entries(&out.into_string().unwrap());
        assert_eq!(replays.len(), 1);
        assert_eq!(replays[0]["kind"], "error");
        assert_eq!(replays[0]["code"], "budget");

        // 1b. Non-zero non-ERR_RUNTIME return from `deliver_tagged_response` -> `"protocol"` error replay.
        struct RejectingTaggedActor(InProcessActorEngine);
        impl ActorEngine for RejectingTaggedActor {
            fn capabilities_flags(&self) -> u32 {
                self.0.capabilities_flags()
            }
            fn load_program(&mut self, wir: &[u8]) -> i32 {
                self.0.load_program(wir)
            }
            fn set_dom_prefix(&mut self, prefix: &str) -> i32 {
                self.0.set_dom_prefix(prefix)
            }
            fn set_ssr_context(&mut self, ctx: &[u8]) -> i32 {
                self.0.set_ssr_context(ctx)
            }
            fn mount_ssr(&mut self) -> (i32, Vec<u8>) {
                self.0.mount_ssr()
            }
            fn deliver_response(&mut self, bytes: &[u8]) -> (i32, Vec<u8>) {
                self.0.deliver_response(bytes)
            }
            fn deliver_tagged_response(&mut self, _bytes: &[u8]) -> (i32, Vec<u8>) {
                (-3, Vec::new())
            }
            fn deliver_error(&mut self, bytes: &[u8]) -> (i32, Vec<u8>) {
                self.0.deliver_error(bytes)
            }
            fn cancel_effect(&mut self, effect_id: u32) -> (i32, Vec<u8>) {
                self.0.cancel_effect(effect_id)
            }
            fn dispose(&mut self) -> (i32, Vec<u8>) {
                self.0.dispose()
            }
        }
        let mut bundle_proto = compile_catalog_bundle();
        bundle_proto.manifest.routes[list_slot].response_bytes = 4096;
        let prepared_proto = PreparedBundle::from_bundle(bundle_proto).unwrap();
        let transport_bad = Arc::new(SyncTransportAdapter::new(Arc::new(
            ClosureSsrTransport::new(|_| SsrQueryOutcome::Tagged {
                variant: "ok".to_owned(),
                raw_json: r#"{"items":[]}"#.to_owned(),
            }),
        )));
        let mut out2 = VecAsyncOutput::new();
        let rep2 = block_on_std(stream_page_async_with_engines(
            &prepared_proto,
            &AsyncSsrRequest::new("/", "").with_deadline_ms(1_500),
            RejectingTaggedActor(InProcessActorEngine::new()),
            InProcessBrokerEngine::new(),
            transport_bad,
            &mut out2,
        ))
        .unwrap();
        assert_eq!(rep2.queries_failed, 1);
        let replays2 = extract_replay_entries(&out2.into_string().unwrap());
        assert_eq!(replays2.len(), 1);
        assert_eq!(replays2[0]["kind"], "error");
        assert_eq!(replays2[0]["code"], "protocol");
    }

    // ------------------------------------------------------------------------
    // 2. P1 #4: Dropping `stream_page_async_with_engines` mid-flight disposes
    //    actor AND cancels active queries; early `?` error also disposes actor.
    // ------------------------------------------------------------------------
    {
        struct SpyActor {
            inner: InProcessActorEngine,
            disposed: Arc<AtomicUsize>,
        }
        impl ActorEngine for SpyActor {
            fn capabilities_flags(&self) -> u32 {
                self.inner.capabilities_flags()
            }
            fn load_program(&mut self, wir: &[u8]) -> i32 {
                self.inner.load_program(wir)
            }
            fn set_dom_prefix(&mut self, prefix: &str) -> i32 {
                self.inner.set_dom_prefix(prefix)
            }
            fn set_ssr_context(&mut self, ctx: &[u8]) -> i32 {
                self.inner.set_ssr_context(ctx)
            }
            fn mount_ssr(&mut self) -> (i32, Vec<u8>) {
                self.inner.mount_ssr()
            }
            fn deliver_response(&mut self, bytes: &[u8]) -> (i32, Vec<u8>) {
                self.inner.deliver_response(bytes)
            }
            fn deliver_tagged_response(&mut self, bytes: &[u8]) -> (i32, Vec<u8>) {
                self.inner.deliver_tagged_response(bytes)
            }
            fn deliver_error(&mut self, bytes: &[u8]) -> (i32, Vec<u8>) {
                self.inner.deliver_error(bytes)
            }
            fn cancel_effect(&mut self, effect_id: u32) -> (i32, Vec<u8>) {
                self.inner.cancel_effect(effect_id)
            }
            fn dispose(&mut self) -> (i32, Vec<u8>) {
                self.disposed.fetch_add(1, Ordering::SeqCst);
                self.inner.dispose()
            }
        }

        struct HangingTransport {
            started: Arc<AtomicBool>,
            query_token: Arc<Mutex<Option<SsrCancellationToken>>>,
        }
        impl AsyncSsrTransport for HangingTransport {
            fn execute_http_async<'a>(
                &'a self,
                _req: SsrHttpRequest,
                _cancel: SsrCancellationToken,
            ) -> Pin<Box<dyn Future<Output = SsrHttpOutcome> + Send + 'a>> {
                Box::pin(async { SsrHttpOutcome::Defer })
            }
            fn execute_query_async<'a>(
                &'a self,
                _req: SsrQueryRequest,
                cancel: SsrCancellationToken,
            ) -> Pin<Box<dyn Future<Output = SsrQueryOutcome> + Send + 'a>> {
                self.started.store(true, Ordering::SeqCst);
                *self.query_token.lock().unwrap() = Some(cancel.clone());
                Box::pin(async move {
                    cancel.cancelled().await;
                    SsrQueryOutcome::Error {
                        code: "cancelled".to_owned(),
                        message: "cancelled".to_owned(),
                    }
                })
            }
        }

        let prepared = PreparedBundle::from_bundle(compile_catalog_bundle()).unwrap();

        // 2a. Early `?` return (invalid page_options) must dispose actor.
        let early_disposed = Arc::new(AtomicUsize::new(0));
        let mut early_out = VecAsyncOutput::new();
        let early_res = block_on_std(stream_page_async_with_engines(
            &prepared,
            &AsyncSsrRequest::new("/", "")
                .with_page_options(SsrPageOptions::new().with_application_base("/bad/%2e%2e/")),
            SpyActor {
                inner: InProcessActorEngine::new(),
                disposed: Arc::clone(&early_disposed),
            },
            InProcessBrokerEngine::new(),
            Arc::new(SyncTransportAdapter::new(Arc::new(
                ClosureSsrTransport::new(|_| SsrQueryOutcome::Defer),
            ))),
            &mut early_out,
        ));
        assert!(early_res.is_err());
        assert_eq!(
            early_disposed.load(Ordering::SeqCst),
            1,
            "early `?` error must dispose actor via RAII guard"
        );

        // 2b. Dropping the future mid-flight must dispose actor AND cancel active query.
        let mid_disposed = Arc::new(AtomicUsize::new(0));
        let started = Arc::new(AtomicBool::new(false));
        let query_token = Arc::new(Mutex::new(None::<SsrCancellationToken>));
        let mut mid_out = VecAsyncOutput::new();
        let req = AsyncSsrRequest::new("/", "").with_deadline_ms(5_000);
        let transport = Arc::new(HangingTransport {
            started: Arc::clone(&started),
            query_token: Arc::clone(&query_token),
        });
        {
            let mut fut = Box::pin(stream_page_async_with_engines(
                &prepared,
                &req,
                SpyActor {
                    inner: InProcessActorEngine::new(),
                    disposed: Arc::clone(&mid_disposed),
                },
                InProcessBrokerEngine::new(),
                transport,
                &mut mid_out,
            ));
            let waker = Waker::noop();
            let mut cx = Context::from_waker(waker);
            assert!(matches!(fut.as_mut().poll(&mut cx), Poll::Pending));
            assert!(started.load(Ordering::SeqCst));
            // Drop `fut` while query is still pending!
        }
        assert_eq!(
            mid_disposed.load(Ordering::SeqCst),
            1,
            "dropping async render future must call actor.dispose()"
        );
        assert!(
            query_token
                .lock()
                .unwrap()
                .as_ref()
                .expect("query token captured")
                .is_cancelled(),
            "dropping async render future must cancel in-flight query token"
        );
    }

    // ------------------------------------------------------------------------
    // 3. P1 #3 + P3 #13 + P2 #10: Credential origin/destination/plan_digest/
    //    max_bytes==0 hardening, raw provider error redaction,
    //    InProcessAuthorized collision check, and trusted_host error after ok rule.
    // ------------------------------------------------------------------------
    {
        let origin = "https://strict-cred.example.test";
        let src = r#"
app "Strict Cred & Protocol" {
  layout shell;
  record PingRes { ok: bool; }
  capability ping query(text)->PingRes;
  actor main {
    uses ping;
    resource res: PingRes = ping("go");
    view {
      <section>
        {#if has_value(res.data)}<p>ok</p>{:else}<p>{value_or(res.error, "loading")}</p>{/if}
      </section>
    }
  }
}
"#;
        let plan = json!({
            "schema_version": 1,
            "family": "transport",
            "audience": "strict-cred",
            "destination": origin,
            "transport": {
                "origin": origin,
                "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"ping"}],
                "query": {},
                "method": "GET",
                "headers": {},
                "credential_headers": { "authorization": 64, "x-session-proof": 64 },
                "credentials": "omit",
                "request_bytes": 256,
                "response_bytes": 4096,
                "deadline_ms": 5000,
                "evaluator": {
                    "schema_version": 1,
                    "rules": [{
                        "status": 200,
                        "body_sha256": null,
                        "headers": {},
                        "verdict": "applied",
                        "completion": { "tag": "ok", "variant": null }
                    }]
                }
            }
        });
        let (mut direct_bundle, _) = compile_neutral_ssr_bundle(
            src,
            "main",
            "strict.direct",
            Trust::TrustedHost,
            json!({ "PingRes": { "ok": "bool" } }),
            json!({}),
            json!({ "PingRes": { "kind": "record", "fields": { "ok": { "kind": "bool" } } } }),
            &[NeutralOpSpec {
                name: "ping",
                kind: "query",
                input_schema: json!({"kind":"text"}),
                output_schema: json!({"kind":"named","name":"PingRes"}),
                lang_in: json!("text"),
                lang_out: json!({"record":"PingRes"}),
                origin: Some(origin),
                transport_plan: Some(plan.clone()),
            }],
            None,
            Vec::new(),
            None,
        );
        direct_bundle.manifest.capabilities.approved[0].trust = "direct_broker".to_owned();

        // 3a. Raw credential provider error message MUST NEVER leak into HTML or replay!
        let provider_leaking = Arc::new(ClosureCredentialProvider::new(|_| {
            Err(SsrCredentialError::AuthRequired(
                "INTERNAL_SECRET_DIAG_DO_NOT_LEAK_9911".to_owned(),
            ))
        }));
        let mut actor = InProcessActorEngine::new();
        let mut broker = InProcessBrokerEngine::new();
        let mut html = Vec::new();
        let _ = stream_page(
            &direct_bundle,
            &SsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_credential_provider(provider_leaking),
            &mut actor,
            &mut broker,
            Arc::new(ClosureHttpSsrTransport::new(|_| panic!("must not fetch"))),
            &mut html,
        )
        .unwrap();
        let html_text = String::from_utf8(html).unwrap();
        assert!(
            !html_text.contains("INTERNAL_SECRET_DIAG_DO_NOT_LEAK_9911"),
            "raw provider error text must never leak into HTML or replay"
        );
        let replays = extract_replay_entries(&html_text);
        assert_eq!(replays[0]["code"], "auth_required");

        // 3b. Tampered route metadata (destination != origin, missing plan_digest, max_bytes == 0)
        //     must ALL fail closed with `"denied"`.
        let valid_provider = Arc::new(ClosureCredentialProvider::new(|_| {
            Ok(SsrCredentialMap::new()
                .with_header("authorization", "Bearer ok")
                .with_header("x-session-proof", "proof-ok"))
        }));
        type BundleMutator = fn(&mut SsrBundle);
        let tampered_variants: [(&str, BundleMutator); 3] = [
            ("destination_mismatch", |b| {
                b.manifest.routes[0].destination = Some("https://other.example.test".to_owned());
            }),
            ("missing_plan_digest", |b| {
                b.manifest.routes[0].plan_digest = None;
            }),
            ("zero_max_bytes", |b| {
                b.manifest.routes[0]
                    .credential_headers
                    .insert("authorization".to_owned(), 0);
            }),
        ];
        for (label, mutate) in tampered_variants {
            let mut tb = direct_bundle.clone();
            mutate(&mut tb);
            let mut a = InProcessActorEngine::new();
            let mut br = InProcessBrokerEngine::new();
            let mut out = Vec::new();
            let _ = stream_page(
                &tb,
                &SsrRequest::new("/", "")
                    .with_deadline_ms(1_500)
                    .with_credential_provider(Arc::clone(&valid_provider) as _),
                &mut a,
                &mut br,
                Arc::new(ClosureHttpSsrTransport::new(|_| panic!("must not fetch"))),
                &mut out,
            )
            .unwrap();
            let replays = extract_replay_entries(&String::from_utf8(out).unwrap());
            assert_eq!(replays.len(), 1, "{label}");
            assert_eq!(replays[0]["kind"], "error", "{label}");
            assert_eq!(replays[0]["code"], "denied", "{label}");
        }

        // 3c. P3 #13: InProcessAuthorized still blocks provider-supplied header colliding with
        //     declared `route.credential_headers` AND P2 #10: trusted_host returning Error after
        //     matching an `"ok"` evaluator rule returns `"protocol"` (not `"unavailable"`).
        let (trusted_bundle, _) = compile_neutral_ssr_bundle(
            src,
            "main",
            "strict.trusted",
            Trust::TrustedHost,
            json!({ "PingRes": { "ok": "bool" } }),
            json!({}),
            json!({ "PingRes": { "kind": "record", "fields": { "ok": { "kind": "bool" } } } }),
            &[NeutralOpSpec {
                name: "ping",
                kind: "query",
                input_schema: json!({"kind":"text"}),
                output_schema: json!({"kind":"named","name":"PingRes"}),
                lang_in: json!("text"),
                lang_out: json!({"record":"PingRes"}),
                origin: Some(origin),
                transport_plan: Some(plan),
            }],
            None,
            Vec::new(),
            None,
        );
        // P3 #13 check: InProcessAuthorized still rejects provider-supplied header colliding
        // with declared `route.credential_headers` (`x-session-proof`).
        {
            let collision_denied = Arc::new(AtomicBool::new(false));
            let cd = Arc::clone(&collision_denied);
            let caps =
                SsrCapabilityRegistry::new().register_trusted_fn("strict.trusted", move |ctx| {
                    let mut freq = SsrMediatedFetchRequest::get("/api/ping");
                    freq.headers.push((
                        "X-Session-Proof".to_owned(),
                        "forged-by-provider".to_owned(),
                    ));
                    if matches!(
                        ctx.fetcher.fetch(freq),
                        Err(SsrMediatedFetchError::Denied(_))
                    ) {
                        cd.store(true, Ordering::SeqCst);
                    }
                    SsrQueryOutcome::Error {
                        code: "denied".to_owned(),
                        message: "collision rejected".to_owned(),
                    }
                });
            let mut tb_collision = trusted_bundle.clone();
            // Allow `x-session-proof` through the broker plan as a non-fixed header so the
            // post-broker `InProcessAuthorized` credential collision check is what rejects it.
            tb_collision.manifest.routes[0]
                .plan
                .fields
                .push(wodget::wasm::WireFieldRule {
                    name: 2,
                    channel: 2,
                    max_bytes: 15,
                    fixed: Some("x-session-proof".to_owned()),
                });
            tb_collision.manifest.routes[0]
                .plan
                .fields
                .push(wodget::wasm::WireFieldRule {
                    name: 3,
                    channel: 2,
                    max_bytes: 64,
                    fixed: None,
                });
            let mut a = InProcessActorEngine::new();
            let mut br = InProcessBrokerEngine::new();
            let mut out = Vec::new();
            let _ = stream_page(
                &tb_collision,
                &SsrRequest::new("/", "")
                    .with_deadline_ms(1_500)
                    .with_capabilities(caps)
                    .with_in_process_authorized(),
                &mut a,
                &mut br,
                Arc::new(ClosureHttpSsrTransport::new(|_| {
                    panic!("colliding credential header must never reach transport")
                })),
                &mut out,
            )
            .unwrap();
            assert!(
                collision_denied.load(Ordering::SeqCst),
                "InProcessAuthorized must reject provider header colliding with route.credential_headers"
            );
        }

        // P2 #10 check: HTTP 200 matches `"ok"` rule, provider returns Error -> `"protocol"`.
        {
            let caps = SsrCapabilityRegistry::new().register_trusted_fn("strict.trusted", |ctx| {
                let _ = ctx
                    .fetcher
                    .fetch(SsrMediatedFetchRequest::get("/api/ping"))
                    .expect("fetch succeeds");
                SsrQueryOutcome::Error {
                    code: "unavailable".to_owned(),
                    message: "synthetic provider failure after 200 ok".to_owned(),
                }
            });
            let mut a = InProcessActorEngine::new();
            let mut br = InProcessBrokerEngine::new();
            let mut out = Vec::new();
            let _ = stream_page(
                &trusted_bundle,
                &SsrRequest::new("/", "")
                    .with_deadline_ms(1_500)
                    .with_capabilities(caps)
                    .with_in_process_authorized(),
                &mut a,
                &mut br,
                Arc::new(ClosureHttpSsrTransport::new(|_| {
                    SsrHttpOutcome::Response(SsrHttpResponse {
                        status: 200,
                        headers: Vec::new(),
                        body: br#"{"ok":true}"#.to_vec(),
                    })
                })),
                &mut out,
            )
            .unwrap();
            let replays = extract_replay_entries(&String::from_utf8(out).unwrap());
            assert_eq!(replays.len(), 1);
            assert_eq!(replays[0]["kind"], "error");
            assert_eq!(
                replays[0]["code"], "protocol",
                "error returned after matching an `ok` rule must normalize to `protocol`"
            );
        }
    }

    // ------------------------------------------------------------------------
    // 4. P1 #5 + P2 #6 + P2 #8 + P2 #9: Disjoint root-relative `img src`,
    //    cross-origin asset CSP, bootstrap_module autostart guard, and
    //    percent-encoded traversal rejection.
    // ------------------------------------------------------------------------
    {
        // P2 #8: `with_bootstrap_module` automatically sets `autostart = false`;
        // explicitly forcing `autostart = true` + `bootstrap_module` fails closed!
        let auto_off = SsrPageOptions::new().with_bootstrap_module("boot.mjs");
        assert!(!auto_off.autostart);

        let bundle = compile_catalog_bundle();
        let mut a = InProcessActorEngine::new();
        let mut b = InProcessBrokerEngine::new();
        let mut out = Vec::new();
        let err = stream_page(
            &bundle,
            &SsrRequest::new("/", "").with_page_options(
                SsrPageOptions::new()
                    .with_bootstrap_module("boot.mjs")
                    .with_autostart(true),
            ),
            &mut a,
            &mut b,
            Arc::new(ClosureSsrTransport::new(|_| SsrQueryOutcome::Defer)),
            &mut out,
        )
        .expect_err("autostart=true with bootstrap_module must fail closed");
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);

        // P2 #9: Reject percent-encoded traversal and malformed `%` escapes.
        for bad in [
            SsrPageOptions::new().with_application_base("/app/%2e%2e/"),
            SsrPageOptions::new().with_asset_base("/static/%2E%2E/"),
            SsrPageOptions::new().with_bootstrap_module("/static/%2fboot.mjs"),
            SsrPageOptions::new().with_stylesheet("/static/%5cstyle.css"),
            SsrPageOptions::new().with_stylesheet("/static/bad%2.css"),
            SsrPageOptions::new().with_stylesheet("/static/bad%ZZ.css"),
        ] {
            let mut a = InProcessActorEngine::new();
            let mut b = InProcessBrokerEngine::new();
            let mut out = Vec::new();
            let e = stream_page(
                &bundle,
                &SsrRequest::new("/", "").with_page_options(bad),
                &mut a,
                &mut b,
                Arc::new(ClosureSsrTransport::new(|_| SsrQueryOutcome::Defer)),
                &mut out,
            )
            .expect_err("encoded traversal / malformed % must fail closed");
            assert_eq!(e.kind(), io::ErrorKind::InvalidInput);
        }

        // P2 #6: Cross-origin authorized `asset_base` extends emitted CSP directives.
        let mut cdn_bundle = with_dummy_http_runtimes(compile_catalog_bundle());
        cdn_bundle
            .manifest
            .origins
            .insert("https://cdn.example.test".to_owned(), 2);
        let cdn_opts = SsrPageOptions::new()
            .with_application_base("/portal/")
            .with_asset_base("https://cdn.example.test/rev-1/")
            .with_bootstrap_module("https://cdn.example.test/rev-1/boot.mjs")
            .with_stylesheet("https://cdn.example.test/rev-1/theme.css");
        let mut a = InProcessActorEngine::new();
        let mut b = InProcessBrokerEngine::new();
        let mut html = Vec::new();
        let _ = stream_page(
            &cdn_bundle,
            &SsrRequest::new("/portal/", "").with_page_options(cdn_opts.clone()),
            &mut a,
            &mut b,
            Arc::new(ClosureSsrTransport::new(|_| SsrQueryOutcome::Defer)),
            &mut html,
        )
        .unwrap();
        let html_text = String::from_utf8(html).unwrap();
        let expected_csp = build_wasm_csp_with_asset_origins(
            false,
            &cdn_bundle.manifest.origins,
            &std::collections::BTreeSet::from(["https://cdn.example.test".to_owned()]),
        )
        .unwrap();
        assert!(
            expected_csp.contains("script-src 'self' 'wasm-unsafe-eval' https://cdn.example.test")
        );
        assert!(expected_csp.contains("style-src 'self' https://cdn.example.test"));
        assert!(expected_csp.contains("img-src 'self' https://cdn.example.test"));
        assert!(!expected_csp.contains("unsafe-inline"));
        assert!(html_text.contains("https://cdn.example.test"));

        // Verify HTTP server response header also includes the extended CSP!
        let mut resp = Vec::new();
        let raw_http = "GET /portal/ HTTP/1.1\r\nHost: 127.0.0.1:8080\r\n\r\n";
        handle_http_bytes(
            Arc::new(cdn_bundle),
            8080,
            SsrServerOptions::static_only(1_500).with_page_options(cdn_opts),
            &mut Cursor::new(raw_http.as_bytes()),
            &mut resp,
        )
        .unwrap();
        let resp_str = String::from_utf8(resp).unwrap();
        assert!(
            resp_str.contains(&format!("Content-Security-Policy: {expected_csp}\r\n")),
            "HTTP CSP header must include authorized cross-origin asset origin: {resp_str}"
        );

        // P1 #5: Disjoint root-relative `application_base = "/portal/"` +
        //        `asset_base = "/static/v99/"` emits `<img src="/static/v99/assets/...">`!
        let img_source = r#"
app "Disjoint Asset Img" {
  layout shell;
  asset logo: image from "./logo.png";
  actor main {
    view {
      <section>
        <img class="logo" src={logo} alt="Logo">
      </section>
    }
  }
}
"#;
        let img_policy = WodgetPolicy::from_json(
            r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {},
  "actors": {
    "main": { "reads": [], "uses": [] }
  }
}"#,
        )
        .unwrap();
        // Minimal valid 1x1 PNG.
        const PNG_1X1: &[u8] = &[
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H',
            b'D', b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
            0x00, 0x90, 0x77, 0x53, 0xDE, 0x00, 0x00, 0x00, 0x0C, b'I', b'D', b'A', b'T', 0x08,
            0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D,
            0xB0, 0x00, 0x00, 0x00, 0x00, b'I', b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82,
        ];
        let linked = wodget::modules::link(
            "app.ifc",
            &BTreeMap::from([("app.ifc".to_owned(), img_source.to_owned())]),
        )
        .unwrap()
        .with_asset_snapshots(&BTreeMap::from([("logo.png".to_owned(), PNG_1X1.to_vec())]))
        .unwrap();
        let rt_dir = make_stub_ssr_runtime_dir("img-asset-base");
        let img_wasm = wodget::wasm::compile_wasm_linked(
            &linked,
            &img_policy,
            Profile::Uix1,
            None,
            &WasmEmitOptions {
                enable_ssr: true,
                runtime_dir: Some(rt_dir.clone()),
                ..WasmEmitOptions::default()
            },
        )
        .unwrap();
        let _ = std::fs::remove_dir_all(&rt_dir);
        let img_bundle = SsrBundle::from_wasm_bundle(&img_wasm).unwrap();
        let asset_rel = img_bundle
            .manifest
            .assets
            .values()
            .next()
            .expect("bundled image asset")
            .path
            .trim_start_matches("./")
            .trim_start_matches('/')
            .to_owned();
        let mut a = InProcessActorEngine::new();
        let mut b = InProcessBrokerEngine::new();
        let mut img_html = Vec::new();
        let _ = stream_page(
            &img_bundle,
            &SsrRequest::new("/portal/", "").with_page_options(
                SsrPageOptions::new()
                    .with_application_base("/portal/")
                    .with_asset_base("/static/v99/"),
            ),
            &mut a,
            &mut b,
            Arc::new(ClosureSsrTransport::new(|_| SsrQueryOutcome::Defer)),
            &mut img_html,
        )
        .unwrap();
        let img_html_str = String::from_utf8(img_html).unwrap();
        let expected_src = format!(r#"src="/static/v99/{asset_rel}""#);
        let wrong_src = format!(r#"src="/portal/{asset_rel}""#);
        assert!(
            img_html_str.contains(&expected_src),
            "disjoint root-relative asset_base must resolve img src under asset_base ({expected_src}): {img_html_str}"
        );
        assert!(
            !img_html_str.contains(&wrong_src),
            "img src must NOT resolve under application_base ({wrong_src})"
        );
        assert!(
            !img_html_str.contains("wodget-ssr-asset-base.invalid"),
            "internal sentinel must never leak into emitted HTML"
        );
    }
}

#[test]
fn audit_remediation_p1_p2_p3_ssr_core_invariants() {
    use std::pin::Pin;
    use wodget_ssr::{
        AsyncSsrCapabilityRegistry, AsyncSsrCredentialProvider, AsyncSsrTrustedCapability,
        AsyncSsrTrustedContext, SyncCredentialProviderAdapter, prerender_route,
    };

    // ------------------------------------------------------------------------
    // Helper neutral bundle with declared credential_headers
    // ------------------------------------------------------------------------
    let cred_source = r#"
app "Audit Remediation Core" {
  layout shell;
  record PingRes { ok: bool; }
  capability ping query(text)->PingRes;
  actor main {
    uses ping;
    resource res: PingRes = ping("go");
    view {
      <section>
        {#if has_value(res.error)}
          <p class="err">ERR</p>
        {:else}
          {#if has_value(res.data)}
            <p class="ok">OK</p>
          {:else}
            <p class="loading">LOAD</p>
          {/if}
        {/if}
      </section>
    }
  }
}
"#;
    let origin = "https://remedy.example.test";
    let cred_plan = json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "remedy-api",
        "destination": origin,
        "transport": {
            "origin": origin,
            "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"ping"}],
            "query": {},
            "method": "GET",
            "headers": {},
            "credential_headers": { "authorization": 64 },
            "credentials": "omit",
            "request_bytes": 256,
            "response_bytes": 4096,
            "deadline_ms": 5000,
            "evaluator": {
                "schema_version": 1,
                "rules": [{
                    "status": 200,
                    "body_sha256": null,
                    "headers": {},
                    "verdict": "applied",
                    "completion": { "tag": "ok", "variant": null }
                }]
            }
        }
    });
    let (trusted_cred_bundle, _) = compile_neutral_ssr_bundle(
        cred_source,
        "main",
        "remedy.trusted",
        Trust::TrustedHost,
        json!({ "PingRes": { "ok": "bool" } }),
        json!({}),
        json!({ "PingRes": { "kind": "record", "fields": { "ok": { "kind": "bool" } } } }),
        &[NeutralOpSpec {
            name: "ping",
            kind: "query",
            input_schema: json!({"kind":"text"}),
            output_schema: json!({"kind":"named","name":"PingRes"}),
            lang_in: json!("text"),
            lang_out: json!({"record":"PingRes"}),
            origin: Some(origin),
            transport_plan: Some(cred_plan.clone()),
        }],
        None,
        Vec::new(),
        None,
    );
    let mut direct_cred_bundle = trusted_cred_bundle.clone();
    direct_cred_bundle.manifest.capabilities.approved[0].trust = "direct_broker".to_owned();

    // ------------------------------------------------------------------------
    // 1. P1 #1: SsrTrustedContext & AsyncSsrTrustedContext expose only
    //    SsrCredentialModeKind (never a live provider handle).
    // ------------------------------------------------------------------------
    {
        let sync_kind = Arc::new(Mutex::new(None));
        let sk = Arc::clone(&sync_kind);
        let provider = Arc::new(ClosureCredentialProvider::new(|_| {
            Ok(SsrCredentialMap::new().with_header("authorization", "Bearer tok"))
        }));
        let caps = SsrCapabilityRegistry::new().register_trusted_fn("remedy.trusted", move |ctx| {
            *sk.lock().unwrap() = Some(ctx.credential_mode);
            let resp = ctx
                .fetcher
                .fetch(SsrMediatedFetchRequest::get("/api/ping"))
                .expect("mediated fetch succeeds");
            SsrQueryOutcome::OkJson(String::from_utf8(resp.body).unwrap())
        });
        let mut a = InProcessActorEngine::new();
        let mut b = InProcessBrokerEngine::new();
        let mut out = Vec::new();
        let rep = stream_page(
            &trusted_cred_bundle,
            &SsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_capabilities(caps)
                .with_credential_provider(Arc::clone(&provider) as _),
            &mut a,
            &mut b,
            Arc::new(ClosureHttpSsrTransport::new(|req| {
                assert_eq!(
                    req.headers.get("authorization").map(String::as_str),
                    Some("Bearer tok")
                );
                SsrHttpOutcome::Response(SsrHttpResponse {
                    status: 200,
                    headers: Vec::new(),
                    body: br#"{"ok":true}"#.to_vec(),
                })
            })),
            &mut out,
        )
        .unwrap();
        assert_eq!(rep.queries_completed, 1);
        assert_eq!(
            *sync_kind.lock().unwrap(),
            Some(SsrCredentialModeKind::HttpHeaders)
        );

        struct AsyncKindProbe {
            seen: Arc<Mutex<Option<SsrCredentialModeKind>>>,
        }
        impl AsyncSsrTrustedCapability for AsyncKindProbe {
            fn invoke_async(
                &self,
                ctx: AsyncSsrTrustedContext,
            ) -> Pin<Box<dyn Future<Output = SsrQueryOutcome> + Send>> {
                let seen = Arc::clone(&self.seen);
                Box::pin(async move {
                    *seen.lock().unwrap() = Some(ctx.credential_mode);
                    let resp = ctx
                        .fetcher
                        .fetch_async(SsrMediatedFetchRequest::get("/api/ping"))
                        .await
                        .expect("async mediated fetch succeeds");
                    SsrQueryOutcome::OkJson(String::from_utf8(resp.body).unwrap())
                })
            }
        }
        let async_kind = Arc::new(Mutex::new(None));
        let async_caps = AsyncSsrCapabilityRegistry::new().register_trusted(
            "remedy.trusted",
            AsyncKindProbe {
                seen: Arc::clone(&async_kind),
            },
        );
        let async_provider: Arc<dyn AsyncSsrCredentialProvider> =
            Arc::new(SyncCredentialProviderAdapter::new(provider));
        let async_transport = Arc::new(SyncTransportAdapter::new(Arc::new(
            ClosureHttpSsrTransport::new(|_| {
                SsrHttpOutcome::Response(SsrHttpResponse {
                    status: 200,
                    headers: Vec::new(),
                    body: br#"{"ok":true}"#.to_vec(),
                })
            }),
        )));
        let mut async_out = VecAsyncOutput::new();
        let async_rep = block_on_std(stream_page_async(
            &trusted_cred_bundle,
            &AsyncSsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_async_capabilities(async_caps)
                .with_async_credential_provider(async_provider),
            async_transport,
            &mut async_out,
        ))
        .unwrap();
        assert_eq!(async_rep.queries_completed, 1);
        assert_eq!(
            *async_kind.lock().unwrap(),
            Some(SsrCredentialModeKind::HttpHeaders)
        );
    }

    // ------------------------------------------------------------------------
    // 2. P1 #2: finalize_trusted_host_outcome enforces sticky auth_required
    //    and broker_denied even when handler returns Defer or OkJson!
    // ------------------------------------------------------------------------
    for swallow_with_defer in [true, false] {
        // 2a. AuthRequired cannot be swallowed by Defer or OkJson.
        let missing_provider = Arc::new(ClosureCredentialProvider::new(|_| {
            Ok(SsrCredentialMap::new())
        }));
        let caps_auth =
            SsrCapabilityRegistry::new().register_trusted_fn("remedy.trusted", move |ctx| {
                let err = ctx
                    .fetcher
                    .fetch(SsrMediatedFetchRequest::get("/api/ping"))
                    .unwrap_err();
                assert!(matches!(err, SsrMediatedFetchError::AuthRequired(_)));
                if swallow_with_defer {
                    SsrQueryOutcome::Defer
                } else {
                    SsrQueryOutcome::OkJson(r#"{"ok":true}"#.to_owned())
                }
            });
        let mut a = InProcessActorEngine::new();
        let mut b = InProcessBrokerEngine::new();
        let mut out = Vec::new();
        let rep = stream_page(
            &trusted_cred_bundle,
            &SsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_capabilities(caps_auth)
                .with_credential_provider(missing_provider),
            &mut a,
            &mut b,
            Arc::new(ClosureHttpSsrTransport::new(|_| panic!("must not fetch"))),
            &mut out,
        )
        .unwrap();
        assert_eq!(rep.queries_deferred, 0);
        let replays = extract_replay_entries(&String::from_utf8(out).unwrap());
        assert_eq!(replays.len(), 1);
        assert_eq!(replays[0]["kind"], "error");
        assert_eq!(replays[0]["code"], "auth_required");

        // 2b. Broker denial cannot be swallowed by Defer or OkJson.
        let ok_provider = Arc::new(ClosureCredentialProvider::new(|_| {
            Ok(SsrCredentialMap::new().with_header("authorization", "Bearer ok"))
        }));
        let caps_denied =
            SsrCapabilityRegistry::new().register_trusted_fn("remedy.trusted", move |ctx| {
                let err = ctx
                    .fetcher
                    .fetch(SsrMediatedFetchRequest::get(
                        "https://evil.example/api/ping",
                    ))
                    .unwrap_err();
                assert!(matches!(err, SsrMediatedFetchError::Denied(_)));
                if swallow_with_defer {
                    SsrQueryOutcome::Defer
                } else {
                    SsrQueryOutcome::OkJson(r#"{"ok":true}"#.to_owned())
                }
            });
        let mut a2 = InProcessActorEngine::new();
        let mut b2 = InProcessBrokerEngine::new();
        let mut out2 = Vec::new();
        let rep2 = stream_page(
            &trusted_cred_bundle,
            &SsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_capabilities(caps_denied)
                .with_credential_provider(ok_provider),
            &mut a2,
            &mut b2,
            Arc::new(ClosureHttpSsrTransport::new(|_| panic!("must not fetch"))),
            &mut out2,
        )
        .unwrap();
        assert_eq!(rep2.queries_deferred, 0);
        let replays2 = extract_replay_entries(&String::from_utf8(out2).unwrap());
        assert_eq!(replays2.len(), 1);
        assert_eq!(replays2[0]["kind"], "error");
        assert_eq!(replays2[0]["code"], "denied");
    }

    // ------------------------------------------------------------------------
    // 3. P1 #3: queries_denied paths deliver "denied" error AND emit error
    //    ReplayEntry in both sync and async SSR (while deferred emits 0 replay).
    // ------------------------------------------------------------------------
    {
        // 3a. confined_adapter -> denied error replay in sync AND async!
        let mut ca_bundle = direct_cred_bundle.clone();
        ca_bundle.manifest.capabilities.approved[0].trust = "confined_adapter".to_owned();
        let mut a = InProcessActorEngine::new();
        let mut b = InProcessBrokerEngine::new();
        let mut sync_out = Vec::new();
        let sync_rep = stream_page(
            &ca_bundle,
            &SsrRequest::new("/", "").with_deadline_ms(1_500),
            &mut a,
            &mut b,
            Arc::new(ClosureHttpSsrTransport::new(|_| panic!("must not fetch"))),
            &mut sync_out,
        )
        .unwrap();
        assert_eq!(sync_rep.queries_denied, 1);
        assert_eq!(sync_rep.replay_entries_emitted, 1);
        let sync_html = String::from_utf8(sync_out).unwrap();
        assert!(sync_html.contains("<p class=\"err\">ERR</p>"));
        let sync_replays = extract_replay_entries(&sync_html);
        assert_eq!(sync_replays.len(), 1);
        assert_eq!(sync_replays[0]["kind"], "error");
        assert_eq!(sync_replays[0]["code"], "denied");

        let mut async_out = VecAsyncOutput::new();
        let async_rep = block_on_std(stream_page_async(
            &ca_bundle,
            &AsyncSsrRequest::new("/", "").with_deadline_ms(1_500),
            Arc::new(SyncTransportAdapter::new(Arc::new(
                ClosureHttpSsrTransport::new(|_| panic!("must not fetch")),
            ))),
            &mut async_out,
        ))
        .unwrap();
        assert_eq!(async_rep.queries_denied, 1);
        assert_eq!(async_rep.replay_entries_emitted, 1);
        let async_html = async_out.into_string().unwrap();
        assert!(async_html.contains("<p class=\"err\">ERR</p>"));
        let async_replays = extract_replay_entries(&async_html);
        assert_eq!(async_replays.len(), 1);
        assert_eq!(async_replays[0]["kind"], "error");
        assert_eq!(async_replays[0]["code"], "denied");

        // 3b. Missing actor grant -> denied error replay in sync AND async!
        let mut no_grant_bundle = direct_cred_bundle.clone();
        no_grant_bundle.manifest.actor_grants.clear();
        let mut a = InProcessActorEngine::new();
        let mut b = InProcessBrokerEngine::new();
        let mut ng_out = Vec::new();
        let ng_rep = stream_page(
            &no_grant_bundle,
            &SsrRequest::new("/", "").with_deadline_ms(1_500),
            &mut a,
            &mut b,
            Arc::new(ClosureHttpSsrTransport::new(|_| panic!("must not fetch"))),
            &mut ng_out,
        )
        .unwrap();
        assert_eq!(ng_rep.queries_denied, 1);
        let ng_replays = extract_replay_entries(&String::from_utf8(ng_out).unwrap());
        assert_eq!(ng_replays.len(), 1);
        assert_eq!(ng_replays[0]["kind"], "error");
        assert_eq!(ng_replays[0]["code"], "denied");

        // 3c. Unregistered trusted_host (deferred, NOT denied) MUST still emit 0 replay!
        let mut a = InProcessActorEngine::new();
        let mut b = InProcessBrokerEngine::new();
        let mut def_out = Vec::new();
        let def_rep = stream_page(
            &trusted_cred_bundle,
            &SsrRequest::new("/", "").with_deadline_ms(1_500),
            &mut a,
            &mut b,
            Arc::new(ClosureHttpSsrTransport::new(|_| panic!("must not fetch"))),
            &mut def_out,
        )
        .unwrap();
        assert_eq!(def_rep.queries_deferred, 1);
        assert_eq!(def_rep.queries_denied, 0);
        assert_eq!(def_rep.replay_entries_emitted, 0);
        assert!(extract_replay_entries(&String::from_utf8(def_out).unwrap()).is_empty());
    }

    // ------------------------------------------------------------------------
    // 4. P1 #4: Pre-flight credential route validation rejects tampered routes
    //    BEFORE calling provider.acquire / acquire_async AND in InProcessAuthorized!
    // ------------------------------------------------------------------------
    {
        let mut bad_dest = direct_cred_bundle.clone();
        bad_dest.manifest.routes[0].destination = Some("https://wrong.example.test".to_owned());
        let acquire_calls = Arc::new(AtomicUsize::new(0));
        let ac = Arc::clone(&acquire_calls);
        let spy_provider = Arc::new(ClosureCredentialProvider::new(move |_| {
            ac.fetch_add(1, Ordering::SeqCst);
            Ok(SsrCredentialMap::new().with_header("authorization", "Bearer secret"))
        }));
        let mut a = InProcessActorEngine::new();
        let mut b = InProcessBrokerEngine::new();
        let mut out = Vec::new();
        let _ = stream_page(
            &bad_dest,
            &SsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_credential_provider(Arc::clone(&spy_provider) as _),
            &mut a,
            &mut b,
            Arc::new(ClosureHttpSsrTransport::new(|_| panic!("must not fetch"))),
            &mut out,
        )
        .unwrap();
        assert_eq!(
            acquire_calls.load(Ordering::SeqCst),
            0,
            "provider.acquire must NEVER be called when pre-flight route validation fails"
        );
        let replays = extract_replay_entries(&String::from_utf8(out).unwrap());
        assert_eq!(replays[0]["code"], "denied");

        // Also check InProcessAuthorized rejects tampered destination/plan_digest!
        let mut bad_inproc = trusted_cred_bundle.clone();
        bad_inproc.manifest.routes[0].plan_digest = None;
        let caps = SsrCapabilityRegistry::new().register_trusted_fn("remedy.trusted", |ctx| {
            let err = ctx
                .fetcher
                .fetch(SsrMediatedFetchRequest::get("/api/ping"))
                .unwrap_err();
            assert!(matches!(err, SsrMediatedFetchError::Denied(_)));
            SsrQueryOutcome::Defer
        });
        let mut a2 = InProcessActorEngine::new();
        let mut b2 = InProcessBrokerEngine::new();
        let mut out2 = Vec::new();
        let _ = stream_page(
            &bad_inproc,
            &SsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_capabilities(caps)
                .with_in_process_authorized(),
            &mut a2,
            &mut b2,
            Arc::new(ClosureHttpSsrTransport::new(|_| panic!("must not fetch"))),
            &mut out2,
        )
        .unwrap();
        let replays2 = extract_replay_entries(&String::from_utf8(out2).unwrap());
        assert_eq!(replays2[0]["code"], "denied");
    }

    // ------------------------------------------------------------------------
    // 5. P2 #1: Percent-encoding tightening (%25, %3f, %23, %20, %00, %7f)
    // ------------------------------------------------------------------------
    {
        let bundle = compile_catalog_bundle();
        for bad in [
            "/app%252e/",
            "/app%3fq=1/",
            "/app%23frag/",
            "/app%20space/",
            "/app%00nul/",
            "/app%7fdel/",
        ] {
            let mut a = InProcessActorEngine::new();
            let mut b = InProcessBrokerEngine::new();
            let mut out = Vec::new();
            assert!(
                stream_page(
                    &bundle,
                    &SsrRequest::new("/", "").with_application_base(bad),
                    &mut a,
                    &mut b,
                    Arc::new(ClosureSsrTransport::new(|_| SsrQueryOutcome::Defer)),
                    &mut out,
                )
                .is_err(),
                "application_base={bad:?} must be rejected"
            );
            assert!(
                stream_page(
                    &bundle,
                    &SsrRequest::new("/", "").with_asset_base(bad),
                    &mut InProcessActorEngine::new(),
                    &mut InProcessBrokerEngine::new(),
                    Arc::new(ClosureSsrTransport::new(|_| SsrQueryOutcome::Defer)),
                    &mut Vec::new(),
                )
                .is_err(),
                "asset_base={bad:?} must be rejected"
            );
            let bad_file = format!("{bad}boot.mjs");
            assert!(
                stream_page(
                    &bundle,
                    &SsrRequest::new("/", "").with_bootstrap_module(&bad_file),
                    &mut InProcessActorEngine::new(),
                    &mut InProcessBrokerEngine::new(),
                    Arc::new(ClosureSsrTransport::new(|_| SsrQueryOutcome::Defer)),
                    &mut Vec::new(),
                )
                .is_err(),
                "bootstrap_module={bad_file:?} must be rejected"
            );
            assert!(
                stream_page(
                    &bundle,
                    &SsrRequest::new("/", "").with_stylesheet(&bad_file),
                    &mut InProcessActorEngine::new(),
                    &mut InProcessBrokerEngine::new(),
                    Arc::new(ClosureSsrTransport::new(|_| SsrQueryOutcome::Defer)),
                    &mut Vec::new(),
                )
                .is_err(),
                "stylesheet={bad_file:?} must be rejected"
            );
        }
    }

    // ------------------------------------------------------------------------
    // 6. P2 #3: history_watch rejects OP_VIEW (op_kind == 3) in sync, async,
    //    and prerender_route!
    // ------------------------------------------------------------------------
    {
        let mut hw_bundle = compile_catalog_bundle();
        hw_bundle.manifest.actor_host_ops = vec![vec!["watch_route".to_owned()]];
        hw_bundle.manifest.host_ops.insert(
            "watch_route".to_owned(),
            HostOpConfig {
                adapter: "history_watch".to_owned(),
                kind: "stream".to_owned(),
                configuration: Some(json!({ "routes": [], "fallback": "Home" })),
            },
        );
        struct HistoryViewActor {
            errors_received: Arc<AtomicUsize>,
        }
        impl ActorEngine for HistoryViewActor {
            fn capabilities_flags(&self) -> u32 {
                CAP_SSR_HTML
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
                            html: "<p>hw</p>".to_owned(),
                        }],
                        &[EffectIntent::Fetch {
                            effect_id: 77,
                            actor_idx: 0,
                            op_kind: actor_wasm_runtime::ir_bin::OP_VIEW,
                            operation: "watch_route".to_owned(),
                            body_json: "{}".to_owned(),
                        }],
                        TelemetryStats::default(),
                    ),
                )
            }
            fn deliver_response(&mut self, _: &[u8]) -> (i32, Vec<u8>) {
                panic!("history_watch OP_VIEW must NEVER receive deliver_response");
            }
            fn deliver_tagged_response(&mut self, _: &[u8]) -> (i32, Vec<u8>) {
                (0, encode_ssr_frame(&[], &[], TelemetryStats::default()))
            }
            fn deliver_error(&mut self, _: &[u8]) -> (i32, Vec<u8>) {
                self.errors_received.fetch_add(1, Ordering::SeqCst);
                (0, encode_ssr_frame(&[], &[], TelemetryStats::default()))
            }
            fn cancel_effect(&mut self, _: u32) -> (i32, Vec<u8>) {
                (0, Vec::new())
            }
            fn dispose(&mut self) -> (i32, Vec<u8>) {
                (0, Vec::new())
            }
        }
        let errs_sync = Arc::new(AtomicUsize::new(0));
        let mut actor = HistoryViewActor {
            errors_received: Arc::clone(&errs_sync),
        };
        let mut broker = InProcessBrokerEngine::new();
        let mut out = Vec::new();
        let rep = stream_page(
            &hw_bundle,
            &SsrRequest::new("/", ""),
            &mut actor,
            &mut broker,
            Arc::new(ClosureSsrTransport::new(|_| SsrQueryOutcome::Defer)),
            &mut out,
        )
        .unwrap();
        assert_eq!(rep.queries_denied, 1);
        assert_eq!(rep.host_ops_fulfilled, 0);
        assert_eq!(errs_sync.load(Ordering::SeqCst), 1);
        let replays = extract_replay_entries(&String::from_utf8(out).unwrap());
        assert_eq!(replays.len(), 1);
        assert_eq!(replays[0]["kind"], "error");
        assert_eq!(replays[0]["code"], "denied");

        let errs_async = Arc::new(AtomicUsize::new(0));
        let prep = PreparedBundle::from_bundle(hw_bundle).unwrap();
        let mut async_out = VecAsyncOutput::new();
        let async_rep = block_on_std(stream_page_async_with_engines(
            &prep,
            &AsyncSsrRequest::new("/", ""),
            HistoryViewActor {
                errors_received: Arc::clone(&errs_async),
            },
            InProcessBrokerEngine::new(),
            Arc::new(SyncTransportAdapter::new(Arc::new(
                ClosureSsrTransport::new(|_| SsrQueryOutcome::Defer),
            ))),
            &mut async_out,
        ))
        .unwrap();
        assert_eq!(async_rep.queries_denied, 1);
        assert_eq!(async_rep.host_ops_fulfilled, 0);
        assert_eq!(errs_async.load(Ordering::SeqCst), 1);
        let async_replays = extract_replay_entries(&async_out.into_string().unwrap());
        assert_eq!(async_replays[0]["code"], "denied");
    }

    // ------------------------------------------------------------------------
    // 7. P2 #5: Non-neutral route with request_bytes == 0 rejects credentials
    //    with "budget" (not treated as unbounded).
    // ------------------------------------------------------------------------
    {
        let mut non_neutral_zero = direct_cred_bundle.clone();
        non_neutral_zero.manifest.routes[0].transport = Some("wire".to_owned());
        non_neutral_zero.manifest.routes[0].request_bytes = 0;
        let provider = Arc::new(ClosureCredentialProvider::new(|_| {
            Ok(SsrCredentialMap::new().with_header("authorization", "Bearer tok"))
        }));
        let mut a = InProcessActorEngine::new();
        let mut b = InProcessBrokerEngine::new();
        let mut out = Vec::new();
        let _ = stream_page(
            &non_neutral_zero,
            &SsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_credential_provider(provider),
            &mut a,
            &mut b,
            Arc::new(ClosureHttpSsrTransport::new(|_| panic!("must not fetch"))),
            &mut out,
        )
        .unwrap();
        let replays = extract_replay_entries(&String::from_utf8(out).unwrap());
        assert_eq!(replays[0]["kind"], "error");
        assert_eq!(replays[0]["code"], "budget");
    }

    // ------------------------------------------------------------------------
    // 8. P2 #7: "session_expired" is preserved in is_closed_failure_code!
    // ------------------------------------------------------------------------
    {
        let mut no_eval_bundle = trusted_cred_bundle.clone();
        no_eval_bundle.manifest.routes[0].neutral_responses.clear();
        no_eval_bundle.manifest.routes[0].credential_headers.clear();
        let caps = SsrCapabilityRegistry::new().register_trusted_fn("remedy.trusted", |_| {
            SsrQueryOutcome::Error {
                code: "session_expired".to_owned(),
                message: "session rotated".to_owned(),
            }
        });
        let mut a = InProcessActorEngine::new();
        let mut b = InProcessBrokerEngine::new();
        let mut out = Vec::new();
        let _ = stream_page(
            &no_eval_bundle,
            &SsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_capabilities(caps),
            &mut a,
            &mut b,
            Arc::new(ClosureHttpSsrTransport::new(|_| SsrHttpOutcome::Defer)),
            &mut out,
        )
        .unwrap();
        let replays = extract_replay_entries(&String::from_utf8(out).unwrap());
        assert_eq!(replays.len(), 1);
        assert_eq!(replays[0]["kind"], "error");
        assert_eq!(replays[0]["code"], "session_expired");
    }

    // ------------------------------------------------------------------------
    // 9. P2 #8: Post-credential deadline recalculation prevents transport
    //    execution after slow credential acquisition exhausts deadline!
    // ------------------------------------------------------------------------
    {
        let slow_provider = Arc::new(ClosureCredentialProvider::new(|_| {
            thread::sleep(Duration::from_millis(80));
            Ok(SsrCredentialMap::new().with_header("authorization", "Bearer late"))
        }));
        let transport_hits = Arc::new(AtomicUsize::new(0));
        let th = Arc::clone(&transport_hits);
        let mut a = InProcessActorEngine::new();
        let mut b = InProcessBrokerEngine::new();
        let mut out = Vec::new();
        let rep = stream_page(
            &direct_cred_bundle,
            &SsrRequest::new("/", "")
                .with_deadline_ms(30)
                .with_credential_provider(slow_provider),
            &mut a,
            &mut b,
            Arc::new(ClosureHttpSsrTransport::new(move |_| {
                th.fetch_add(1, Ordering::SeqCst);
                SsrHttpOutcome::Response(SsrHttpResponse {
                    status: 200,
                    headers: Vec::new(),
                    body: br#"{"ok":true}"#.to_vec(),
                })
            })),
            &mut out,
        )
        .unwrap();
        assert_eq!(
            transport_hits.load(Ordering::SeqCst),
            0,
            "transport must NOT be invoked after credential provider exhausts deadline"
        );
        assert_eq!(rep.queries_timed_out, 1);
    }

    // ------------------------------------------------------------------------
    // 10. P2 #9: max_ssr_replay_bytes measures exact HTML-escaped serialized
    //     ReplayEntry length AND applies to SsrQueryOutcome::Error!
    // ------------------------------------------------------------------------
    {
        let catalog = compile_catalog_bundle();
        // Raw JSON payload with `<` characters expands 6x under HTML script escaping (`\u003c`).
        let tricky_payload = json!({
            "items": [{ "id": "1", "name": "<".repeat(25) }]
        })
        .to_string();
        assert!(tricky_payload.len() < 120);
        // Limit is larger than raw payload (120) but smaller than serialized+escaped ReplayEntry (~300+ B).
        let replay_limit = 160usize;
        let payload_c = tricky_payload.clone();
        let mut a = InProcessActorEngine::new();
        let mut b = InProcessBrokerEngine::new();
        let mut out = Vec::new();
        let rep = stream_page(
            &catalog,
            &SsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_resource_admission(
                    SsrResourceAdmission::new().with_max_ssr_replay_bytes(replay_limit),
                ),
            &mut a,
            &mut b,
            Arc::new(ClosureSsrTransport::new(move |_| {
                SsrQueryOutcome::OkJson(payload_c.clone())
            })),
            &mut out,
        )
        .unwrap();
        assert_eq!(rep.queries_deferred, 1);
        assert_eq!(rep.replay_entries_emitted, 0);
        assert!(extract_replay_entries(&String::from_utf8(out).unwrap()).is_empty());

        // Error outcome with large message exceeding max_ssr_replay_bytes must ALSO defer cleanly!
        let mut a2 = InProcessActorEngine::new();
        let mut b2 = InProcessBrokerEngine::new();
        let mut out2 = Vec::new();
        let rep2 = stream_page(
            &catalog,
            &SsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_resource_admission(
                    SsrResourceAdmission::new().with_max_ssr_replay_bytes(120),
                ),
            &mut a2,
            &mut b2,
            Arc::new(ClosureSsrTransport::new(|_| SsrQueryOutcome::Error {
                code: "unavailable".to_owned(),
                message: "E".repeat(400),
            })),
            &mut out2,
        )
        .unwrap();
        assert_eq!(rep2.queries_deferred, 1);
        assert_eq!(rep2.replay_entries_emitted, 0);
        assert!(extract_replay_entries(&String::from_utf8(out2).unwrap()).is_empty());

        // Async Error outcome parity:
        let mut async_out = VecAsyncOutput::new();
        let async_rep = block_on_std(stream_page_async(
            &catalog,
            &AsyncSsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_resource_admission(
                    SsrResourceAdmission::new().with_max_ssr_replay_bytes(120),
                ),
            Arc::new(SyncTransportAdapter::new(Arc::new(
                ClosureSsrTransport::new(|_| SsrQueryOutcome::Error {
                    code: "unavailable".to_owned(),
                    message: "E".repeat(400),
                }),
            ))),
            &mut async_out,
        ))
        .unwrap();
        assert_eq!(async_rep.queries_deferred, 1);
        assert_eq!(async_rep.replay_entries_emitted, 0);
    }

    // ------------------------------------------------------------------------
    // 11. P2 #10: Shared SsrCancellationToken retains ZERO wakers after
    //     stream_page_async completes!
    // ------------------------------------------------------------------------
    {
        let catalog = compile_catalog_bundle();
        let shared_token = SsrCancellationToken::new();
        let mut async_out = VecAsyncOutput::new();
        let rep = block_on_std(stream_page_async(
            &catalog,
            &AsyncSsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_cancellation(shared_token.clone()),
            Arc::new(SyncTransportAdapter::new(Arc::new(
                ClosureSsrTransport::new(|_| {
                    SsrQueryOutcome::OkJson(json!({ "items": [] }).to_string())
                }),
            ))),
            &mut async_out,
        ))
        .unwrap();
        assert_eq!(rep.queries_completed, 1);
        assert_eq!(
            shared_token.registered_waker_count(),
            0,
            "completed async render must unregister its cancellation waker"
        );
    }

    // ------------------------------------------------------------------------
    // 12. P2 #2 + P3: Literal old sentinel string in actor text is NEVER
    //     stripped; stylesheet-only origin widens ONLY style-src; cross-origin
    //     asset_base does NOT serve statics under application_base; set-cookie
    //     is filtered before on_response_with_headers; sync execute_http
    //     "cancelled" maps cleanly without fabricating "unavailable".
    // ------------------------------------------------------------------------
    {
        // 12a. Literal sentinel string is preserved verbatim in HTML!
        let catalog = compile_catalog_bundle();
        let literal = "https://wodget-ssr-asset-base.invalid/keep-me";
        let lit_payload = json!({
            "items": [{ "id": "1", "name": literal }]
        })
        .to_string();
        let mut a = InProcessActorEngine::new();
        let mut b = InProcessBrokerEngine::new();
        let mut out = Vec::new();
        let _ = stream_page(
            &catalog,
            &SsrRequest::new("/", "").with_deadline_ms(1_500),
            &mut a,
            &mut b,
            Arc::new(ClosureSsrTransport::new(move |_| {
                SsrQueryOutcome::OkJson(lit_payload.clone())
            })),
            &mut out,
        )
        .unwrap();
        assert!(
            String::from_utf8(out).unwrap().contains(literal),
            "literal text must NEVER be corrupted by a sentinel replacement"
        );

        // 12b. Stylesheet-only origin widens ONLY style-src (not script-src/img-src)!
        let mut style_bundle = with_dummy_http_runtimes(compile_catalog_bundle());
        style_bundle
            .manifest
            .origins
            .insert("https://styles.example.test".to_owned(), 2);
        let style_opts = SsrPageOptions::new()
            .with_application_base("/portal/")
            .with_stylesheet("https://styles.example.test/theme.css");
        let mut a = InProcessActorEngine::new();
        let mut b = InProcessBrokerEngine::new();
        let mut html = Vec::new();
        let _ = stream_page(
            &style_bundle,
            &SsrRequest::new("/portal/", "").with_page_options(style_opts),
            &mut a,
            &mut b,
            Arc::new(ClosureSsrTransport::new(|_| SsrQueryOutcome::Defer)),
            &mut html,
        )
        .unwrap();
        let html_str = String::from_utf8(html).unwrap();
        assert!(
            html_str.contains("style-src &#39;self&#39; https://styles.example.test;"),
            "stylesheet-only origin must widen style-src: {html_str}"
        );
        assert!(
            html_str.contains("script-src &#39;self&#39; &#39;wasm-unsafe-eval&#39;;"),
            "stylesheet-only origin must NOT widen script-src: {html_str}"
        );
        assert!(
            html_str.contains("img-src &#39;self&#39;;"),
            "stylesheet-only origin must NOT widen img-src: {html_str}"
        );

        let mut style_http_resp = Vec::new();
        let style_req = "GET /portal/ HTTP/1.1\r\nHost: 127.0.0.1:8080\r\n\r\n";
        handle_http_bytes(
            Arc::new(style_bundle),
            8080,
            SsrServerOptions::static_only(1_500).with_page_options(
                SsrPageOptions::new()
                    .with_application_base("/portal/")
                    .with_stylesheet("https://styles.example.test/theme.css"),
            ),
            &mut Cursor::new(style_req.as_bytes()),
            &mut style_http_resp,
        )
        .unwrap();
        let style_http_str = String::from_utf8(style_http_resp).unwrap();
        assert!(
            style_http_str.contains("style-src 'self' https://styles.example.test;"),
            "HTTP CSP header must widen style-src: {style_http_str}"
        );
        assert!(
            style_http_str.contains("script-src 'self' 'wasm-unsafe-eval';"),
            "HTTP CSP header must NOT widen script-src for stylesheet-only origin: {style_http_str}"
        );

        // 12c. Cross-origin asset_base must NOT silently serve static bundle files under application_base!
        let mut cdn_bundle = with_dummy_http_runtimes(compile_catalog_bundle());
        cdn_bundle
            .manifest
            .origins
            .insert("https://cdn.example.test".to_owned(), 2);
        let cdn_opts = SsrPageOptions::new()
            .with_application_base("/portal/")
            .with_asset_base("https://cdn.example.test/rev-1/");
        let mut resp = Vec::new();
        let req_static = "GET /portal/app.css HTTP/1.1\r\nHost: 127.0.0.1:8080\r\n\r\n";
        handle_http_bytes(
            Arc::new(cdn_bundle),
            8080,
            SsrServerOptions::static_only(1_500).with_page_options(cdn_opts),
            &mut Cursor::new(req_static.as_bytes()),
            &mut resp,
        )
        .unwrap();
        let resp_str = String::from_utf8(resp).unwrap();
        assert!(
            resp_str.starts_with("HTTP/1.1 404 Not Found\r\n"),
            "cross-origin asset_base must NOT serve bundle statics under application_base: {resp_str}"
        );

        // 12d. set-cookie is filtered before WasmCapabilityInstance::on_response_with_headers!
        let saw_headers = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
        struct HeaderSpyInst {
            saw: Arc<Mutex<Vec<(String, String)>>>,
            out: Vec<u8>,
        }
        impl WasmCapabilityInstance for HeaderSpyInst {
            fn abi_version(&mut self) -> u32 {
                1
            }
            fn init_plan(&mut self, _: &[u8]) -> i32 {
                0
            }
            fn start(&mut self, _: u32, _: &[u8]) -> i32 {
                self.out = br#"{"origin_id":2,"origin":"https://remedy.example.test","method":0,"credentials":0,"path_segments":["api","ping"],"query_pairs":[],"header_pairs":[],"has_body":false,"body_bytes":[]}"#.to_vec();
                1
            }
            fn on_response(&mut self, _: u32, _: &[u8]) -> i32 {
                self.out = br#"{"ok":true}"#.to_vec();
                2
            }
            fn on_response_with_headers(
                &mut self,
                _: u32,
                headers: &[(String, String)],
                _: &[u8],
            ) -> i32 {
                *self.saw.lock().unwrap() = headers.to_vec();
                self.out = br#"{"ok":true}"#.to_vec();
                2
            }
            fn output(&self) -> &[u8] {
                &self.out
            }
            fn dispose(&mut self) -> i32 {
                0
            }
        }
        struct HeaderSpyFactory {
            digest: String,
            saw: Arc<Mutex<Vec<(String, String)>>>,
        }
        impl WasmCapabilityFactory for HeaderSpyFactory {
            fn source_digest(&self) -> Option<&str> {
                Some(&self.digest)
            }
            fn allowed_imports(&self) -> Option<&[String]> {
                Some(&[])
            }
            fn plan_json(&self) -> &[u8] {
                b""
            }
            fn op_id_for(&self, _: &str) -> Option<u32> {
                Some(0)
            }
            fn instantiate(&self) -> Result<Box<dyn WasmCapabilityInstance>, String> {
                Ok(Box::new(HeaderSpyInst {
                    saw: Arc::clone(&self.saw),
                    out: Vec::new(),
                }))
            }
        }
        let dummy_digest = sha256_hex(b"header-spy-wasm");
        let mut wasm_bundle = direct_cred_bundle.clone();
        wasm_bundle.manifest.routes[0].credential_headers.clear();
        wasm_bundle.manifest.capabilities.approved[0].trust = "confined_wasm".to_owned();
        wasm_bundle.manifest.capabilities.approved[0].source_digest = Some(dummy_digest.clone());
        wasm_bundle.manifest.capabilities.approved[0]
            .allowed_imports
            .clear();
        let reg = SsrCapabilityRegistry::new().register_wasm(
            "remedy.trusted",
            HeaderSpyFactory {
                digest: dummy_digest,
                saw: Arc::clone(&saw_headers),
            },
        );
        let mut a = InProcessActorEngine::new();
        let mut b = InProcessBrokerEngine::new();
        let mut out = Vec::new();
        let rep = stream_page(
            &wasm_bundle,
            &SsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_capabilities(reg),
            &mut a,
            &mut b,
            Arc::new(ClosureHttpSsrTransport::new(|_| {
                SsrHttpOutcome::Response(SsrHttpResponse {
                    status: 200,
                    headers: vec![
                        ("Set-Cookie".to_owned(), "sid=secret-cookie".to_owned()),
                        ("X-Trace".to_owned(), "ok".to_owned()),
                    ],
                    body: br#"{"ok":true}"#.to_vec(),
                })
            })),
            &mut out,
        )
        .unwrap();
        assert_eq!(rep.queries_completed, 1);
        let seen = saw_headers.lock().unwrap().clone();
        assert!(
            !seen
                .iter()
                .any(|(k, _)| k.eq_ignore_ascii_case("set-cookie")),
            "Set-Cookie must be stripped before on_response_with_headers: {seen:?}"
        );
        assert!(seen.iter().any(|(k, v)| k == "X-Trace" && v == "ok"));

        // 12e. Sync execute_http returning code=="cancelled" maps cleanly without
        //      synthesizing an "unavailable" error replay!
        let mut cancel_bundle = trusted_cred_bundle.clone();
        cancel_bundle.manifest.routes[0].credential_headers.clear();
        let caps = SsrCapabilityRegistry::new().register_trusted_fn("remedy.trusted", |ctx| {
            let err = ctx
                .fetcher
                .fetch(SsrMediatedFetchRequest::get("/api/ping"))
                .unwrap_err();
            assert_eq!(err, SsrMediatedFetchError::Cancelled);
            SsrQueryOutcome::Error {
                code: "cancelled".to_owned(),
                message: "cancelled".to_owned(),
            }
        });
        let mut a = InProcessActorEngine::new();
        let mut b = InProcessBrokerEngine::new();
        let mut out = Vec::new();
        let rep = stream_page(
            &cancel_bundle,
            &SsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_capabilities(caps),
            &mut a,
            &mut b,
            Arc::new(ClosureHttpSsrTransport::new(|_| SsrHttpOutcome::Error {
                code: "cancelled".to_owned(),
                message: "aborted".to_owned(),
            })),
            &mut out,
        )
        .unwrap();
        assert_eq!(rep.queries_cancelled, 1);
        assert_eq!(rep.queries_timed_out, 0);
        assert_eq!(rep.replay_entries_emitted, 0);

        // 12f. prerender_route still succeeds cleanly without sentinel logic.
        let prerendered = prerender_route(&catalog, &SsrRequest::new("/", "")).unwrap();
        assert!(!prerendered.root_html.is_empty());
    }
}

#[test]
fn round2_audit_remediation_regressions() {
    use std::future::Future;
    use std::pin::Pin;
    use std::task::{Context, Poll, Wake, Waker};
    use wodget_ssr::{AsyncSsrCredentialProvider, AsyncSsrOutput, SsrCredentialRequest};

    let catalog = compile_catalog_bundle();

    // ------------------------------------------------------------------------
    // 1. P1-1: Tight `max_ssr_replay_bytes` MUST NEVER defer non-deferrable
    //    security/protocol/budget errors (`denied`, `auth_required`,
    //    `forbidden`, `budget`, `protocol`) to browser hydration!
    // ------------------------------------------------------------------------
    for code in ["denied", "auth_required", "forbidden", "budget", "protocol"] {
        for replay_limit in [0usize, 120usize] {
            let code_s = code.to_owned();
            let mut a = InProcessActorEngine::new();
            let mut b = InProcessBrokerEngine::new();
            let mut out = Vec::new();
            let rep = stream_page(
                &catalog,
                &SsrRequest::new("/", "")
                    .with_deadline_ms(1_500)
                    .with_resource_admission(
                        SsrResourceAdmission::new().with_max_ssr_replay_bytes(replay_limit),
                    ),
                &mut a,
                &mut b,
                Arc::new(ClosureSsrTransport::new(move |_| SsrQueryOutcome::Error {
                    code: code_s.clone(),
                    message: "X".repeat(500),
                })),
                &mut out,
            )
            .unwrap();
            assert_eq!(
                rep.queries_deferred, 0,
                "sync {code} (limit={replay_limit}) must NEVER defer"
            );
            assert_eq!(rep.queries_failed, 1, "sync {code} (limit={replay_limit})");
            assert_eq!(
                rep.replay_entries_emitted, 1,
                "sync {code} (limit={replay_limit})"
            );
            let replays = extract_replay_entries(&String::from_utf8(out).unwrap());
            assert_eq!(replays.len(), 1);
            assert_eq!(replays[0]["kind"], "error");
            assert_eq!(replays[0]["code"], code);
            assert_eq!(replays[0]["message"], "SSR error");

            let code_a = code.to_owned();
            let mut async_out = VecAsyncOutput::new();
            let async_rep = block_on_std(stream_page_async(
                &catalog,
                &AsyncSsrRequest::new("/", "")
                    .with_deadline_ms(1_500)
                    .with_resource_admission(
                        SsrResourceAdmission::new().with_max_ssr_replay_bytes(replay_limit),
                    ),
                Arc::new(SyncTransportAdapter::new(Arc::new(
                    ClosureSsrTransport::new(move |_| SsrQueryOutcome::Error {
                        code: code_a.clone(),
                        message: "X".repeat(500),
                    }),
                ))),
                &mut async_out,
            ))
            .unwrap();
            assert_eq!(
                async_rep.queries_deferred, 0,
                "async {code} (limit={replay_limit}) must NEVER defer"
            );
            assert_eq!(
                async_rep.queries_failed, 1,
                "async {code} (limit={replay_limit})"
            );
            assert_eq!(
                async_rep.replay_entries_emitted, 1,
                "async {code} (limit={replay_limit})"
            );
            let async_replays = extract_replay_entries(&async_out.into_string().unwrap());
            assert_eq!(async_replays.len(), 1);
            assert_eq!(async_replays[0]["kind"], "error");
            assert_eq!(async_replays[0]["code"], code);
            assert_eq!(async_replays[0]["message"], "SSR error");
        }
    }

    // Response-budget overflow (`OkJson` > route.response_bytes) also emits `"budget"`
    // unconditionally even when `max_ssr_replay_bytes == 10`.
    {
        let mut tight_route_bundle = catalog.clone();
        let slot = tight_route_bundle.manifest.op_to_slot["list_items"];
        tight_route_bundle.manifest.routes[slot].response_bytes = 32;
        let oversized = json!({ "items": [{ "id": "1", "name": "A".repeat(100) }] }).to_string();

        let oversized_s = oversized.clone();
        let mut a = InProcessActorEngine::new();
        let mut b = InProcessBrokerEngine::new();
        let mut out = Vec::new();
        let rep = stream_page(
            &tight_route_bundle,
            &SsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_resource_admission(SsrResourceAdmission::new().with_max_ssr_replay_bytes(10)),
            &mut a,
            &mut b,
            Arc::new(ClosureSsrTransport::new(move |_| {
                SsrQueryOutcome::OkJson(oversized_s.clone())
            })),
            &mut out,
        )
        .unwrap();
        assert_eq!(rep.queries_deferred, 0);
        assert_eq!(rep.queries_failed, 1);
        assert_eq!(rep.replay_entries_emitted, 1);
        let replays = extract_replay_entries(&String::from_utf8(out).unwrap());
        assert_eq!(replays[0]["code"], "budget");
        assert_eq!(replays[0]["message"], "SSR error");

        let mut async_out = VecAsyncOutput::new();
        let async_rep = block_on_std(stream_page_async(
            &tight_route_bundle,
            &AsyncSsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_resource_admission(SsrResourceAdmission::new().with_max_ssr_replay_bytes(10)),
            Arc::new(SyncTransportAdapter::new(Arc::new(
                ClosureSsrTransport::new(move |_| SsrQueryOutcome::OkJson(oversized.clone())),
            ))),
            &mut async_out,
        ))
        .unwrap();
        assert_eq!(async_rep.queries_deferred, 0);
        assert_eq!(async_rep.queries_failed, 1);
        assert_eq!(async_rep.replay_entries_emitted, 1);
        let async_replays = extract_replay_entries(&async_out.into_string().unwrap());
        assert_eq!(async_replays[0]["code"], "budget");
        assert_eq!(async_replays[0]["message"], "SSR error");
    }

    // ------------------------------------------------------------------------
    // 2. P2-1: `history_watch` and `session_info` with `OP_MUTATION` MUST fail
    //    closed with `queries_denied` + `"denied"` replay (NEVER defer!).
    // ------------------------------------------------------------------------
    {
        let mut host_bundle = catalog.clone();
        host_bundle.manifest.host_ops.insert(
            "watch_route".to_owned(),
            HostOpConfig {
                adapter: "history_watch".to_owned(),
                kind: "stream".to_owned(),
                configuration: None,
            },
        );
        host_bundle.manifest.host_ops.insert(
            "get_session".to_owned(),
            HostOpConfig {
                adapter: "session_info".to_owned(),
                kind: "query".to_owned(),
                configuration: None,
            },
        );
        if host_bundle.manifest.actor_host_ops.is_empty() {
            host_bundle
                .manifest
                .actor_host_ops
                .push(vec!["watch_route".to_owned(), "get_session".to_owned()]);
        } else {
            host_bundle.manifest.actor_host_ops[0].push("watch_route".to_owned());
            host_bundle.manifest.actor_host_ops[0].push("get_session".to_owned());
        }

        struct HostOpMutationActor {
            errors_received: Arc<AtomicUsize>,
        }
        impl ActorEngine for HostOpMutationActor {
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
                            html: "<p>host-mut</p>".to_owned(),
                        }],
                        &[
                            EffectIntent::Fetch {
                                effect_id: 91,
                                actor_idx: 0,
                                op_kind: OP_MUTATION,
                                operation: "watch_route".to_owned(),
                                body_json: "{}".to_owned(),
                            },
                            EffectIntent::Fetch {
                                effect_id: 92,
                                actor_idx: 0,
                                op_kind: OP_MUTATION,
                                operation: "get_session".to_owned(),
                                body_json: "{}".to_owned(),
                            },
                        ],
                        TelemetryStats::default(),
                    ),
                )
            }
            fn deliver_response(&mut self, _: &[u8]) -> (i32, Vec<u8>) {
                panic!("OP_MUTATION on history_watch/session_info must NEVER deliver_response");
            }
            fn deliver_tagged_response(&mut self, _: &[u8]) -> (i32, Vec<u8>) {
                (0, encode_ssr_frame(&[], &[], TelemetryStats::default()))
            }
            fn deliver_error(&mut self, _: &[u8]) -> (i32, Vec<u8>) {
                self.errors_received.fetch_add(1, Ordering::SeqCst);
                (0, encode_ssr_frame(&[], &[], TelemetryStats::default()))
            }
            fn cancel_effect(&mut self, _: u32) -> (i32, Vec<u8>) {
                (0, Vec::new())
            }
            fn dispose(&mut self) -> (i32, Vec<u8>) {
                (0, Vec::new())
            }
        }

        let errs_sync = Arc::new(AtomicUsize::new(0));
        let mut actor = HostOpMutationActor {
            errors_received: Arc::clone(&errs_sync),
        };
        let mut broker = InProcessBrokerEngine::new();
        let mut out = Vec::new();
        let rep = stream_page(
            &host_bundle,
            &SsrRequest::new("/", ""),
            &mut actor,
            &mut broker,
            Arc::new(ClosureSsrTransport::new(|_| SsrQueryOutcome::Defer)),
            &mut out,
        )
        .unwrap();
        assert_eq!(rep.mutations_deferred, 0);
        assert_eq!(rep.host_ops_fulfilled, 0);
        assert_eq!(rep.queries_denied, 2);
        assert_eq!(rep.replay_entries_emitted, 2);
        assert_eq!(errs_sync.load(Ordering::SeqCst), 2);
        let replays = extract_replay_entries(&String::from_utf8(out).unwrap());
        assert_eq!(replays.len(), 2);
        assert!(
            replays
                .iter()
                .all(|r| r["kind"] == "error" && r["code"] == "denied")
        );

        let errs_async = Arc::new(AtomicUsize::new(0));
        let prep = PreparedBundle::from_bundle(host_bundle).unwrap();
        let mut async_out = VecAsyncOutput::new();
        let async_rep = block_on_std(stream_page_async_with_engines(
            &prep,
            &AsyncSsrRequest::new("/", ""),
            HostOpMutationActor {
                errors_received: Arc::clone(&errs_async),
            },
            InProcessBrokerEngine::new(),
            Arc::new(SyncTransportAdapter::new(Arc::new(
                ClosureSsrTransport::new(|_| SsrQueryOutcome::Defer),
            ))),
            &mut async_out,
        ))
        .unwrap();
        assert_eq!(async_rep.mutations_deferred, 0);
        assert_eq!(async_rep.host_ops_fulfilled, 0);
        assert_eq!(async_rep.queries_denied, 2);
        assert_eq!(async_rep.replay_entries_emitted, 2);
        assert_eq!(errs_async.load(Ordering::SeqCst), 2);
        let async_replays = extract_replay_entries(&async_out.into_string().unwrap());
        assert_eq!(async_replays.len(), 2);
        assert!(
            async_replays
                .iter()
                .all(|r| r["kind"] == "error" && r["code"] == "denied")
        );
    }

    // ------------------------------------------------------------------------
    // 3. P2-2: Sticky `credential_unavailable` prevents a misbehaving
    //    `trusted_host` capability from swallowing credential-provider outages
    //    into `OkJson` or `Defer` (sync & async parity).
    // ------------------------------------------------------------------------
    let ping_source = r#"
app "Round2 Neutral" {
  layout shell;
  record PingRes { ok: bool; }
  capability ping query(text)->PingRes;
  actor main {
    uses ping;
    resource res: PingRes = ping("go");
    view {
      <section>
        {#if has_value(res.error)}
          <p class="err">ERR</p>
        {:else}
          {#if has_value(res.data)}
            <p class="ok">OK</p>
          {:else}
            <p class="loading">LOAD</p>
          {/if}
        {/if}
      </section>
    }
  }
}
"#;
    let r2_origin = "https://round2.example.test";
    let make_ping_plan = |cred_headers: Value| {
        json!({
            "schema_version": 1,
            "family": "transport",
            "audience": "round2-api",
            "destination": r2_origin,
            "transport": {
                "origin": r2_origin,
                "path": [{"kind": "literal", "value": "api"}, {"kind": "literal", "value": "ping"}],
                "query": {},
                "method": "GET",
                "headers": {},
                "credential_headers": cred_headers,
                "credentials": "omit",
                "request_bytes": 256,
                "response_bytes": 4096,
                "deadline_ms": 5000,
                "evaluator": {
                    "schema_version": 1,
                    "rules": [{
                        "status": 200,
                        "body_sha256": null,
                        "headers": {},
                        "verdict": "applied",
                        "completion": { "tag": "ok", "variant": null }
                    }]
                }
            }
        })
    };
    let make_ping_bundle =
        |binding: &str, trust: Trust, cred_headers: Value, digest: Option<String>| {
            compile_neutral_ssr_bundle(
                ping_source,
                "main",
                binding,
                trust,
                json!({ "PingRes": { "ok": "bool" } }),
                json!({}),
                json!({ "PingRes": { "kind": "record", "fields": { "ok": { "kind": "bool" } } } }),
                &[NeutralOpSpec {
                    name: "ping",
                    kind: "query",
                    input_schema: json!({"kind": "text"}),
                    output_schema: json!({"kind": "named", "name": "PingRes"}),
                    lang_in: json!("text"),
                    lang_out: json!({"record": "PingRes"}),
                    origin: Some(r2_origin),
                    transport_plan: Some(make_ping_plan(cred_headers)),
                }],
                digest,
                Vec::new(),
                None,
            )
            .0
        };
    {
        let trusted_bundle = make_ping_bundle(
            "sticky.trusted",
            Trust::TrustedHost,
            json!({ "authorization": 64 }),
            None,
        );

        struct UnavailAsyncCredProvider;
        impl AsyncSsrCredentialProvider for UnavailAsyncCredProvider {
            fn acquire_async<'a>(
                &'a self,
                _req: &'a SsrCredentialRequest,
            ) -> Pin<
                Box<dyn Future<Output = Result<SsrCredentialMap, SsrCredentialError>> + Send + 'a>,
            > {
                Box::pin(async {
                    Err(SsrCredentialError::Unavailable(
                        "SECRET_VAULT_KEY_DO_NOT_LEAK".to_owned(),
                    ))
                })
            }
        }

        struct SwallowingAsyncCap {
            return_defer: bool,
        }
        impl AsyncSsrTrustedCapability for SwallowingAsyncCap {
            fn invoke_async(
                &self,
                ctx: AsyncSsrTrustedContext,
            ) -> Pin<Box<dyn Future<Output = SsrQueryOutcome> + Send>> {
                let return_defer = self.return_defer;
                Box::pin(async move {
                    let err = ctx
                        .fetcher
                        .fetch_async(SsrMediatedFetchRequest::get("/api/ping"))
                        .await
                        .unwrap_err();
                    assert!(matches!(err, SsrMediatedFetchError::Unavailable(_)));
                    if return_defer {
                        SsrQueryOutcome::Defer
                    } else {
                        SsrQueryOutcome::OkJson(r#"{"ok":true}"#.to_owned())
                    }
                })
            }
        }

        for return_defer in [false, true] {
            let sync_caps =
                SsrCapabilityRegistry::new().register_trusted_fn("sticky.trusted", move |ctx| {
                    let err = ctx
                        .fetcher
                        .fetch(SsrMediatedFetchRequest::get("/api/ping"))
                        .unwrap_err();
                    assert!(matches!(err, SsrMediatedFetchError::Unavailable(_)));
                    if return_defer {
                        SsrQueryOutcome::Defer
                    } else {
                        SsrQueryOutcome::OkJson(r#"{"ok":true}"#.to_owned())
                    }
                });
            let sync_cred = Arc::new(ClosureCredentialProvider::new(|_| {
                Err(SsrCredentialError::Unavailable(
                    "SECRET_VAULT_KEY_DO_NOT_LEAK".to_owned(),
                ))
            }));
            let mut a = InProcessActorEngine::new();
            let mut b = InProcessBrokerEngine::new();
            let mut out = Vec::new();
            let rep = stream_page(
                &trusted_bundle,
                &SsrRequest::new("/", "")
                    .with_deadline_ms(1_500)
                    .with_capabilities(sync_caps)
                    .with_credential_provider(sync_cred),
                &mut a,
                &mut b,
                Arc::new(ClosureHttpSsrTransport::new(|_| {
                    panic!("transport must not run when credentials unavailable")
                })),
                &mut out,
            )
            .unwrap();
            assert_eq!(rep.queries_deferred, 0);
            assert_eq!(rep.queries_failed, 1);
            let html = String::from_utf8(out).unwrap();
            assert!(!html.contains("SECRET_VAULT_KEY_DO_NOT_LEAK"));
            let replays = extract_replay_entries(&html);
            assert_eq!(replays.len(), 1);
            assert_eq!(replays[0]["code"], "unavailable");
            assert_eq!(
                replays[0]["message"],
                "host credential provider unavailable"
            );

            let async_caps = AsyncSsrCapabilityRegistry::new()
                .register_trusted("sticky.trusted", SwallowingAsyncCap { return_defer });
            let mut async_out = VecAsyncOutput::new();
            let async_rep = block_on_std(stream_page_async(
                &trusted_bundle,
                &AsyncSsrRequest::new("/", "")
                    .with_deadline_ms(1_500)
                    .with_async_capabilities(async_caps)
                    .with_async_credential_provider(Arc::new(UnavailAsyncCredProvider)),
                Arc::new(SyncTransportAdapter::new(Arc::new(
                    ClosureHttpSsrTransport::new(|_| {
                        panic!("transport must not run when credentials unavailable")
                    }),
                ))),
                &mut async_out,
            ))
            .unwrap();
            assert_eq!(async_rep.queries_deferred, 0);
            assert_eq!(async_rep.queries_failed, 1);
            let async_html = async_out.into_string().unwrap();
            assert!(!async_html.contains("SECRET_VAULT_KEY_DO_NOT_LEAK"));
            let async_replays = extract_replay_entries(&async_html);
            assert_eq!(async_replays.len(), 1);
            assert_eq!(async_replays[0]["code"], "unavailable");
            assert_eq!(
                async_replays[0]["message"],
                "host credential provider unavailable"
            );
        }
    }

    // ------------------------------------------------------------------------
    // 4. P2-3: Non-portable `runtime.*` and `assets[*].path` (including `?`,
    //    `#`, percent escapes, traversal, absolute URLs) fail closed in
    //    `from_wasm_bundle`, `PreparedBundle::from_bundle`, `stream_page`,
    //    and `load_from_dir`.
    // ------------------------------------------------------------------------
    {
        let bad_paths = [
            "app.css?v=1",
            "app.css#frag",
            "app%2e%2e/x.js",
            "dir%2ffile.js",
            "dir%5cfile.js",
            "app%252e.js",
            "app%3fq=1.js",
            "app%23h.js",
            "app%20space.js",
            "app%7fdel.js",
            "app%zz.js",
            "../escape.js",
            "//evil.example/x.js",
            "https://evil.example/x.js",
        ];

        let catalog_policy = WodgetPolicy::from_json(CATALOG_APP_POLICY).unwrap();
        let rt_dir = make_stub_ssr_runtime_dir("bad-paths");
        let mut wasm_bundle = compile_wasm(
            CATALOG_APP_SOURCE,
            &catalog_policy,
            Profile::Uix1,
            &WasmEmitOptions {
                enable_ssr: true,
                runtime_dir: Some(rt_dir.clone()),
                ..WasmEmitOptions::default()
            },
        )
        .unwrap();
        let _ = std::fs::remove_dir_all(&rt_dir);
        let orig_css = wasm_bundle.manifest.runtime.css.clone();

        for bad in bad_paths {
            wasm_bundle.manifest.runtime.css = bad.to_owned();
            assert!(
                SsrBundle::from_wasm_bundle(&wasm_bundle).is_err(),
                "from_wasm_bundle must reject runtime.css={bad:?}"
            );
            wasm_bundle.manifest.runtime.css = orig_css.clone();

            let mut tampered = catalog.clone();
            tampered.manifest.runtime.dom_shell = bad.to_owned();
            assert!(
                PreparedBundle::from_bundle(tampered.clone()).is_err(),
                "PreparedBundle must reject runtime.dom_shell={bad:?}"
            );

            let mut a = InProcessActorEngine::new();
            let mut b = InProcessBrokerEngine::new();
            let mut out = Vec::new();
            assert!(
                stream_page(
                    &tampered,
                    &SsrRequest::new("/", ""),
                    &mut a,
                    &mut b,
                    Arc::new(ClosureSsrTransport::new(|_| SsrQueryOutcome::Defer)),
                    &mut out,
                )
                .is_err(),
                "stream_page must reject tampered runtime.dom_shell={bad:?}"
            );

            let mut tampered_wasm = catalog.clone();
            tampered_wasm.manifest.runtime.actor_wasm = bad.to_owned();
            assert!(
                PreparedBundle::from_bundle(tampered_wasm).is_err(),
                "PreparedBundle must reject runtime.actor_wasm={bad:?}"
            );

            let mut tampered_broker = catalog.clone();
            tampered_broker.manifest.runtime.broker_wasm = bad.to_owned();
            assert!(
                PreparedBundle::from_bundle(tampered_broker).is_err(),
                "PreparedBundle must reject runtime.broker_wasm={bad:?}"
            );

            let mut tampered_swap = catalog.clone();
            tampered_swap.manifest.runtime.stream_swap = Some(bad.to_owned());
            assert!(
                PreparedBundle::from_bundle(tampered_swap).is_err(),
                "PreparedBundle must reject runtime.stream_swap={bad:?}"
            );

            let mut tampered_wir = catalog.clone();
            tampered_wir.manifest.runtime.wir = Some(bad.to_owned());
            assert!(
                PreparedBundle::from_bundle(tampered_wir).is_err(),
                "PreparedBundle must reject runtime.wir={bad:?}"
            );

            let mut tampered_asset = catalog.clone();
            tampered_asset.manifest.assets.insert(
                "logo".to_owned(),
                wodget::assets::bundle::AssetEntry {
                    symbol: "logo".to_owned(),
                    kind: wodget::assets::bundle::AssetKind::Image,
                    path: bad.to_owned(),
                    mime: "image/svg+xml".to_owned(),
                    sha256: "0".repeat(64),
                    bytes: 4,
                    width: None,
                    height: None,
                    licenses: Vec::new(),
                },
            );
            assert!(
                PreparedBundle::from_bundle(tampered_asset).is_err(),
                "PreparedBundle must reject asset.path={bad:?}"
            );
        }

        // `load_from_dir` must fail closed when `manifest.runtime.actor_wasm` or `broker_wasm` is non-portable.
        let tmp_dir = std::env::temp_dir().join(format!(
            "wodget_ssr_p2_3_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        fs::create_dir_all(&tmp_dir).unwrap();
        wasm_bundle.manifest.runtime.actor_wasm = "../evil.wasm".to_owned();
        let bad_manifest_json = serde_json::to_string(&wasm_bundle.manifest).unwrap();
        fs::write(tmp_dir.join("manifest.json"), &bad_manifest_json).unwrap();
        fs::write(tmp_dir.join("app.css"), &wasm_bundle.app_css).unwrap();
        fs::write(tmp_dir.join("dom-shell.mjs"), &wasm_bundle.dom_shell_mjs).unwrap();
        if let Some(ref wir) = wasm_bundle.app_wir {
            fs::write(tmp_dir.join("app.wir"), wir).unwrap();
        }
        for (name, bytes) in &wasm_bundle.binary_files {
            fs::write(tmp_dir.join(name), bytes).unwrap();
        }
        let load_res = SsrBundle::load_from_dir(&tmp_dir);
        let _ = fs::remove_dir_all(&tmp_dir);
        assert!(
            load_res.is_err(),
            "load_from_dir must fail closed on non-portable runtime.actor_wasm"
        );
    }

    // ------------------------------------------------------------------------
    // 5. P2-6: Global concurrency permit is released IMMEDIATELY upon query
    //    completion BEFORE backpressured `flush_async_update_chunk().await`!
    // ------------------------------------------------------------------------
    {
        struct PermitInspectingOutput {
            limiter: Arc<SsrConcurrencyLimiter>,
            chunk_count: usize,
            in_use_during_update_flush: Arc<AtomicUsize>,
            buf: Vec<u8>,
        }
        impl AsyncSsrOutput for PermitInspectingOutput {
            fn write_chunk<'a>(
                &'a mut self,
                chunk: Vec<u8>,
            ) -> Pin<Box<dyn Future<Output = io::Result<()>> + Send + 'a>> {
                Box::pin(async move {
                    self.chunk_count += 1;
                    // Chunk 1 = initial shell, Chunk 2 = query update chunk.
                    if self.chunk_count == 2 {
                        self.in_use_during_update_flush
                            .store(self.limiter.in_use(), Ordering::SeqCst);
                        // Also prove a permit can actually be acquired right now!
                        let acquired = self.limiter.try_acquire();
                        assert!(
                            acquired.is_some(),
                            "global concurrency permit MUST be released before update chunk flush"
                        );
                        drop(acquired);
                    }
                    self.buf.extend_from_slice(&chunk);
                    Ok(())
                })
            }
            fn flush<'a>(
                &'a mut self,
            ) -> Pin<Box<dyn Future<Output = io::Result<()>> + Send + 'a>> {
                Box::pin(async { Ok(()) })
            }
        }

        let limiter = SsrConcurrencyLimiter::new(1);
        let in_use_observed = Arc::new(AtomicUsize::new(999));
        let mut out = PermitInspectingOutput {
            limiter: Arc::clone(&limiter),
            chunk_count: 0,
            in_use_during_update_flush: Arc::clone(&in_use_observed),
            buf: Vec::new(),
        };
        let rep = block_on_std(stream_page_async(
            &catalog,
            &AsyncSsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_global_limiter(Arc::clone(&limiter)),
            Arc::new(SyncTransportAdapter::new(Arc::new(
                ClosureSsrTransport::new(|_| {
                    SsrQueryOutcome::OkJson(json!({ "items": [] }).to_string())
                }),
            ))),
            &mut out,
        ))
        .unwrap();
        assert_eq!(rep.queries_completed, 1);
        assert_eq!(rep.update_chunks, 1);
        assert_eq!(
            in_use_observed.load(Ordering::SeqCst),
            0,
            "limiter.in_use() must already be 0 during backpressured update chunk write"
        );
        assert_eq!(limiter.in_use(), 0);
    }

    // ------------------------------------------------------------------------
    // 6. P2-8: Sync `queries_cancelled` vs `queries_timed_out` parity with
    //    async on credential cancel and HTTP `"cancelled"` (direct neutral +
    //    confined WASM), plus clean `queries_timed_out` on real deadline expiry.
    // ------------------------------------------------------------------------
    {
        // 6a. Direct neutral HTTP returning `code == "cancelled"` -> `queries_cancelled == 1`, `queries_timed_out == 0`, 0 replay.
        let mut direct_neutral_bundle =
            make_ping_bundle("cancel.direct", Trust::TrustedHost, json!({}), None);
        direct_neutral_bundle.manifest.capabilities.approved[0].trust = "direct_broker".to_owned();
        let mut a = InProcessActorEngine::new();
        let mut b = InProcessBrokerEngine::new();
        let mut out = Vec::new();
        let rep = stream_page(
            &direct_neutral_bundle,
            &SsrRequest::new("/", "").with_deadline_ms(1_500),
            &mut a,
            &mut b,
            Arc::new(ClosureHttpSsrTransport::new(|_| SsrHttpOutcome::Error {
                code: "cancelled".to_owned(),
                message: "client disconnected".to_owned(),
            })),
            &mut out,
        )
        .unwrap();
        assert_eq!(rep.queries_cancelled, 1);
        assert_eq!(rep.queries_timed_out, 0);
        assert_eq!(rep.queries_failed, 0);
        assert_eq!(rep.replay_entries_emitted, 0);

        // 6b. Confined WASM HTTP returning `code == "cancelled"` -> `queries_cancelled == 1`, `queries_timed_out == 0`, 0 replay.
        let wasm_bytes = b"cancel-parity-wasm-cap";
        let wasm_bundle = make_ping_bundle(
            "cancel.wasm",
            Trust::ConfinedWasm,
            json!({}),
            Some(sha256_hex(wasm_bytes)),
        );
        let origin_id = *wasm_bundle.manifest.origins.values().next().unwrap();
        let origin_str = wasm_bundle.manifest.origins.keys().next().unwrap().clone();
        let cap_plan = json!({
            "schema_version": 1,
            "ops": [{
                "op_id": 1,
                "operation": "ping",
                "kind": "http",
                "origin_id": origin_id,
                "origin": origin_str,
                "method": "GET",
                "credentials": 0,
                "path_template": "/api/ping",
                "max_response_bytes": 1024
            }]
        })
        .to_string();
        let wasm_cap = InProcessGatewayCapability::from_plan_json(cap_plan)
            .unwrap()
            .with_wasm_bytes_digest(wasm_bytes)
            .with_allowed_imports(Vec::<String>::new());
        let wasm_caps = SsrCapabilityRegistry::new().register_wasm("cancel.wasm", wasm_cap);
        let mut wa = InProcessActorEngine::new();
        let mut wb = InProcessBrokerEngine::new();
        let mut wout = Vec::new();
        let wrep = stream_page(
            &wasm_bundle,
            &SsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_capabilities(wasm_caps),
            &mut wa,
            &mut wb,
            Arc::new(ClosureHttpSsrTransport::new(|_| SsrHttpOutcome::Error {
                code: "cancelled".to_owned(),
                message: "cancelled".to_owned(),
            })),
            &mut wout,
        )
        .unwrap();
        assert_eq!(wrep.queries_cancelled, 1);
        assert_eq!(wrep.queries_timed_out, 0);
        assert_eq!(wrep.queries_failed, 0);
        assert_eq!(wrep.replay_entries_emitted, 0);

        // 6c. Credential provider returning `SsrCredentialError::Cancelled` -> `queries_cancelled == 1`, `queries_timed_out == 0`.
        let mut cred_bundle = make_ping_bundle(
            "cancel.cred",
            Trust::TrustedHost,
            json!({ "authorization": 64 }),
            None,
        );
        cred_bundle.manifest.capabilities.approved[0].trust = "direct_broker".to_owned();
        let cancel_cred = Arc::new(ClosureCredentialProvider::new(|_| {
            Err(SsrCredentialError::Cancelled)
        }));
        let mut ca = InProcessActorEngine::new();
        let mut cb = InProcessBrokerEngine::new();
        let mut cout = Vec::new();
        let crep = stream_page(
            &cred_bundle,
            &SsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_credential_provider(cancel_cred),
            &mut ca,
            &mut cb,
            Arc::new(ClosureHttpSsrTransport::new(|_| {
                panic!("transport must not run after credential cancel")
            })),
            &mut cout,
        )
        .unwrap();
        assert_eq!(crep.queries_cancelled, 1);
        assert_eq!(crep.queries_timed_out, 0);
        assert_eq!(crep.replay_entries_emitted, 0);
    }

    // ------------------------------------------------------------------------
    // 7. P3: `build_canonical_query_request` preserves `"budget"` error code
    //    (not rewritten to `"denied"`), and `InProcessGatewayInstance` strips
    //    `Set-Cookie` as defense-in-depth.
    // ------------------------------------------------------------------------
    {
        let mut budget_bundle = catalog.clone();
        let slot = budget_bundle.manifest.op_to_slot["list_items"];
        // Force request_bytes to 1 byte so `build_canonical_query_request` fails with `"budget"`.
        budget_bundle.manifest.routes[slot].request_bytes = 1;

        let mut a = InProcessActorEngine::new();
        let mut b = InProcessBrokerEngine::new();
        let mut out = Vec::new();
        let rep = stream_page(
            &budget_bundle,
            &SsrRequest::new("/", "").with_deadline_ms(1_500),
            &mut a,
            &mut b,
            Arc::new(ClosureSsrTransport::new(|_| {
                panic!("oversized request must not reach transport")
            })),
            &mut out,
        )
        .unwrap();
        assert_eq!(rep.queries_failed, 1);
        assert_eq!(rep.queries_denied, 0);
        let replays = extract_replay_entries(&String::from_utf8(out).unwrap());
        assert_eq!(replays.len(), 1);
        assert_eq!(replays[0]["code"], "budget");

        let mut async_out = VecAsyncOutput::new();
        let async_rep = block_on_std(stream_page_async(
            &budget_bundle,
            &AsyncSsrRequest::new("/", "").with_deadline_ms(1_500),
            Arc::new(SyncTransportAdapter::new(Arc::new(
                ClosureSsrTransport::new(|_| panic!("oversized request must not reach transport")),
            ))),
            &mut async_out,
        ))
        .unwrap();
        assert_eq!(async_rep.queries_failed, 1);
        assert_eq!(async_rep.queries_denied, 0);
        let async_replays = extract_replay_entries(&async_out.into_string().unwrap());
        assert_eq!(async_replays.len(), 1);
        assert_eq!(async_replays[0]["code"], "budget");

        // Defense-in-depth: `InProcessGatewayInstance::on_response_with_headers` strips `Set-Cookie`.
        let cookie_plan = json!({
            "schema_version": 2,
            "ops": [{
                "op_id": 1,
                "operation": "probe",
                "kind": "http",
                "origin_id": 1,
                "method": "GET",
                "credentials": 0,
                "path_template": "/probe",
                "response_envelope": {
                    "kind_field": ["kind"],
                    "expected_kind": "response",
                    "payload_path": ["response"],
                    "status_header": "set-cookie",
                    "body_path": ["response", "body"],
                    "body_is_json_string": true
                },
                "status_variants": [{ "status": 200, "variant": "Status200" }],
                "max_response_bytes": 1024
            }]
        })
        .to_string();
        let gw_cap = InProcessGatewayCapability::from_plan_json(cookie_plan).unwrap();
        let mut inst = gw_cap.instantiate().unwrap();
        assert_eq!(
            inst.init_plan(gw_cap.plan_json()),
            gateway_capability_wasm::engine::STATUS_OK
        );
        assert_eq!(
            inst.start(1, b"{}"),
            gateway_capability_wasm::engine::STATUS_NEED_TRANSPORT
        );
        let rc = inst.on_response_with_headers(
            200,
            &[("Set-Cookie".to_owned(), "200".to_owned())],
            br#"{"kind":"response","response":{"body":"{}"}}"#,
        );
        assert_eq!(
            rc,
            gateway_capability_wasm::engine::STATUS_COMPLETE_ERR,
            "InProcessGatewayInstance must strip Set-Cookie so it cannot be observed as a header"
        );
        let _ = inst.dispose();
    }

    // ------------------------------------------------------------------------
    // 8. P3: `SsrConcurrencyLimiter::release` catches panicking wakers cleanly.
    // ------------------------------------------------------------------------
    {
        struct PanickingWake;
        impl Wake for PanickingWake {
            fn wake(self: Arc<Self>) {
                panic!("synthetic waker panic");
            }
        }
        let limiter = SsrConcurrencyLimiter::new(1);
        let p1 = limiter.try_acquire().unwrap();
        let mut fut = limiter.acquire_async(SsrCancellationToken::new());
        let waker = Waker::from(Arc::new(PanickingWake));
        let mut cx = Context::from_waker(&waker);
        assert!(matches!(Pin::new(&mut fut).poll(&mut cx), Poll::Pending));
        // Dropping `p1` triggers `release()` -> `waker.wake()` which panics;
        // `catch_unwind` must absorb it without aborting or poisoning the limiter!
        drop(p1);
        assert_eq!(limiter.in_use(), 0);
        let p2 = limiter.try_acquire();
        assert!(p2.is_some());
        drop(p2);
    }
}

#[test]
fn round3_audit_remediation_regressions() {
    use std::future::Future;
    use std::pin::Pin;
    use wodget_ssr::{
        AsyncSsrCredentialProvider, SsrCredentialRequest, build_ssr_context, prerender_route,
        spawn_ssr_server,
    };

    // ------------------------------------------------------------------------
    // 1. P2 #3: SSR `route_ops` excludes `history_watch` and scopes
    //    `history_push`/`history_replace` strictly per actor (`actor_route_ops`).
    // ------------------------------------------------------------------------
    {
        use actor_wasm_runtime::ir_bin::{
            Actor as WirActor, Node as WirNode, Program as WirProgram, encode::encode_program,
        };

        const TWO_ACTOR_SHELL_SRC: &str = r#"
app "Round3 Route Scoping" {
  layout main;
  actor nav_owner { view { <nav></nav> } }
  actor unprivileged { view { <aside></aside> } }
}
"#;
        let policy: WodgetPolicy = serde_json::from_str(
            r#"{
              "schema_version": 3,
              "data": {},
              "capabilities": {},
              "records": {},
              "providers": {},
              "operations": {},
              "actors": {
                "nav_owner": { "reads": [], "uses": [] },
                "unprivileged": { "reads": [], "uses": [] }
              }
            }"#,
        )
        .unwrap();
        let wasm_bundle = compile_wasm(
            TWO_ACTOR_SHELL_SRC,
            &policy,
            Profile::Uix1,
            &WasmEmitOptions {
                enable_ssr: true,
                per_actor_isolation: false,
                ..Default::default()
            },
        )
        .expect("compile 2-actor shell");
        let mut route_bundle = SsrBundle::from_wasm_bundle(&wasm_bundle).unwrap();
        let route_link = |class: &str, op: &str, id: &str| WirNode::Element {
            tag: "a".to_owned(),
            attributes: vec![
                ("class".to_owned(), class.to_owned()),
                ("data-route-op".to_owned(), op.to_owned()),
                (
                    "data-route-arg".to_owned(),
                    format!(r#"{{"tag":"Detail","value":{{"id":"{id}"}}}}"#),
                ),
            ],
            binding: None,
            events: Vec::new(),
            dynamic: Vec::new(),
            children: Vec::new(),
        };
        let make_actor = |name: &str, view: Vec<WirNode>| WirActor {
            name: name.to_owned(),
            reads: Vec::new(),
            uses: Vec::new(),
            state: Vec::new(),
            scope_fields: Vec::new(),
            derived: Vec::new(),
            resources: Vec::new(),
            resource_order: Vec::new(),
            interactions: Vec::new(),
            actions: Vec::new(),
            view,
            headless: false,
            surfaces: Vec::new(),
        };
        let crafted_program = WirProgram {
            actors: vec![
                make_actor(
                    "nav_owner",
                    vec![
                        route_link("ok-push", "push_route", "7"),
                        route_link("ok-replace", "replace_route", "8"),
                        route_link("bad-watch", "watch_route", "9"),
                    ],
                ),
                make_actor(
                    "unprivileged",
                    vec![
                        route_link("unauth-push", "push_route", "77"),
                        route_link("unauth-replace", "replace_route", "88"),
                        route_link("unauth-watch", "watch_route", "99"),
                    ],
                ),
            ],
            ..WirProgram::default()
        };
        route_bundle.wir_bytes = Some(encode_program(&crafted_program));
        let route_cfg = json!({
            "routes": {
                "Detail": { "path": "/items/:id" }
            }
        });
        route_bundle.manifest.host_ops.insert(
            "push_route".to_owned(),
            HostOpConfig {
                kind: "mutation".to_owned(),
                adapter: "history_push".to_owned(),
                configuration: Some(route_cfg.clone()),
            },
        );
        route_bundle.manifest.host_ops.insert(
            "replace_route".to_owned(),
            HostOpConfig {
                kind: "mutation".to_owned(),
                adapter: "history_replace".to_owned(),
                configuration: Some(route_cfg.clone()),
            },
        );
        route_bundle.manifest.host_ops.insert(
            "watch_route".to_owned(),
            HostOpConfig {
                kind: "stream".to_owned(),
                adapter: "history_watch".to_owned(),
                configuration: Some(route_cfg),
            },
        );
        // Actor 0 is granted `push_route`, `replace_route`, and `watch_route`;
        // Actor 1 is granted ONLY `watch_route` (NOT `push_route` or `replace_route`).
        route_bundle.manifest.actor_host_ops = vec![
            vec![
                "push_route".to_owned(),
                "replace_route".to_owned(),
                "watch_route".to_owned(),
            ],
            vec!["watch_route".to_owned()],
        ];
        route_bundle.has_explicit_grants = true;

        let ctx = build_ssr_context(&route_bundle.manifest);
        assert!(
            ctx.route_ops.is_empty(),
            "explicit-grant manifests must clear global route_ops"
        );
        assert_eq!(ctx.actor_route_ops.len(), 2);
        let a0_names: Vec<&str> = ctx.actor_route_ops[0]
            .iter()
            .map(|r| r.op_name.as_str())
            .collect();
        assert_eq!(a0_names, vec!["push_route", "replace_route"]);
        assert!(
            ctx.actor_route_ops[1].is_empty(),
            "actor 1 with only history_watch must have ZERO route_ops, got {:?}",
            ctx.actor_route_ops[1]
        );

        let assert_route_html = |html: &str, label: &str| {
            assert!(
                html.contains(r#"href="/items/7""#),
                "{label}: authorized actor 0 history_push must get href: {html}"
            );
            assert!(
                html.contains(r#"href="/items/8""#),
                "{label}: authorized actor 0 history_replace must get href: {html}"
            );
            assert!(
                !html.contains("/items/9\""),
                "{label}: history_watch must NEVER produce server-rendered href: {html}"
            );
            assert!(
                !html.contains("/items/77")
                    && !html.contains("/items/88")
                    && !html.contains("/items/99"),
                "{label}: unauthorized actor 1 must NEVER get server-rendered href: {html}"
            );
        };

        // Sync stream_page
        let mut a = InProcessActorEngine::new();
        let mut b = InProcessBrokerEngine::new();
        let mut sync_out = Vec::new();
        stream_page(
            &route_bundle,
            &SsrRequest::new("/", ""),
            &mut a,
            &mut b,
            Arc::new(ClosureSsrTransport::new(|_| SsrQueryOutcome::Defer)),
            &mut sync_out,
        )
        .unwrap();
        assert_route_html(&String::from_utf8(sync_out).unwrap(), "sync");

        // Async stream_page_async
        let mut async_out = VecAsyncOutput::new();
        block_on_std(stream_page_async(
            &route_bundle,
            &AsyncSsrRequest::new("/", ""),
            Arc::new(SyncTransportAdapter::new(Arc::new(
                ClosureSsrTransport::new(|_| SsrQueryOutcome::Defer),
            ))),
            &mut async_out,
        ))
        .unwrap();
        assert_route_html(&async_out.into_string().unwrap(), "async");

        // Static prerender_route
        let pre = prerender_route(&route_bundle, &SsrRequest::new("/", "")).unwrap();
        assert_route_html(&pre.root_html, "prerender");
    }

    // ------------------------------------------------------------------------
    // 2. P2 #4: Pre-`Issue` sticky refusal in `WorkerMediatedFetcher` and
    //    `AsyncWorkerMediatedFetcher` MUST short-circuit retries with ZERO
    //    `provider.acquire*` and ZERO outbound `execute_http` calls!
    // ------------------------------------------------------------------------
    {
        let ping_source = r#"
app "Round3 Sticky Fetcher" {
  layout shell;
  record PingRes { ok: bool; }
  capability ping query(text)->PingRes;
  actor main {
    uses ping;
    resource res: PingRes = ping("go");
    view {
      <section>
        {#if has_value(res.error)}
          <p class="err">ERR</p>
        {:else}
          <p class="ok">OK</p>
        {/if}
      </section>
    }
  }
}
"#;
        let r3_origin = "https://round3.example.test";
        let plan = json!({
            "schema_version": 1,
            "family": "transport",
            "audience": "round3-api",
            "destination": r3_origin,
            "transport": {
                "origin": r3_origin,
                "path": [{"kind": "literal", "value": "api"}, {"kind": "literal", "value": "ping"}],
                "query": {},
                "method": "GET",
                "headers": {},
                "credential_headers": { "authorization": 64 },
                "credentials": "omit",
                "request_bytes": 128,
                "response_bytes": 4096,
                "deadline_ms": 5000,
                "evaluator": {
                    "schema_version": 1,
                    "rules": [{
                        "status": 200,
                        "body_sha256": null,
                        "headers": {},
                        "verdict": "applied",
                        "completion": { "tag": "ok", "variant": null }
                    }]
                }
            }
        });
        let (trusted_bundle, _) = compile_neutral_ssr_bundle(
            ping_source,
            "main",
            "r3.trusted",
            Trust::TrustedHost,
            json!({ "PingRes": { "ok": "bool" } }),
            json!({}),
            json!({ "PingRes": { "kind": "record", "fields": { "ok": { "kind": "bool" } } } }),
            &[NeutralOpSpec {
                name: "ping",
                kind: "query",
                input_schema: json!({"kind": "text"}),
                output_schema: json!({"kind": "named", "name": "PingRes"}),
                lang_in: json!("text"),
                lang_out: json!({"record": "PingRes"}),
                origin: Some(r3_origin),
                transport_plan: Some(plan),
            }],
            None,
            Vec::new(),
            None,
        );

        #[derive(Clone, Copy)]
        enum PreIssueFailKind {
            BadOriginUrl,
            CredentialHeaderOverride,
            RequestBudget,
        }

        impl PreIssueFailKind {
            fn bad_req(self) -> SsrMediatedFetchRequest {
                match self {
                    Self::BadOriginUrl => {
                        SsrMediatedFetchRequest::get("https://evil.invalid/api/ping")
                    }
                    Self::CredentialHeaderOverride => {
                        let mut req = SsrMediatedFetchRequest::get("/api/ping");
                        req.headers
                            .push(("Authorization".to_owned(), "Bearer spoofed".to_owned()));
                        req
                    }
                    Self::RequestBudget => {
                        SsrMediatedFetchRequest::get(format!("/api/ping?pad={}", "x".repeat(256)))
                    }
                }
            }

            fn expected_code(self) -> &'static str {
                match self {
                    Self::BadOriginUrl | Self::CredentialHeaderOverride => "denied",
                    Self::RequestBudget => "budget",
                }
            }
        }

        struct CountingAsyncCred {
            calls: Arc<AtomicUsize>,
        }
        impl AsyncSsrCredentialProvider for CountingAsyncCred {
            fn acquire_async<'a>(
                &'a self,
                _req: &'a SsrCredentialRequest,
            ) -> Pin<
                Box<dyn Future<Output = Result<SsrCredentialMap, SsrCredentialError>> + Send + 'a>,
            > {
                self.calls.fetch_add(1, Ordering::SeqCst);
                Box::pin(async {
                    let mut map = SsrCredentialMap::new();
                    map.insert("authorization", "Bearer real-secret");
                    Ok(map)
                })
            }
        }

        struct RetryAfterPreIssueAsyncCap {
            kind: PreIssueFailKind,
        }
        impl AsyncSsrTrustedCapability for RetryAfterPreIssueAsyncCap {
            fn invoke_async(
                &self,
                ctx: AsyncSsrTrustedContext,
            ) -> Pin<Box<dyn Future<Output = SsrQueryOutcome> + Send>> {
                let kind = self.kind;
                Box::pin(async move {
                    let first_err = ctx
                        .fetcher
                        .fetch_async(kind.bad_req())
                        .await
                        .expect_err("first pre-Issue request must fail");
                    assert_eq!(first_err.code(), kind.expected_code());

                    // Retry with a completely valid request: MUST short-circuit fail-closed!
                    let retry_err = ctx
                        .fetcher
                        .fetch_async(SsrMediatedFetchRequest::get("/api/ping"))
                        .await
                        .expect_err("retry after sticky pre-Issue failure must fail closed");
                    assert_eq!(retry_err.code(), kind.expected_code());

                    SsrQueryOutcome::OkJson(r#"{"ok":true}"#.to_owned())
                })
            }
        }

        for kind in [
            PreIssueFailKind::BadOriginUrl,
            PreIssueFailKind::CredentialHeaderOverride,
            PreIssueFailKind::RequestBudget,
        ] {
            // Sync path
            let sync_cred_calls = Arc::new(AtomicUsize::new(0));
            let sync_http_calls = Arc::new(AtomicUsize::new(0));
            let sync_caps =
                SsrCapabilityRegistry::new().register_trusted_fn("r3.trusted", move |ctx| {
                    let first_err = ctx
                        .fetcher
                        .fetch(kind.bad_req())
                        .expect_err("sync first pre-Issue request must fail");
                    assert_eq!(first_err.code(), kind.expected_code());

                    let retry_err = ctx
                        .fetcher
                        .fetch(SsrMediatedFetchRequest::get("/api/ping"))
                        .expect_err("sync retry after sticky pre-Issue failure must fail closed");
                    assert_eq!(retry_err.code(), kind.expected_code());

                    SsrQueryOutcome::OkJson(r#"{"ok":true}"#.to_owned())
                });
            let sync_cred_counter = Arc::clone(&sync_cred_calls);
            let sync_cred = Arc::new(ClosureCredentialProvider::new(move |_| {
                sync_cred_counter.fetch_add(1, Ordering::SeqCst);
                let mut map = SsrCredentialMap::new();
                map.insert("authorization", "Bearer real-secret");
                Ok(map)
            }));
            let sync_http_counter = Arc::clone(&sync_http_calls);
            let sync_transport = Arc::new(ClosureHttpSsrTransport::new(move |_| {
                sync_http_counter.fetch_add(1, Ordering::SeqCst);
                SsrHttpOutcome::Response(SsrHttpResponse {
                    status: 200,
                    headers: vec![("content-type".to_owned(), "application/json".to_owned())],
                    body: br#"{"ok":true}"#.to_vec(),
                })
            }));
            let mut a = InProcessActorEngine::new();
            let mut b = InProcessBrokerEngine::new();
            let mut sync_out = Vec::new();
            let sync_rep = stream_page(
                &trusted_bundle,
                &SsrRequest::new("/", "")
                    .with_deadline_ms(1_500)
                    .with_capabilities(sync_caps)
                    .with_credential_provider(sync_cred),
                &mut a,
                &mut b,
                sync_transport,
                &mut sync_out,
            )
            .unwrap();
            assert_eq!(
                sync_cred_calls.load(Ordering::SeqCst),
                0,
                "sync retry after pre-Issue failure must make ZERO provider.acquire calls"
            );
            assert_eq!(
                sync_http_calls.load(Ordering::SeqCst),
                0,
                "sync retry after pre-Issue failure must make ZERO execute_http calls"
            );
            assert_eq!(sync_rep.replay_entries_emitted, 1);
            let sync_replays = extract_replay_entries(&String::from_utf8(sync_out).unwrap());
            assert_eq!(sync_replays[0]["kind"], "error");
            assert_eq!(sync_replays[0]["code"], kind.expected_code());

            // Async path
            let async_cred_calls = Arc::new(AtomicUsize::new(0));
            let async_http_calls = Arc::new(AtomicUsize::new(0));
            let async_caps = AsyncSsrCapabilityRegistry::new()
                .register_trusted("r3.trusted", RetryAfterPreIssueAsyncCap { kind });
            let async_http_counter = Arc::clone(&async_http_calls);
            let async_transport = Arc::new(SyncTransportAdapter::new(Arc::new(
                ClosureHttpSsrTransport::new(move |_| {
                    async_http_counter.fetch_add(1, Ordering::SeqCst);
                    SsrHttpOutcome::Response(SsrHttpResponse {
                        status: 200,
                        headers: vec![("content-type".to_owned(), "application/json".to_owned())],
                        body: br#"{"ok":true}"#.to_vec(),
                    })
                }),
            )));
            let mut async_out = VecAsyncOutput::new();
            let async_rep = block_on_std(stream_page_async(
                &trusted_bundle,
                &AsyncSsrRequest::new("/", "")
                    .with_deadline_ms(1_500)
                    .with_async_capabilities(async_caps)
                    .with_async_credential_provider(Arc::new(CountingAsyncCred {
                        calls: Arc::clone(&async_cred_calls),
                    })),
                async_transport,
                &mut async_out,
            ))
            .unwrap();
            assert_eq!(
                async_cred_calls.load(Ordering::SeqCst),
                0,
                "async retry after pre-Issue failure must make ZERO provider.acquire_async calls"
            );
            assert_eq!(
                async_http_calls.load(Ordering::SeqCst),
                0,
                "async retry after pre-Issue failure must make ZERO execute_http calls"
            );
            assert_eq!(async_rep.replay_entries_emitted, 1);
            let async_replays = extract_replay_entries(&async_out.into_string().unwrap());
            assert_eq!(async_replays[0]["kind"], "error");
            assert_eq!(async_replays[0]["code"], kind.expected_code());
        }
    }

    // ------------------------------------------------------------------------
    // 3. P3: `prerender_route` & `http::build_server_state` validate portable
    //    manifest paths; `viewer_operations` uses strict allowlist;
    //    `DirectLegacy` maps `code == "cancelled"` to Cancelled (sync & async).
    // ------------------------------------------------------------------------
    {
        let catalog = compile_catalog_bundle();

        // 3a. Non-portable manifest path rejected by `prerender_route` and `spawn_ssr_server`.
        let mut bad_path_bundle = with_dummy_http_runtimes(catalog.clone());
        bad_path_bundle.manifest.runtime.css = "../escape.css".to_owned();
        let pre_err = prerender_route(&bad_path_bundle, &SsrRequest::new("/", ""))
            .expect_err("prerender_route must reject non-portable manifest path");
        assert_eq!(pre_err.kind(), io::ErrorKind::InvalidData);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let srv_err = spawn_ssr_server(
            Arc::new(bad_path_bundle),
            listener,
            SsrServerOptions::default(),
        )
        .err()
        .expect("spawn_ssr_server must reject non-portable manifest path");
        assert_eq!(srv_err.kind(), io::ErrorKind::InvalidData);

        // 3b. `viewer_operations` strict allowlist rejects unknown `route.kind` and unknown `trust`.
        let mut unknown_kind_bundle = catalog.clone();
        let slot = unknown_kind_bundle.manifest.op_to_slot["list_items"];
        unknown_kind_bundle.manifest.routes[slot].kind = "subscription".to_owned();
        let host = SsrHostContext::new()
            .with_viewer_json(r#"{"items":[{"id":"v","name":"Spoofed"}]}"#)
            .with_viewer_operation("list_items");
        let mut a = InProcessActorEngine::new();
        let mut b = InProcessBrokerEngine::new();
        let mut out = Vec::new();
        let rep = stream_page(
            &unknown_kind_bundle,
            &SsrRequest::new("/", "").with_host(host.clone()),
            &mut a,
            &mut b,
            Arc::new(ClosureSsrTransport::new(|_| SsrQueryOutcome::Defer)),
            &mut out,
        )
        .unwrap();
        assert_eq!(
            rep.host_ops_fulfilled, 0,
            "sync viewer_operations must reject unknown route.kind"
        );
        let mut async_out = VecAsyncOutput::new();
        let async_rep = block_on_std(stream_page_async(
            &unknown_kind_bundle,
            &AsyncSsrRequest::new("/", "").with_host(host.clone()),
            Arc::new(SyncTransportAdapter::new(Arc::new(
                ClosureSsrTransport::new(|_| SsrQueryOutcome::Defer),
            ))),
            &mut async_out,
        ))
        .unwrap();
        assert_eq!(
            async_rep.host_ops_fulfilled, 0,
            "async viewer_operations must reject unknown route.kind"
        );

        let mut unknown_trust_bundle = catalog.clone();
        unknown_trust_bundle.manifest.capabilities.approved = vec![CapabilityBindingEntry {
            binding: unknown_trust_bundle.manifest.routes[slot].binding.clone(),
            operations: vec!["list_items".to_owned()],
            actors: vec!["catalog".to_owned()],
            trust: "untrusted_future_kind".to_owned(),
            transport: "json".to_owned(),
            source_digest: None,
            binding_digest: None,
            allowed_imports: Vec::new(),
        }];
        let mut a2 = InProcessActorEngine::new();
        let mut b2 = InProcessBrokerEngine::new();
        let mut out2 = Vec::new();
        let rep2 = stream_page(
            &unknown_trust_bundle,
            &SsrRequest::new("/", "").with_host(host.clone()),
            &mut a2,
            &mut b2,
            Arc::new(ClosureSsrTransport::new(|_| SsrQueryOutcome::Defer)),
            &mut out2,
        )
        .unwrap();
        assert_eq!(
            rep2.host_ops_fulfilled, 0,
            "sync viewer_operations must reject unknown trust tier"
        );
        let mut async_out2 = VecAsyncOutput::new();
        let async_rep2 = block_on_std(stream_page_async(
            &unknown_trust_bundle,
            &AsyncSsrRequest::new("/", "").with_host(host),
            Arc::new(SyncTransportAdapter::new(Arc::new(
                ClosureSsrTransport::new(|_| SsrQueryOutcome::Defer),
            ))),
            &mut async_out2,
        ))
        .unwrap();
        assert_eq!(
            async_rep2.host_ops_fulfilled, 0,
            "async viewer_operations must reject unknown trust tier"
        );

        // 3c. `DirectLegacy` `SsrQueryOutcome::Error { code: "cancelled", .. }` -> Cancelled (sync & async).
        let mut a3 = InProcessActorEngine::new();
        let mut b3 = InProcessBrokerEngine::new();
        let mut out3 = Vec::new();
        let rep3 = stream_page(
            &catalog,
            &SsrRequest::new("/", "").with_deadline_ms(1_500),
            &mut a3,
            &mut b3,
            Arc::new(ClosureSsrTransport::new(|_| SsrQueryOutcome::Error {
                code: "cancelled".to_owned(),
                message: "request cancelled".to_owned(),
            })),
            &mut out3,
        )
        .unwrap();
        assert_eq!(rep3.queries_cancelled, 1);
        assert_eq!(rep3.queries_failed, 0);
        assert_eq!(rep3.queries_timed_out, 0);
        assert_eq!(rep3.replay_entries_emitted, 0);

        let mut async_out3 = VecAsyncOutput::new();
        let async_rep3 = block_on_std(stream_page_async(
            &catalog,
            &AsyncSsrRequest::new("/", "").with_deadline_ms(1_500),
            Arc::new(SyncTransportAdapter::new(Arc::new(
                ClosureSsrTransport::new(|_| SsrQueryOutcome::Error {
                    code: "cancelled".to_owned(),
                    message: "request cancelled".to_owned(),
                }),
            ))),
            &mut async_out3,
        ))
        .unwrap();
        assert_eq!(async_rep3.queries_cancelled, 1);
        assert_eq!(async_rep3.queries_failed, 0);
        assert_eq!(async_rep3.queries_timed_out, 0);
        assert_eq!(async_rep3.replay_entries_emitted, 0);
    }
}

#[test]
fn round4_ssr_audit_remediations_p2_and_p3c() {
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::Mutex;
    use std::task::{Context, Poll, Waker};
    use wodget_ssr::{
        AsyncSsrCapabilityRegistry, AsyncSsrCredentialProvider, AsyncSsrMediatedFetcher,
        AsyncSsrTrustedCapability, AsyncSsrTrustedContext, SsrCredentialError, SsrCredentialMap,
        SsrCredentialRequest, prerender_route,
    };

    let ping_source = r#"
app "Round4 Audit Remediations" {
  layout shell;
  record PingRes { ok: bool; }
  capability ping query(text)->PingRes;
  actor main {
    uses ping;
    resource res: PingRes = ping("go");
    view {
      <section>
        {#if has_value(res.error)}
          <p class="err">ERR</p>
        {:else}
          <p class="ok">OK</p>
        {/if}
      </section>
    }
  }
}
"#;
    let r4_origin = "https://round4.example.test";
    let plan = json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "round4-api",
        "destination": r4_origin,
        "transport": {
            "origin": r4_origin,
            "path": [{"kind": "literal", "value": "api"}, {"kind": "literal", "value": "ping"}],
            "query": {},
            "method": "GET",
            "headers": {},
            "credential_headers": { "authorization": 64 },
            "credentials": "omit",
            "request_bytes": 128,
            "response_bytes": 4096,
            "deadline_ms": 5000,
            "evaluator": {
                "schema_version": 1,
                "rules": [{
                    "status": 200,
                    "body_sha256": null,
                    "headers": {},
                    "verdict": "applied",
                    "completion": { "tag": "ok", "variant": null }
                }]
            }
        }
    });
    let (trusted_bundle, _) = compile_neutral_ssr_bundle(
        ping_source,
        "main",
        "r4.trusted",
        Trust::TrustedHost,
        json!({ "PingRes": { "ok": "bool" } }),
        json!({}),
        json!({ "PingRes": { "kind": "record", "fields": { "ok": { "kind": "bool" } } } }),
        &[NeutralOpSpec {
            name: "ping",
            kind: "query",
            input_schema: json!({"kind": "text"}),
            output_schema: json!({"kind": "named", "name": "PingRes"}),
            lang_in: json!("text"),
            lang_out: json!({"record": "PingRes"}),
            origin: Some(r4_origin),
            transport_plan: Some(plan),
        }],
        None,
        Vec::new(),
        None,
    );

    // ------------------------------------------------------------------------
    // 1. P2 #2: Concurrent `AsyncWorkerMediatedFetcher::fetch_async` where
    //    call 1 pauses in `acquire_async` while call 2 latches `broker_denied`
    //    MUST abort call 1 before `execute_http_async` (`http_calls == 0`).
    // ------------------------------------------------------------------------
    {
        struct PausingCredFuture {
            entered: Arc<AtomicBool>,
            release: Arc<AtomicBool>,
            waker: Arc<Mutex<Option<Waker>>>,
        }
        impl Future for PausingCredFuture {
            type Output = Result<SsrCredentialMap, SsrCredentialError>;
            fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
                self.entered.store(true, Ordering::SeqCst);
                if self.release.load(Ordering::SeqCst) {
                    let mut map = SsrCredentialMap::new();
                    map.insert("authorization", "Bearer r4-secret");
                    Poll::Ready(Ok(map))
                } else {
                    *self.waker.lock().unwrap() = Some(cx.waker().clone());
                    Poll::Pending
                }
            }
        }

        struct PausingAsyncCred {
            entered: Arc<AtomicBool>,
            release: Arc<AtomicBool>,
            waker: Arc<Mutex<Option<Waker>>>,
        }
        impl AsyncSsrCredentialProvider for PausingAsyncCred {
            fn acquire_async<'a>(
                &'a self,
                _req: &'a SsrCredentialRequest,
            ) -> Pin<
                Box<dyn Future<Output = Result<SsrCredentialMap, SsrCredentialError>> + Send + 'a>,
            > {
                Box::pin(PausingCredFuture {
                    entered: Arc::clone(&self.entered),
                    release: Arc::clone(&self.release),
                    waker: Arc::clone(&self.waker),
                })
            }
        }

        #[derive(Clone, Copy)]
        enum Call2Kind {
            BadOrigin,
            ReplayBrokerDenied,
        }
        impl Call2Kind {
            fn req(self) -> SsrMediatedFetchRequest {
                match self {
                    Self::BadOrigin => {
                        SsrMediatedFetchRequest::get("https://evil.invalid/api/ping")
                    }
                    Self::ReplayBrokerDenied => SsrMediatedFetchRequest::get("/api/ping"),
                }
            }
        }

        struct ConcurrentRaceCap {
            entered: Arc<AtomicBool>,
            release: Arc<AtomicBool>,
            waker: Arc<Mutex<Option<Waker>>>,
            call2_kind: Call2Kind,
        }
        impl AsyncSsrTrustedCapability for ConcurrentRaceCap {
            fn invoke_async(
                &self,
                ctx: AsyncSsrTrustedContext,
            ) -> Pin<Box<dyn Future<Output = SsrQueryOutcome> + Send>> {
                let entered = Arc::clone(&self.entered);
                let release = Arc::clone(&self.release);
                let waker = Arc::clone(&self.waker);
                let call2_kind = self.call2_kind;
                Box::pin(async move {
                    let fetcher: Arc<dyn AsyncSsrMediatedFetcher> = ctx.fetcher;
                    let mut fut1 = fetcher.fetch_async(SsrMediatedFetchRequest::get("/api/ping"));
                    let mut call2_done = false;
                    let res1 = std::future::poll_fn(|cx| {
                        let poll1 = fut1.as_mut().poll(cx);
                        if let Poll::Ready(res) = poll1 {
                            return Poll::Ready(res);
                        }
                        if entered.load(Ordering::SeqCst) && !call2_done {
                            call2_done = true;
                            let mut fut2 = fetcher.fetch_async(call2_kind.req());
                            match fut2.as_mut().poll(cx) {
                                Poll::Ready(Err(err2)) => {
                                    assert_eq!(
                                        err2.code(),
                                        "denied",
                                        "concurrent call 2 must fail with broker_denied"
                                    );
                                }
                                Poll::Ready(Ok(_)) => {
                                    panic!("concurrent call 2 must never succeed")
                                }
                                Poll::Pending => {
                                    panic!("concurrent call 2 should fail synchronously before acquire_async")
                                }
                            }
                            release.store(true, Ordering::SeqCst);
                            if let Some(w) = waker.lock().unwrap().take() {
                                w.wake();
                            }
                            if let Poll::Ready(res) = fut1.as_mut().poll(cx) {
                                return Poll::Ready(res);
                            }
                        }
                        Poll::Pending
                    })
                    .await;
                    let err1 = res1.expect_err(
                        "call 1 must abort fail-closed after concurrent call 2 latches broker_denied",
                    );
                    assert_eq!(err1.code(), "denied");
                    // Attempt to spoof OkJson anyway: sticky broker_denied must still win.
                    SsrQueryOutcome::OkJson(r#"{"ok":true}"#.to_owned())
                })
            }
        }

        for call2_kind in [Call2Kind::BadOrigin, Call2Kind::ReplayBrokerDenied] {
            let entered = Arc::new(AtomicBool::new(false));
            let release = Arc::new(AtomicBool::new(false));
            let waker = Arc::new(Mutex::new(None));
            let http_calls = Arc::new(AtomicUsize::new(0));
            let http_counter = Arc::clone(&http_calls);
            let async_caps = AsyncSsrCapabilityRegistry::new().register_trusted(
                "r4.trusted",
                ConcurrentRaceCap {
                    entered: Arc::clone(&entered),
                    release: Arc::clone(&release),
                    waker: Arc::clone(&waker),
                    call2_kind,
                },
            );
            let async_transport = Arc::new(SyncTransportAdapter::new(Arc::new(
                ClosureHttpSsrTransport::new(move |_| {
                    http_counter.fetch_add(1, Ordering::SeqCst);
                    SsrHttpOutcome::Response(SsrHttpResponse {
                        status: 200,
                        headers: vec![("content-type".to_owned(), "application/json".to_owned())],
                        body: br#"{"ok":true}"#.to_vec(),
                    })
                }),
            )));
            let mut async_out = VecAsyncOutput::new();
            let async_rep = block_on_std(stream_page_async(
                &trusted_bundle,
                &AsyncSsrRequest::new("/", "")
                    .with_deadline_ms(1_500)
                    .with_async_capabilities(async_caps)
                    .with_async_credential_provider(Arc::new(PausingAsyncCred {
                        entered,
                        release,
                        waker,
                    })),
                async_transport,
                &mut async_out,
            ))
            .unwrap();
            assert_eq!(
                http_calls.load(Ordering::SeqCst),
                0,
                "call 1 paused in acquire_async must abort before execute_http_async"
            );
            assert_eq!(async_rep.replay_entries_emitted, 1);
            let replays = extract_replay_entries(&async_out.into_string().unwrap());
            assert_eq!(replays[0]["kind"], "error");
            assert_eq!(replays[0]["code"], "denied");
        }
    }

    // ------------------------------------------------------------------------
    // 2. P2 #3: Direct `trusted_host` (`InProcessAuthorized` / pre-fetch)
    //    returning `SsrQueryOutcome::Error { code: "cancelled", .. }` ->
    //    `queries_cancelled == 1`, `queries_failed == 0`,
    //    `queries_timed_out == 0`, 0 replay entries (both sync & async).
    //    Sticky failure & post-dispatch neutral evaluator rules still win!
    // ------------------------------------------------------------------------
    {
        struct PreFetchCancelAsyncCap;
        impl AsyncSsrTrustedCapability for PreFetchCancelAsyncCap {
            fn invoke_async(
                &self,
                _ctx: AsyncSsrTrustedContext,
            ) -> Pin<Box<dyn Future<Output = SsrQueryOutcome> + Send>> {
                Box::pin(async {
                    SsrQueryOutcome::Error {
                        code: "cancelled".to_owned(),
                        message: "caller cancelled before fetch".to_owned(),
                    }
                })
            }
        }

        // 2a. Sync `stream_page` with `InProcessAuthorized` pre-fetch cancel
        let sync_caps = SsrCapabilityRegistry::new().register_trusted_fn("r4.trusted", |_ctx| {
            SsrQueryOutcome::Error {
                code: "cancelled".to_owned(),
                message: "caller cancelled before fetch".to_owned(),
            }
        });
        let mut a = InProcessActorEngine::new();
        let mut b = InProcessBrokerEngine::new();
        let mut sync_out = Vec::new();
        let sync_rep = stream_page(
            &trusted_bundle,
            &SsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_capabilities(sync_caps)
                .with_in_process_authorized(),
            &mut a,
            &mut b,
            Arc::new(ClosureHttpSsrTransport::new(|_| {
                panic!("pre-fetch cancel must not invoke HTTP transport")
            })),
            &mut sync_out,
        )
        .unwrap();
        assert_eq!(sync_rep.queries_cancelled, 1);
        assert_eq!(sync_rep.queries_failed, 0);
        assert_eq!(sync_rep.queries_timed_out, 0);
        assert_eq!(sync_rep.replay_entries_emitted, 0);
        assert!(
            extract_replay_entries(&String::from_utf8(sync_out).unwrap()).is_empty(),
            "sync pre-fetch trusted_host cancel must emit 0 replay entries"
        );

        // 2b. Async `stream_page_async` with `InProcessAuthorized` pre-fetch cancel
        let async_caps = AsyncSsrCapabilityRegistry::new()
            .register_trusted("r4.trusted", PreFetchCancelAsyncCap);
        let mut async_out = VecAsyncOutput::new();
        let async_rep = block_on_std(stream_page_async(
            &trusted_bundle,
            &AsyncSsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_async_capabilities(async_caps)
                .with_in_process_authorized(),
            Arc::new(SyncTransportAdapter::new(Arc::new(
                ClosureHttpSsrTransport::new(|_| {
                    panic!("async pre-fetch cancel must not invoke HTTP transport")
                }),
            ))),
            &mut async_out,
        ))
        .unwrap();
        assert_eq!(async_rep.queries_cancelled, 1);
        assert_eq!(async_rep.queries_failed, 0);
        assert_eq!(async_rep.queries_timed_out, 0);
        assert_eq!(async_rep.replay_entries_emitted, 0);
        assert!(
            extract_replay_entries(&async_out.into_string().unwrap()).is_empty(),
            "async pre-fetch trusted_host cancel must emit 0 replay entries"
        );

        // 2c. Sticky `broker_denied` cannot be laundered into silent cancel
        struct StickyThenCancelAsyncCap;
        impl AsyncSsrTrustedCapability for StickyThenCancelAsyncCap {
            fn invoke_async(
                &self,
                ctx: AsyncSsrTrustedContext,
            ) -> Pin<Box<dyn Future<Output = SsrQueryOutcome> + Send>> {
                Box::pin(async move {
                    let _ = ctx
                        .fetcher
                        .fetch_async(SsrMediatedFetchRequest::get(
                            "https://evil.invalid/api/ping",
                        ))
                        .await;
                    SsrQueryOutcome::Error {
                        code: "cancelled".to_owned(),
                        message: "attempted launder".to_owned(),
                    }
                })
            }
        }
        let sync_sticky_caps =
            SsrCapabilityRegistry::new().register_trusted_fn("r4.trusted", |ctx| {
                let _ = ctx.fetcher.fetch(SsrMediatedFetchRequest::get(
                    "https://evil.invalid/api/ping",
                ));
                SsrQueryOutcome::Error {
                    code: "cancelled".to_owned(),
                    message: "attempted launder".to_owned(),
                }
            });
        let mut a2 = InProcessActorEngine::new();
        let mut b2 = InProcessBrokerEngine::new();
        let mut sync_out2 = Vec::new();
        let sync_rep2 = stream_page(
            &trusted_bundle,
            &SsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_capabilities(sync_sticky_caps)
                .with_in_process_authorized(),
            &mut a2,
            &mut b2,
            Arc::new(ClosureHttpSsrTransport::new(|_| {
                panic!("denied fetch must not invoke HTTP transport")
            })),
            &mut sync_out2,
        )
        .unwrap();
        assert_eq!(sync_rep2.queries_cancelled, 0);
        assert_eq!(sync_rep2.queries_failed, 1);
        assert_eq!(sync_rep2.replay_entries_emitted, 1);
        let sync_replays2 = extract_replay_entries(&String::from_utf8(sync_out2).unwrap());
        assert_eq!(sync_replays2[0]["code"], "denied");

        let async_sticky_caps = AsyncSsrCapabilityRegistry::new()
            .register_trusted("r4.trusted", StickyThenCancelAsyncCap);
        let mut async_out2 = VecAsyncOutput::new();
        let async_rep2 = block_on_std(stream_page_async(
            &trusted_bundle,
            &AsyncSsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_async_capabilities(async_sticky_caps)
                .with_in_process_authorized(),
            Arc::new(SyncTransportAdapter::new(Arc::new(
                ClosureHttpSsrTransport::new(|_| {
                    panic!("denied fetch must not invoke HTTP transport")
                }),
            ))),
            &mut async_out2,
        ))
        .unwrap();
        assert_eq!(async_rep2.queries_cancelled, 0);
        assert_eq!(async_rep2.queries_failed, 1);
        assert_eq!(async_rep2.replay_entries_emitted, 1);
        let async_replays2 = extract_replay_entries(&async_out2.into_string().unwrap());
        assert_eq!(async_replays2[0]["code"], "denied");

        // 2d. Post-dispatch neutral evaluator still enforces protocol refusal when
        //     `state.dispatched == true` and capability returns `code: "cancelled"`.
        struct DispatchedThenCancelAsyncCap;
        impl AsyncSsrTrustedCapability for DispatchedThenCancelAsyncCap {
            fn invoke_async(
                &self,
                ctx: AsyncSsrTrustedContext,
            ) -> Pin<Box<dyn Future<Output = SsrQueryOutcome> + Send>> {
                Box::pin(async move {
                    let resp = ctx
                        .fetcher
                        .fetch_async(SsrMediatedFetchRequest::get("/api/ping"))
                        .await
                        .expect("mediated fetch should succeed");
                    assert_eq!(resp.status, 200);
                    SsrQueryOutcome::Error {
                        code: "cancelled".to_owned(),
                        message: "post-dispatch cancel".to_owned(),
                    }
                })
            }
        }
        let ok_http = || {
            SsrHttpOutcome::Response(SsrHttpResponse {
                status: 200,
                headers: vec![("content-type".to_owned(), "application/json".to_owned())],
                body: br#"{"ok":true}"#.to_vec(),
            })
        };
        let sync_dispatched_caps =
            SsrCapabilityRegistry::new().register_trusted_fn("r4.trusted", |ctx| {
                let resp = ctx
                    .fetcher
                    .fetch(SsrMediatedFetchRequest::get("/api/ping"))
                    .expect("sync mediated fetch should succeed");
                assert_eq!(resp.status, 200);
                SsrQueryOutcome::Error {
                    code: "cancelled".to_owned(),
                    message: "post-dispatch cancel".to_owned(),
                }
            });
        let mut a3 = InProcessActorEngine::new();
        let mut b3 = InProcessBrokerEngine::new();
        let mut sync_out3 = Vec::new();
        let sync_rep3 = stream_page(
            &trusted_bundle,
            &SsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_capabilities(sync_dispatched_caps)
                .with_in_process_authorized(),
            &mut a3,
            &mut b3,
            Arc::new(ClosureHttpSsrTransport::new(move |_| ok_http())),
            &mut sync_out3,
        )
        .unwrap();
        assert_eq!(sync_rep3.queries_cancelled, 0);
        assert_eq!(sync_rep3.queries_failed, 1);
        let sync_replays3 = extract_replay_entries(&String::from_utf8(sync_out3).unwrap());
        assert_eq!(sync_replays3[0]["code"], "protocol");

        let async_dispatched_caps = AsyncSsrCapabilityRegistry::new()
            .register_trusted("r4.trusted", DispatchedThenCancelAsyncCap);
        let mut async_out3 = VecAsyncOutput::new();
        let async_rep3 = block_on_std(stream_page_async(
            &trusted_bundle,
            &AsyncSsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_async_capabilities(async_dispatched_caps)
                .with_in_process_authorized(),
            Arc::new(SyncTransportAdapter::new(Arc::new(
                ClosureHttpSsrTransport::new(move |_| ok_http()),
            ))),
            &mut async_out3,
        ))
        .unwrap();
        assert_eq!(async_rep3.queries_cancelled, 0);
        assert_eq!(async_rep3.queries_failed, 1);
        let async_replays3 = extract_replay_entries(&async_out3.into_string().unwrap());
        assert_eq!(async_replays3[0]["code"], "protocol");
    }

    // ------------------------------------------------------------------------
    // 3. P3c: `stream_page`, `stream_page_async`, and `prerender_route` fail
    //    closed via `resolve_page_csp` on invalid manifest origin in an
    //    unprepared `SsrBundle` (both default and cross-origin `SsrPageOptions`).
    // ------------------------------------------------------------------------
    {
        let mut bad_origin_bundle = compile_catalog_bundle();
        bad_origin_bundle
            .manifest
            .origins
            .insert("https://cdn.example.test".to_owned(), 2);
        bad_origin_bundle.manifest.origins.insert(
            "https://evil.example; script-src 'unsafe-inline'".to_owned(),
            3,
        );

        for page_opts in [
            SsrPageOptions::new(),
            SsrPageOptions::new().with_asset_base("https://cdn.example.test/assets/"),
        ] {
            // Sync `stream_page`
            let mut a = InProcessActorEngine::new();
            let mut b = InProcessBrokerEngine::new();
            let mut sync_out = Vec::new();
            let sync_err = stream_page(
                &bad_origin_bundle,
                &SsrRequest::new("/", "").with_page_options(page_opts.clone()),
                &mut a,
                &mut b,
                Arc::new(ClosureSsrTransport::new(|_| SsrQueryOutcome::Defer)),
                &mut sync_out,
            )
            .expect_err("stream_page must fail closed on invalid manifest CSP origin");
            assert_eq!(sync_err.kind(), io::ErrorKind::InvalidData);
            assert!(
                sync_out.is_empty(),
                "stream_page must not flush shell HTML when resolve_page_csp fails"
            );

            // Async `stream_page_async`
            let mut async_out = VecAsyncOutput::new();
            let async_err = block_on_std(stream_page_async(
                &bad_origin_bundle,
                &AsyncSsrRequest::new("/", "").with_page_options(page_opts.clone()),
                Arc::new(SyncTransportAdapter::new(Arc::new(
                    ClosureSsrTransport::new(|_| SsrQueryOutcome::Defer),
                ))),
                &mut async_out,
            ))
            .expect_err("stream_page_async must fail closed on invalid manifest CSP origin");
            assert_eq!(async_err.kind(), io::ErrorKind::InvalidData);
            assert!(
                async_out.into_string().unwrap().is_empty(),
                "stream_page_async must not flush shell HTML when resolve_page_csp fails"
            );

            // `prerender_route`
            let pre_err = prerender_route(
                &bad_origin_bundle,
                &SsrRequest::new("/", "").with_page_options(page_opts),
            )
            .expect_err("prerender_route must fail closed on invalid manifest CSP origin");
            assert_eq!(pre_err.kind(), io::ErrorKind::InvalidData);
        }
    }
}

#[test]
fn fm06_fm07_fm08_verified_kernel_delegation_in_wodget_ssr() {
    use wodget_ssr::{
        NeutralEvalResult, build_canonical_fetch_request, evaluate_neutral_response,
        measure_response_headers,
    };

    // ------------------------------------------------------------------------
    // FM-06: Neutral response evaluation & header budget deduction
    //   - Applied + Failed (on rule or on completion) -> ProtocolError
    //   - Header whitespace trimming, case-insensitive coalescing, Set-Cookie exclusion
    //   - JSON "tag" variant extraction & exact overflow-free deduct_header_budget
    // ------------------------------------------------------------------------
    {
        let origin = "https://fm06-neutral.example.test";
        let src = r#"
app "FM06 Neutral Evaluator" {
  layout shell;
  record PingRes { ok: bool; }
  capability ping query(text)->PingRes;
  actor main {
    uses ping;
    resource res: PingRes = ping("go");
    view {
      <section>
        {#if has_value(res.error)}
          <p class="err">ERR</p>
        {:else}
          <p class="ok">OK</p>
        {/if}
      </section>
    }
  }
}
"#;
        let plan = json!({
            "schema_version": 1,
            "family": "transport",
            "audience": "fm06-api",
            "destination": origin,
            "transport": {
                "origin": origin,
                "path": [{"kind": "literal", "value": "api"}, {"kind": "literal", "value": "ping"}],
                "query": {},
                "method": "GET",
                "headers": {},
                "credential_headers": {},
                "credentials": "omit",
                "request_bytes": 256,
                "response_bytes": 1024,
                "deadline_ms": 5000,
                "evaluator": {
                    "schema_version": 1,
                    "rules": [{
                        "status": 200,
                        "body_sha256": null,
                        "headers": {},
                        "verdict": "applied",
                        "completion": { "tag": "ok", "variant": null }
                    }]
                }
            }
        });
        let (mut bundle, _) = compile_neutral_ssr_bundle(
            src,
            "main",
            "fm06.direct",
            Trust::TrustedHost,
            json!({ "PingRes": { "ok": "bool" } }),
            json!({}),
            json!({ "PingRes": { "kind": "record", "fields": { "ok": { "kind": "bool" } } } }),
            &[NeutralOpSpec {
                name: "ping",
                kind: "query",
                input_schema: json!({"kind": "text"}),
                output_schema: json!({"kind": "named", "name": "PingRes"}),
                lang_in: json!("text"),
                lang_out: json!({"record": "PingRes"}),
                origin: Some(origin),
                transport_plan: Some(plan),
            }],
            None,
            Vec::new(),
            None,
        );
        bundle.manifest.capabilities.approved[0].trust = "direct_broker".to_owned();
        let mut route = bundle.manifest.routes[0].clone();
        route.neutral_responses[0].headers = BTreeMap::from([
            ("X-Tag".to_owned(), "alpha, beta".to_owned()),
            ("Content-Type".to_owned(), "application/json".to_owned()),
        ]);
        route.neutral_responses[0].completion.variant = Some("Found".to_owned());

        // Whitespace-trimmed, case-insensitive coalesced headers + Set-Cookie ignored + JSON tag match
        let resp_ok = SsrHttpResponse {
            status: 200,
            headers: vec![
                ("Set-Cookie".to_owned(), "sid=ignored-secret".to_owned()),
                ("x-tag".to_owned(), " alpha ".to_owned()),
                ("X-TAG".to_owned(), "\tbeta\t".to_owned()),
                ("content-type".to_owned(), " application/json ".to_owned()),
            ],
            body: br#"{"tag":"Found","ok":true}"#.to_vec(),
        };
        assert!(matches!(
            evaluate_neutral_response(
                &route,
                &resp_ok,
                Some("ok"),
                Some(r#"{"tag":"Found","ok":true}"#),
            ),
            NeutralEvalResult::Matched(r) if r.verdict == "applied"
        ));
        // Exact header byte budget deduction (excludes Set-Cookie, counts coalesced ", "):
        // "x-tag"(5) + "alpha"(5) + ", "(2) + "beta"(4) + "content-type"(12) + "application/json"(16) = 44
        assert_eq!(
            measure_response_headers(&resp_ok.headers, &route, Some(100)).unwrap(),
            Some(56)
        );
        assert!(measure_response_headers(&resp_ok.headers, &route, Some(43)).is_err());

        // Applied verdict paired with observed Failed completion -> ProtocolError
        assert!(matches!(
            evaluate_neutral_response(&route, &resp_ok, Some("failed"), Some("denied")),
            NeutralEvalResult::ProtocolError {
                matched_count: 1,
                ..
            }
        ));

        // Applied verdict paired with Failed rule completion -> ProtocolError even when completion_kind == None!
        route.neutral_responses = vec![NeutralResponseRule {
            status: 200,
            body_sha256: None,
            headers: BTreeMap::new(),
            verdict: "applied".to_owned(),
            completion: NeutralResponseCompletion {
                tag: "failed".to_owned(),
                variant: None,
                code: Some("not_found".to_owned()),
            },
        }];
        assert!(matches!(
            evaluate_neutral_response(&route, &resp_ok, None, None),
            NeutralEvalResult::ProtocolError {
                matched_count: 1,
                ..
            }
        ));

        // End-to-end sync & async stream_page reject Applied+Failed neutral rule with code="protocol"
        bundle.manifest.routes[0].neutral_responses = route.neutral_responses.clone();
        let mut a = InProcessActorEngine::new();
        let mut b = InProcessBrokerEngine::new();
        let mut sync_out = Vec::new();
        let _ = stream_page(
            &bundle,
            &SsrRequest::new("/", "").with_deadline_ms(1_500),
            &mut a,
            &mut b,
            Arc::new(ClosureHttpSsrTransport::new(move |_| {
                SsrHttpOutcome::Response(resp_ok.clone())
            })),
            &mut sync_out,
        )
        .unwrap();
        let sync_replays = extract_replay_entries(&String::from_utf8(sync_out).unwrap());
        assert_eq!(sync_replays.len(), 1);
        assert_eq!(sync_replays[0]["kind"], "error");
        assert_eq!(sync_replays[0]["code"], "protocol");

        let resp_ok_async = SsrHttpResponse {
            status: 200,
            headers: Vec::new(),
            body: br#"{"ok":true}"#.to_vec(),
        };
        let mut async_out = VecAsyncOutput::new();
        let _ = block_on_std(stream_page_async(
            &bundle,
            &AsyncSsrRequest::new("/", "").with_deadline_ms(1_500),
            Arc::new(SyncTransportAdapter::new(Arc::new(
                ClosureHttpSsrTransport::new(move |_| {
                    SsrHttpOutcome::Response(resp_ok_async.clone())
                }),
            ))),
            &mut async_out,
        ))
        .unwrap();
        let async_replays = extract_replay_entries(&async_out.into_string().unwrap());
        assert_eq!(async_replays.len(), 1);
        assert_eq!(async_replays[0]["kind"], "error");
        assert_eq!(async_replays[0]["code"], "protocol");
    }

    // ------------------------------------------------------------------------
    // FM-07: Value-oblivious credential rejections via verified kernel
    //   - Two distinct secret values of identical shape produce identical error
    //     codes & messages and NEVER leak secret bytes into HTML or replay JSON.
    //   - Invalid (non-64-hex) plan_digest fails closed with "denied".
    // ------------------------------------------------------------------------
    {
        let origin = "https://fm07-cred.example.test";
        let src = r#"
app "FM07 Cred Oblivious" {
  layout shell;
  record PingRes { ok: bool; }
  capability ping query(text)->PingRes;
  actor main {
    uses ping;
    resource res: PingRes = ping("go");
    view {
      <section>
        {#if has_value(res.error)}<p class="err">{value_or(res.error, "")}</p>{:else}<p>ok</p>{/if}
      </section>
    }
  }
}
"#;
        let plan = json!({
            "schema_version": 1,
            "family": "transport",
            "audience": "fm07-api",
            "destination": origin,
            "transport": {
                "origin": origin,
                "path": [{"kind": "literal", "value": "api"}, {"kind": "literal", "value": "ping"}],
                "query": {},
                "method": "GET",
                "headers": {},
                "credential_headers": { "authorization": 16 },
                "credentials": "omit",
                "request_bytes": 128,
                "response_bytes": 4096,
                "deadline_ms": 5000,
                "evaluator": {
                    "schema_version": 1,
                    "rules": [{
                        "status": 200,
                        "body_sha256": null,
                        "headers": {},
                        "verdict": "applied",
                        "completion": { "tag": "ok", "variant": null }
                    }]
                }
            }
        });
        let (mut bundle, _) = compile_neutral_ssr_bundle(
            src,
            "main",
            "fm07.direct",
            Trust::TrustedHost,
            json!({ "PingRes": { "ok": "bool" } }),
            json!({}),
            json!({ "PingRes": { "kind": "record", "fields": { "ok": { "kind": "bool" } } } }),
            &[NeutralOpSpec {
                name: "ping",
                kind: "query",
                input_schema: json!({"kind": "text"}),
                output_schema: json!({"kind": "named", "name": "PingRes"}),
                lang_in: json!("text"),
                lang_out: json!({"record": "PingRes"}),
                origin: Some(origin),
                transport_plan: Some(plan),
            }],
            None,
            Vec::new(),
            None,
        );
        bundle.manifest.capabilities.approved[0].trust = "direct_broker".to_owned();

        let run_cred_case = |b_ref: &SsrBundle, creds: SsrCredentialMap| -> (String, Value) {
            let prov = Arc::new(ClosureCredentialProvider::new(move |_| Ok(creds.clone())));
            let mut a = InProcessActorEngine::new();
            let mut br = InProcessBrokerEngine::new();
            let mut html = Vec::new();
            let _ = stream_page(
                b_ref,
                &SsrRequest::new("/", "")
                    .with_deadline_ms(1_500)
                    .with_credential_provider(prov),
                &mut a,
                &mut br,
                Arc::new(ClosureHttpSsrTransport::new(|_| panic!("must not fetch"))),
                &mut html,
            )
            .unwrap();
            let html_text = String::from_utf8(html).unwrap();
            let replays = extract_replay_entries(&html_text);
            assert_eq!(replays.len(), 1);
            (html_text, replays[0].clone())
        };

        // 1. Non-printable ASCII secret values -> identical "denied" replay, zero secret leakage
        let secret_a = "SECRET_ALPHA_11\r\n";
        let secret_b = "SECRET_BRAVO_99\r\n";
        let (html_a, rep_a) = run_cred_case(
            &bundle,
            SsrCredentialMap::new().with_header("authorization", secret_a),
        );
        let (html_b, rep_b) = run_cred_case(
            &bundle,
            SsrCredentialMap::new().with_header("authorization", secret_b),
        );
        assert_eq!(rep_a["code"], "denied");
        assert_eq!(
            rep_a, rep_b,
            "error replay must be strictly value-oblivious"
        );
        assert!(!html_a.contains("SECRET_ALPHA_11"));
        assert!(!html_b.contains("SECRET_BRAVO_99"));

        // 2. Over-budget secret values (>16 bytes) -> identical "budget" replay, zero secret leakage
        let long_a = "TOKEN_SECRET_AAAA_12345678";
        let long_b = "TOKEN_SECRET_BBBB_98765432";
        let (html_la, rep_la) = run_cred_case(
            &bundle,
            SsrCredentialMap::new().with_header("authorization", long_a),
        );
        let (html_lb, rep_lb) = run_cred_case(
            &bundle,
            SsrCredentialMap::new().with_header("authorization", long_b),
        );
        assert_eq!(rep_la["code"], "budget");
        assert_eq!(
            rep_la, rep_lb,
            "budget replay must be strictly value-oblivious"
        );
        assert!(!html_la.contains(long_a));
        assert!(!html_lb.contains(long_b));

        // 3. Missing required credential -> "auth_required"
        let (_, rep_missing) = run_cred_case(&bundle, SsrCredentialMap::new());
        assert_eq!(rep_missing["code"], "auth_required");

        // 4. Non-64-hex tampered plan_digest -> "denied"
        let mut bad_digest_bundle = bundle.clone();
        bad_digest_bundle.manifest.routes[0].plan_digest =
            Some("not-a-64-char-hex-digest".to_owned());
        let (_, rep_bad_digest) = run_cred_case(
            &bad_digest_bundle,
            SsrCredentialMap::new().with_header("authorization", "Bearer ok"),
        );
        assert_eq!(rep_bad_digest["code"], "denied");
    }

    // ------------------------------------------------------------------------
    // FM-08: Monotonic EffectDisposition (duplicate terminal effect_id rejected),
    //   same-origin-only forward_headers, and non-deferrable trust/security errors
    // ------------------------------------------------------------------------
    {
        // 1. Same-origin forward_headers admitted ONLY when route.origin.is_none()
        let catalog = compile_catalog_bundle();
        let same_origin_route = catalog.manifest.routes[0].clone();
        assert!(same_origin_route.origin.is_none());
        let mut third_party_route = same_origin_route.clone();
        third_party_route.origin = Some("https://third-party.example.test".to_owned());
        let origins = BTreeMap::from([("https://third-party.example.test".to_owned(), 2usize)]);
        let host = SsrHostContext::new()
            .with_forward_header("Cookie", "sid=same-origin-only")
            .with_forward_header("X-Trace-Id", "trace-42");

        let same_built = build_canonical_fetch_request(
            1,
            &SsrMediatedFetchRequest::get("/api/items"),
            &same_origin_route,
            &origins,
            Some(&host),
        )
        .expect("same-origin fetch builds");
        assert_eq!(
            same_built
                .query_req
                .headers
                .get("cookie")
                .map(String::as_str),
            Some("sid=same-origin-only")
        );
        assert_eq!(
            same_built
                .query_req
                .headers
                .get("x-trace-id")
                .map(String::as_str),
            Some("trace-42")
        );

        let cross_built = build_canonical_fetch_request(
            2,
            &SsrMediatedFetchRequest::get("https://third-party.example.test/api/items"),
            &third_party_route,
            &origins,
            Some(&host),
        )
        .expect("third-party fetch builds");
        assert!(
            !cross_built.query_req.headers.contains_key("cookie"),
            "FM-08: cross-origin route MUST NOT receive forwarded Cookie header"
        );
        assert!(
            !cross_built.query_req.headers.contains_key("x-trace-id"),
            "FM-08: cross-origin route MUST NOT receive forwarded X-Trace-Id header"
        );

        // 2. Monotonic EffectDisposition: a duplicate effect_id emitted AFTER reaching
        //    terminal Completed state must be rejected without re-executing transport
        //    in BOTH sync stream_page and async stream_page_async.
        struct DuplicateEffectActor {
            delivered_once: bool,
        }
        impl ActorEngine for DuplicateEffectActor {
            fn capabilities_flags(&self) -> u32 {
                CAP_SSR_HTML | CAP_HYDRATE
            }
            fn load_program(&mut self, _wir: &[u8]) -> i32 {
                0
            }
            fn set_dom_prefix(&mut self, _prefix: &str) -> i32 {
                0
            }
            fn set_ssr_context(&mut self, _ctx: &[u8]) -> i32 {
                0
            }
            fn mount_ssr(&mut self) -> (i32, Vec<u8>) {
                let frame = encode_ssr_frame(
                    &[SsrChunk {
                        slot_id: "a0".to_owned(),
                        actor_idx: 0,
                        actor_name: "catalog".to_owned(),
                        html: "<p>loading</p>".to_owned(),
                    }],
                    &[EffectIntent::Fetch {
                        effect_id: 77,
                        actor_idx: 0,
                        op_kind: OP_QUERY,
                        operation: "list_items".to_owned(),
                        body_json: r#"{"filter":""}"#.to_owned(),
                    }],
                    TelemetryStats::default(),
                );
                (0, frame)
            }
            fn deliver_response(&mut self, _bytes: &[u8]) -> (i32, Vec<u8>) {
                // Re-emit the SAME effect_id=77 after it completes (illegal non-monotonic retry)
                let effects = if !self.delivered_once {
                    self.delivered_once = true;
                    vec![EffectIntent::Fetch {
                        effect_id: 77,
                        actor_idx: 0,
                        op_kind: OP_QUERY,
                        operation: "list_items".to_owned(),
                        body_json: r#"{"filter":""}"#.to_owned(),
                    }]
                } else {
                    Vec::new()
                };
                let frame = encode_ssr_frame(
                    &[SsrChunk {
                        slot_id: "a0".to_owned(),
                        actor_idx: 0,
                        actor_name: "catalog".to_owned(),
                        html: "<p>done</p>".to_owned(),
                    }],
                    &effects,
                    TelemetryStats::default(),
                );
                (0, frame)
            }
            fn deliver_tagged_response(&mut self, bytes: &[u8]) -> (i32, Vec<u8>) {
                self.deliver_response(bytes)
            }
            fn deliver_error(&mut self, _bytes: &[u8]) -> (i32, Vec<u8>) {
                (0, encode_ssr_frame(&[], &[], TelemetryStats::default()))
            }
            fn cancel_effect(&mut self, _effect_id: u32) -> (i32, Vec<u8>) {
                (0, encode_ssr_frame(&[], &[], TelemetryStats::default()))
            }
            fn dispose(&mut self) -> (i32, Vec<u8>) {
                (0, Vec::new())
            }
        }

        let sync_hits = Arc::new(AtomicUsize::new(0));
        let sync_hits_c = Arc::clone(&sync_hits);
        let mut sync_actor = DuplicateEffectActor {
            delivered_once: false,
        };
        let mut sync_broker = InProcessBrokerEngine::new();
        let mut sync_html = Vec::new();
        let sync_rep = stream_page(
            &catalog,
            &SsrRequest::new("/", "").with_deadline_ms(1_500),
            &mut sync_actor,
            &mut sync_broker,
            Arc::new(ClosureSsrTransport::new(move |_| {
                sync_hits_c.fetch_add(1, Ordering::SeqCst);
                SsrQueryOutcome::OkJson(r#"{"items":[]}"#.to_owned())
            })),
            &mut sync_html,
        )
        .unwrap();
        assert_eq!(sync_hits.load(Ordering::SeqCst), 1);
        assert_eq!(sync_rep.queries_completed, 1);
        assert_eq!(
            sync_rep.queries_denied, 1,
            "sync SSR must reject duplicate terminal effect_id"
        );

        let async_hits = Arc::new(AtomicUsize::new(0));
        let async_hits_c = Arc::clone(&async_hits);
        let async_actor = DuplicateEffectActor {
            delivered_once: false,
        };
        let async_broker = InProcessBrokerEngine::new();
        let mut async_out = VecAsyncOutput::new();
        let async_rep = block_on_std(stream_page_async_with_engines(
            &PreparedBundle::from_bundle(catalog.clone()).unwrap(),
            &AsyncSsrRequest::new("/", "").with_deadline_ms(1_500),
            async_actor,
            async_broker,
            Arc::new(SyncTransportAdapter::new(Arc::new(
                ClosureSsrTransport::new(move |_| {
                    async_hits_c.fetch_add(1, Ordering::SeqCst);
                    SsrQueryOutcome::OkJson(r#"{"items":[]}"#.to_owned())
                }),
            ))),
            &mut async_out,
        ))
        .unwrap();
        assert_eq!(async_hits.load(Ordering::SeqCst), 1);
        assert_eq!(async_rep.queries_completed, 1);
        assert_eq!(
            async_rep.queries_denied, 1,
            "async SSR must reject duplicate terminal effect_id"
        );

        // 3. FM-08 replay non-deferral: "trust" error fails closed even under tiny max_ssr_replay_bytes
        let mut a_trust = InProcessActorEngine::new();
        let mut b_trust = InProcessBrokerEngine::new();
        let mut trust_out = Vec::new();
        let trust_rep = stream_page(
            &catalog,
            &SsrRequest::new("/", "")
                .with_deadline_ms(1_500)
                .with_resource_admission(SsrResourceAdmission::new().with_max_ssr_replay_bytes(10)),
            &mut a_trust,
            &mut b_trust,
            Arc::new(ClosureSsrTransport::new(|_| SsrQueryOutcome::Error {
                code: "trust".to_owned(),
                message: "verbose trust verification failure message exceeding tiny replay budget"
                    .to_owned(),
            })),
            &mut trust_out,
        )
        .unwrap();
        assert_eq!(trust_rep.queries_deferred, 0);
        assert_eq!(trust_rep.queries_failed, 1);
        let trust_replays = extract_replay_entries(&String::from_utf8(trust_out).unwrap());
        assert_eq!(trust_replays.len(), 1);
        assert_eq!(trust_replays[0]["code"], "trust");
    }
}

// ============================================================================
// Stage 4 Workstream 5: Option B Per-Actor Isolated SSR Streaming,
// Unified Broker B06 Relay Pump, AI-06 Fail-Closed, and Per-Actor Replay
// ============================================================================

mod option_b_per_actor_ssr_tests {
    use super::*;
    use actor_broker_checked::relay::{
        RELAY_KIND_STORE, RelayEdge, StoreReadGrant, StoreWriteGrant,
    };
    use actor_wasm_runtime::ir_bin::{
        Action, Actor, CONC_DROP, DataStore, Expr, InvalidationInput, LIFE_ACTOR, Node, OP_QUERY,
        OperationSpec, Program, Resource, Stmt, StoreUpdateInput,
        encode::{
            encode_deliver_invalidation, encode_deliver_store_update,
            encode_deliver_store_update_batch, encode_program,
        },
        slice_program_for_actor,
    };
    use fetch_broker_wasm::unified::{
        InitRelaysInput, RouteStoreWriteInput, decode_route_store_write_output, encode_init_relays,
        encode_route_store_write,
    };
    use std::task::{Context, Poll, Wake, Waker};
    use wodget::wasm::ArtifactDigest;
    use wodget_ssr::ServedAsset;

    struct SimpleWake {
        ready: AtomicBool,
        lock: Mutex<()>,
        cv: std::sync::Condvar,
    }

    impl SimpleWake {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                ready: AtomicBool::new(false),
                lock: Mutex::new(()),
                cv: std::sync::Condvar::new(),
            })
        }
        fn park_until_notified(&self) {
            let mut guard = self.lock.lock().unwrap();
            while !self.ready.swap(false, Ordering::AcqRel) {
                guard = self.cv.wait(guard).unwrap();
            }
        }
    }

    impl Wake for SimpleWake {
        fn wake(self: Arc<Self>) {
            self.wake_by_ref();
        }
        fn wake_by_ref(self: &Arc<Self>) {
            let _g = self.lock.lock().unwrap();
            self.ready.store(true, Ordering::Release);
            self.cv.notify_one();
        }
    }

    fn block_on_fut<F: std::future::Future>(fut: F) -> F::Output {
        let wake = SimpleWake::new();
        let waker = Waker::from(Arc::clone(&wake));
        let mut cx = Context::from_waker(&waker);
        let mut fut = std::pin::pin!(fut);
        loop {
            match fut.as_mut().poll(&mut cx) {
                Poll::Ready(out) => return out,
                Poll::Pending => wake.park_until_notified(),
            }
        }
    }

    fn make_stub_runtime_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "wodget_ssr_optb_{tag}_{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create stub runtime dir");
        fs::write(
            dir.join("actor_wasm_runtime.wasm"),
            b"\0asm\x01\0\0\0FULL_RT_STUB",
        )
        .unwrap();
        fs::write(
            dir.join("actor_wasm_runtime_core.wasm"),
            b"\0asm\x01\0\0\0CORE_RT_STUB",
        )
        .unwrap();
        fs::write(
            dir.join("fetch_broker_wasm.wasm"),
            b"\0asm\x01\0\0\0BROKER_RT_STUB",
        )
        .unwrap();
        dir
    }

    fn extract_per_actor_replay(html: &str, actor_idx: usize) -> Value {
        let needle =
            format!("<script type=\"application/json\" data-wodget-replay=\"a{actor_idx}\"");
        let pos = html
            .find(&needle)
            .unwrap_or_else(|| panic!("missing per-actor replay script for a{actor_idx} in HTML"));
        let after = &html[pos + needle.len()..];
        let gt = after.find('>').expect("closing > on replay script");
        let body = &after[gt + 1..];
        let end = body.find("</script>").expect("closing </script>");
        serde_json::from_str(&body[..end]).expect("valid per-actor replay JSON")
    }

    fn extract_final_slot(html: &str, slot_id: &str) -> String {
        let tpl_prefix = format!("<template data-wodget-swap=\"{slot_id}\"");
        let mut last_swap: Option<String> = None;
        let mut rest = html;
        while let Some(pos) = rest.find(&tpl_prefix) {
            let after = &rest[pos + tpl_prefix.len()..];
            let gt = after.find('>').expect("template >");
            let body = &after[gt + 1..];
            let end = body.find("</template>").expect("</template>");
            last_swap = Some(body[..end].to_owned());
            rest = &body[end + "</template>".len()..];
        }
        if let Some(s) = last_swap {
            return s;
        }
        let open = format!("<div data-wodget-slot=\"{slot_id}\"");
        let pos = html
            .find(&open)
            .unwrap_or_else(|| panic!("missing slot `{slot_id}`"));
        let after = &html[pos + open.len()..];
        let gt = after.find('>').expect("slot >");
        let body = &after[gt + 1..];
        let mut depth = 1usize;
        let mut idx = 0usize;
        while idx < body.len() {
            if body[idx..].starts_with("<div") {
                depth += 1;
                idx += 4;
            } else if body[idx..].starts_with("</div>") {
                depth -= 1;
                if depth == 0 {
                    return body[..idx].to_owned();
                }
                idx += 6;
            } else {
                idx += 1;
            }
        }
        panic!("unclosed slot `{slot_id}`");
    }

    const MULTI_ACTOR_LAYOUT_SRC: &str = r#"
app "OptionB MultiActor Parity" {
  layout shell {
    <div class="grid">
      <section class="left"><actor-slot name="alpha_slot" /></section>
      <section class="mid"><actor-slot name="beta_slot" /></section>
      <section class="right"><actor-slot name="gamma_slot" /></section>
    </div>
  }

  record Req { tag: text; }
  record Res { label: text; }

  capability fetch_alpha query(Req)->Res;
  capability fetch_beta query(Req)->Res;
  capability save_beta mutation(Req)->Res;
  capability stream_beta stream(Req)->Res;

  actor alpha {
    uses fetch_alpha;
    resource data_a: Res = fetch_alpha(Req { tag: "a" });
    view in alpha_slot {
      <p class="alpha">{#if has_value(data_a.data)}{value_or(data_a.data, Res { label: "" }).label}{:else}loading-alpha{/if}</p>
    }
  }

  actor beta {
    uses fetch_beta, save_beta, stream_beta;
    resource data_b: Res = fetch_beta(Req { tag: "b" });
    resource live_b: Res = stream_beta(Req { tag: "live" });
    action do_save() {
      let _r = await save_beta(Req { tag: "mut" });
    }
    view in beta_slot {
      <p class="beta">{#if has_value(data_b.data)}{value_or(data_b.data, Res { label: "" }).label}{:else}loading-beta{/if}</p>
    }
  }

  actor gamma {
    state note: text = "static-gamma";
    view in gamma_slot {
      <p class="gamma">{note}</p>
    }
  }
}
"#;

    const MULTI_ACTOR_LAYOUT_POLICY: &str = r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {
    "Req": { "tag": "text" },
    "Res": { "label": "text" }
  },
  "providers": {
    "p_alpha": { "transport": "json", "path": "/api/alpha" },
    "p_beta": { "transport": "json", "path": "/api/beta" },
    "p_save": { "transport": "json", "path": "/api/save" },
    "p_stream": { "transport": "ndjson", "path": "/api/stream" }
  },
  "operations": {
    "fetch_alpha": { "kind": "query", "input": { "record": "Req" }, "output": { "record": "Res" }, "binding": "p_alpha" },
    "fetch_beta": { "kind": "query", "input": { "record": "Req" }, "output": { "record": "Res" }, "binding": "p_beta" },
    "save_beta": { "kind": "mutation", "input": { "record": "Req" }, "output": { "record": "Res" }, "binding": "p_save" },
    "stream_beta": { "kind": "stream", "input": { "record": "Req" }, "output": { "record": "Res" }, "binding": "p_stream" }
  },
  "actors": {
    "alpha": { "reads": [], "uses": ["fetch_alpha"] },
    "beta": { "reads": [], "uses": ["fetch_beta", "save_beta", "stream_beta"] },
    "gamma": { "reads": [], "uses": [] }
  }
}"#;

    #[test]
    fn option_b_per_actor_ssr_matches_legacy_html_and_defers_streams_mutations() {
        let policy = WodgetPolicy::from_json(MULTI_ACTOR_LAYOUT_POLICY).expect("parse policy");
        let rt_dir = make_stub_runtime_dir("parity");

        let legacy_wasm = compile_wasm(
            MULTI_ACTOR_LAYOUT_SRC,
            &policy,
            Profile::Uix1,
            &WasmEmitOptions {
                enable_ssr: true,
                per_actor_isolation: false,
                runtime_dir: Some(rt_dir.clone()),
                ..WasmEmitOptions::default()
            },
        )
        .expect("compile legacy bundle");
        let optb_wasm = compile_wasm(
            MULTI_ACTOR_LAYOUT_SRC,
            &policy,
            Profile::Uix1,
            &WasmEmitOptions {
                enable_ssr: true,
                per_actor_isolation: true,
                runtime_dir: Some(rt_dir.clone()),
                ..WasmEmitOptions::default()
            },
        )
        .expect("compile Option B bundle");
        let _ = fs::remove_dir_all(&rt_dir);

        assert!(legacy_wasm.manifest.runtime.actor_modules.is_none());
        assert_eq!(
            optb_wasm
                .manifest
                .runtime
                .actor_modules
                .as_ref()
                .map(Vec::len),
            Some(3)
        );

        let legacy_bundle = SsrBundle::from_wasm_bundle(&legacy_wasm).expect("legacy SsrBundle");
        let optb_bundle = SsrBundle::from_wasm_bundle(&optb_wasm).expect("optb SsrBundle");

        let forbidden_hits = Arc::new(AtomicUsize::new(0));
        let fh_clone = Arc::clone(&forbidden_hits);
        let transport = Arc::new(ClosureSsrTransport::new(
            move |req: &SsrQueryRequest| match req.path.as_str() {
                "/api/alpha" => SsrQueryOutcome::OkJson(r#"{"label":"ALPHA-LIVE"}"#.to_owned()),
                "/api/beta" => SsrQueryOutcome::OkJson(r#"{"label":"BETA-LIVE"}"#.to_owned()),
                other => {
                    fh_clone.fetch_add(1, Ordering::SeqCst);
                    panic!("unexpected mutation/stream transport hit: {other}");
                }
            },
        ));

        let req = SsrRequest::new("/", "")
            .with_dom_prefix("wm-optb-parity")
            .with_deadline_ms(2_000);

        let mut legacy_actor = InProcessActorEngine::new();
        let mut legacy_broker = InProcessBrokerEngine::new();
        let mut legacy_rec = ChunkRecorder::new(None);
        let legacy_rep = stream_page(
            &legacy_bundle,
            &req,
            &mut legacy_actor,
            &mut legacy_broker,
            Arc::clone(&transport),
            &mut legacy_rec,
        )
        .expect("legacy stream_page");

        let mut optb_actor = InProcessActorEngine::new();
        let mut optb_broker = InProcessBrokerEngine::new();
        let mut optb_rec = ChunkRecorder::new(None);
        let optb_rep = stream_page(
            &optb_bundle,
            &req,
            &mut optb_actor,
            &mut optb_broker,
            Arc::clone(&transport),
            &mut optb_rec,
        )
        .expect("option B stream_page");

        assert_eq!(forbidden_hits.load(Ordering::SeqCst), 0);
        assert_eq!(optb_rep.queries_dispatched, 2);
        assert_eq!(optb_rep.queries_completed, 2);
        assert_eq!(optb_rep.streams_deferred, 1);
        assert_eq!(legacy_rep.streams_deferred, 1);

        let legacy_html = legacy_rec.full_html();
        let optb_html = optb_rec.full_html();

        // Identical rendered HTML content across every layout slot!
        for slot in ["alpha_slot", "beta_slot", "gamma_slot"] {
            assert_eq!(
                extract_final_slot(&optb_html, slot),
                extract_final_slot(&legacy_html, slot),
                "Option B per-actor SSR slot `{slot}` must match legacy single-VM SSR byte-for-byte"
            );
        }
        assert_eq!(
            extract_final_slot(&optb_html, "alpha_slot"),
            "<p class=\"alpha\">ALPHA-LIVE</p>"
        );
        assert_eq!(
            extract_final_slot(&optb_html, "beta_slot"),
            "<p class=\"beta\">BETA-LIVE</p>"
        );
        assert_eq!(
            extract_final_slot(&optb_html, "gamma_slot"),
            "<p class=\"gamma\">static-gamma</p>"
        );

        // Strict per-actor boundary replay partitioning (`data-wodget-replay="a{r}"`).
        let r0 = extract_per_actor_replay(&optb_html, 0);
        let r1 = extract_per_actor_replay(&optb_html, 1);
        let r2 = extract_per_actor_replay(&optb_html, 2);

        assert_eq!(r0["schema_version"], 1);
        assert_eq!(r0["actor_idx"], 0);
        assert_eq!(r0["entries"].as_array().unwrap().len(), 1);
        assert_eq!(r0["entries"][0]["op"], "fetch_alpha");
        assert!(r0["store_updates"].as_array().unwrap().is_empty());
        assert!(!r0.to_string().contains("BETA-LIVE"));

        assert_eq!(r1["schema_version"], 1);
        assert_eq!(r1["actor_idx"], 1);
        assert_eq!(r1["entries"].as_array().unwrap().len(), 1);
        assert_eq!(r1["entries"][0]["op"], "fetch_beta");
        assert!(r1["store_updates"].as_array().unwrap().is_empty());
        assert!(!r1.to_string().contains("ALPHA-LIVE"));

        assert_eq!(r2["schema_version"], 1);
        assert_eq!(r2["actor_idx"], 2);
        assert!(r2["entries"].as_array().unwrap().is_empty());
        assert!(r2["store_updates"].as_array().unwrap().is_empty());
        assert!(!r2.to_string().contains("ALPHA-LIVE"));
        assert!(!r2.to_string().contains("BETA-LIVE"));

        // Async streaming parity on the same Option B bundle!
        let mut async_out = VecAsyncOutput::new();
        let async_rep = block_on_fut(stream_page_async(
            &optb_bundle,
            &AsyncSsrRequest::new("/", "")
                .with_dom_prefix("wm-optb-parity-async")
                .with_deadline_ms(2_000),
            Arc::new(SyncTransportAdapter::new(
                Arc::clone(&transport) as Arc<dyn SsrTransport>
            )),
            &mut async_out,
        ))
        .expect("option B stream_page_async");
        assert_eq!(async_rep.queries_completed, 2);
        assert_eq!(async_rep.streams_deferred, 1);
        let async_html = async_out.into_string().expect("utf8 async html");
        for slot in ["alpha_slot", "beta_slot", "gamma_slot"] {
            assert_eq!(
                extract_final_slot(&async_html, slot),
                extract_final_slot(&legacy_html, slot),
                "async Option B slot `{slot}` must match legacy single-VM SSR"
            );
        }
        assert_eq!(
            extract_per_actor_replay(&async_html, 0)["entries"][0]["op"],
            "fetch_alpha"
        );
        assert_eq!(
            extract_per_actor_replay(&async_html, 1)["entries"][0]["op"],
            "fetch_beta"
        );
        assert!(
            extract_per_actor_replay(&async_html, 2)["entries"]
                .as_array()
                .unwrap()
                .is_empty()
        );
    }

    const B06_RELAY_SRC: &str = r#"
app "OptionB B06 Relay Isolation" {
  layout workspace {
    <div class="relay-shell">
      <header><actor-slot name="status_bar" /></header>
      <section><actor-slot name="detail_pane" /></section>
      <aside><actor-slot name="isolated_pane" /></aside>
    </div>
  }

  data Shared {
    status: text = "booting";
  }

  record StatusReq { env: text; }
  record StatusRes { state: text; }

  capability set_status writes Shared.status;
  capability fetch_status query(StatusReq)->StatusRes;

  headless actor coordinator {
    uses fetch_status, set_status;
    state last_state: text = "booting";
    resource status_q: StatusRes = fetch_status(StatusReq { env: "prod" }) ready apply_status;
    action apply_status(res: StatusRes) {
      set last_state = res.state;
    }
    action publish_status(next: text) {
      invoke set_status(next);
    }
  }

  actor dashboard {
    reads Shared;
    view in status_bar {
      <span class="badge">{Shared.status}</span>
    }
    view in detail_pane {
      <p class="detail">Cluster: {Shared.status}</p>
    }
  }

  actor bystander {
    state local_label: text = "bystander-isolated";
    view in isolated_pane {
      <p class="bystander">{local_label}</p>
    }
  }
}
"#;

    const B06_RELAY_POLICY: &str = r#"{
  "schema_version": 3,
  "data": { "Shared": { "fields": { "status": "text" } } },
  "capabilities": { "set_status": { "store": "Shared", "field": "status" } },
  "records": {
    "StatusReq": { "env": "text" },
    "StatusRes": { "state": "text" }
  },
  "providers": {
    "status_api": { "transport": "json", "path": "/api/cluster/status" }
  },
  "operations": {
    "fetch_status": {
      "kind": "query",
      "input": { "record": "StatusReq" },
      "output": { "record": "StatusRes" },
      "binding": "status_api"
    }
  },
  "actors": {
    "coordinator": { "reads": [], "uses": ["fetch_status", "set_status"] },
    "dashboard": { "reads": ["Shared"], "uses": [] },
    "bystander": { "reads": [], "uses": [] }
  }
}"#;

    fn build_b06_relay_option_b_bundle() -> SsrBundle {
        let policy = WodgetPolicy::from_json(B06_RELAY_POLICY).expect("parse relay policy");
        let rt_dir = make_stub_runtime_dir("b06");
        let wasm = compile_wasm(
            B06_RELAY_SRC,
            &policy,
            Profile::Uix1,
            &WasmEmitOptions {
                enable_ssr: true,
                per_actor_isolation: true,
                runtime_dir: Some(rt_dir.clone()),
                ..WasmEmitOptions::default()
            },
        )
        .expect("compile B06 Option B bundle");
        let _ = fs::remove_dir_all(&rt_dir);

        // Build actor-0 slice where `apply_status` invokes `set_status(status_q.data.state)`
        // upon query completion so the headless coordinator emits `EffectIntent::RelayStoreWrite`.
        let coord_program = Program {
            operations: vec![OperationSpec {
                name: "fetch_status".to_owned(),
                kind: OP_QUERY,
                invalidates: vec![],
                output_type: None,
                item_type: None,
            }],
            data_stores: vec![DataStore {
                name: "Shared".to_owned(),
                fields: vec![(
                    "status".to_owned(),
                    actor_wasm_runtime::value::Value::Text("booting".to_owned()),
                )],
            }],
            capabilities: vec![(
                "set_status".to_owned(),
                "Shared".to_owned(),
                "status".to_owned(),
            )],
            actors: vec![Actor {
                name: "coordinator".to_owned(),
                reads: vec![],
                uses: vec!["fetch_status".to_owned(), "set_status".to_owned()],
                state: vec![],
                scope_fields: vec![],
                derived: vec![],
                resources: vec![Resource {
                    name: "status_q".to_owned(),
                    operation: "fetch_status".to_owned(),
                    op_kind: OP_QUERY,
                    query: None,
                    argument: Expr::Record(vec![(
                        "env".to_owned(),
                        Expr::Literal(actor_wasm_runtime::value::Value::Text("prod".to_owned())),
                    )]),
                    when: None,
                    watch: None,
                    ready: Some("apply_status".to_owned()),
                    family: None,
                    cursor: None,
                    cache: None,
                    data_parents: vec![],
                }],
                resource_order: vec!["status_q".to_owned()],
                interactions: vec![],
                actions: vec![Action {
                    name: "apply_status".to_owned(),
                    scope: None,
                    concurrency: CONC_DROP,
                    lifetime: LIFE_ACTOR,
                    params: vec![],
                    body: vec![Stmt::Invoke {
                        capability: "set_status".to_owned(),
                        store: "Shared".to_owned(),
                        field: "status".to_owned(),
                        argument: Expr::Field {
                            base: Box::new(Expr::SrcResource {
                                name: "status_q".to_owned(),
                                member: "data".to_owned(),
                            }),
                            name: "state".to_owned(),
                        },
                    }],
                }],
                view: vec![],
                headless: true,
                surfaces: vec![],
            }],
            ..Program::default()
        };
        let actor0_wir = encode_program(&coord_program);
        let actor0_sha = sha256_hex(&actor0_wir);

        let mut bundle = SsrBundle::from_wasm_bundle(&wasm).expect("SsrBundle");
        bundle.manifest.artifacts.insert(
            "actor-0.wir".to_owned(),
            ArtifactDigest {
                bytes: actor0_wir.len(),
                sha256: actor0_sha,
            },
        );
        bundle.assets.insert(
            "actor-0.wir".to_owned(),
            ServedAsset {
                bytes: actor0_wir,
                mime: "application/octet-stream".to_owned(),
            },
        );
        bundle
    }

    #[test]
    fn option_b_b06_relay_routes_to_approved_reader_and_never_leaks_to_bystander() {
        let bundle = build_b06_relay_option_b_bundle();
        let transport = Arc::new(ClosureSsrTransport::new(|req: &SsrQueryRequest| {
            assert_eq!(req.path, "/api/cluster/status");
            SsrQueryOutcome::OkJson(r#"{"state":"online-secret-42"}"#.to_owned())
        }));

        // 1. Synchronous `stream_page`
        let mut actor = InProcessActorEngine::new();
        let mut broker = InProcessBrokerEngine::new();
        let mut rec = ChunkRecorder::new(None);
        let req = SsrRequest::new("/", "")
            .with_dom_prefix("wm-b06-sync")
            .with_deadline_ms(2_000);
        let rep = stream_page(
            &bundle,
            &req,
            &mut actor,
            &mut broker,
            Arc::clone(&transport),
            &mut rec,
        )
        .expect("Option B B06 stream_page");

        assert_eq!(rep.queries_dispatched, 1);
        assert_eq!(rep.queries_completed, 1);
        assert!(rec.chunks.len() >= 3);
        let chunk1 = &rec.chunks[0].1;
        assert!(chunk1.contains("<span class=\"badge\">booting</span>"));
        assert!(chunk1.contains("<p class=\"bystander\">bystander-isolated</p>"));

        let full_html = rec.full_html();
        assert_eq!(
            extract_final_slot(&full_html, "status_bar"),
            "<span class=\"badge\">online-secret-42</span>"
        );
        assert_eq!(
            extract_final_slot(&full_html, "detail_pane"),
            "<p class=\"detail\">Cluster: <!--wt-->online-secret-42</p>"
        );
        assert_eq!(
            extract_final_slot(&full_html, "isolated_pane"),
            "<p class=\"bystander\">bystander-isolated</p>"
        );

        // Verify exact per-actor boundary replay isolation (`data-wodget-replay="a{r}"`).
        let r0 = extract_per_actor_replay(&full_html, 0);
        let r1 = extract_per_actor_replay(&full_html, 1);
        let r2 = extract_per_actor_replay(&full_html, 2);

        assert_eq!(r0["schema_version"], 1);
        assert_eq!(r0["actor_idx"], 0);
        assert_eq!(r0["entries"].as_array().unwrap().len(), 1);
        assert_eq!(r0["entries"][0]["op"], "fetch_status");
        assert!(r0["store_updates"].as_array().unwrap().is_empty());

        assert_eq!(r1["schema_version"], 1);
        assert_eq!(r1["actor_idx"], 1);
        assert_eq!(
            r1["entries"],
            json!([{
                "kind": "store_update",
                "store": "Shared",
                "field": "status",
                "relay_seq": 1,
                "value_json": "\"online-secret-42\"",
                "tx_id": 1,
                "relay_batch": 1
            }]),
            "Actor 0's raw query response must never appear in Actor 1's replay entries; B06 store updates are interleaved chronologically in entries"
        );
        assert!(r1["store_updates"].as_array().unwrap().is_empty());
        assert_eq!(r1["store_revisions"], json!({ "Shared.status": 1 }));

        assert_eq!(r2["schema_version"], 1);
        assert_eq!(r2["actor_idx"], 2);
        assert!(r2["entries"].as_array().unwrap().is_empty());
        assert!(r2["store_updates"].as_array().unwrap().is_empty());
        assert_eq!(r2["store_revisions"], json!({}));
        assert!(
            !r2.to_string().contains("online-secret-42"),
            "Non-reader bystander Actor 2 MUST NEVER receive Shared.status relay data"
        );

        // 2. Asynchronous `stream_page_async` + `stream_page_prepared_async`
        let prepared = PreparedBundle::from_bundle(bundle.clone()).expect("PreparedBundle");
        let mut async_out = VecAsyncOutput::new();
        let async_rep = block_on_fut(stream_page_prepared_async(
            &prepared,
            &AsyncSsrRequest::new("/", "")
                .with_dom_prefix("wm-b06-async")
                .with_deadline_ms(2_000),
            Arc::new(SyncTransportAdapter::new(transport)),
            &mut async_out,
        ))
        .expect("Option B B06 stream_page_prepared_async");
        assert_eq!(async_rep.queries_completed, 1);
        assert!(async_rep.chunks_flushed >= 3);

        let async_html = async_out.into_string().expect("utf8 async html");
        assert_eq!(
            extract_final_slot(&async_html, "status_bar"),
            "<span class=\"badge\">online-secret-42</span>"
        );
        assert_eq!(
            extract_final_slot(&async_html, "detail_pane"),
            "<p class=\"detail\">Cluster: <!--wt-->online-secret-42</p>"
        );
        let ar1 = extract_per_actor_replay(&async_html, 1);
        let ar2 = extract_per_actor_replay(&async_html, 2);
        assert_eq!(
            ar1["entries"],
            json!([{
                "kind": "store_update",
                "store": "Shared",
                "field": "status",
                "relay_seq": 1,
                "value_json": "\"online-secret-42\"",
                "tx_id": 1,
                "relay_batch": 1
            }])
        );
        assert!(ar1["store_updates"].as_array().unwrap().is_empty());
        assert_eq!(ar1["store_revisions"], json!({ "Shared.status": 1 }));
        assert!(ar2["entries"].as_array().unwrap().is_empty());
        assert!(ar2["store_updates"].as_array().unwrap().is_empty());
        assert!(!ar2.to_string().contains("online-secret-42"));
    }

    #[test]
    fn option_b_tampered_ai06_relays_and_wir_slices_fail_closed() {
        let base = build_b06_relay_option_b_bundle();

        // 1. Tamper `manifest.relays.flow_graph_relays` (AI-06 uncovered relay table) ->
        //    MUST fail closed at `broker.init_relays` in sync, prepared, and async SSR!
        let mut tampered_relays = base.clone();
        tampered_relays
            .manifest
            .relays
            .as_mut()
            .expect("relays")
            .flow_graph_relays
            .clear();

        let transport = Arc::new(wodget_ssr::DeferringSsrTransport);
        let mut actor = InProcessActorEngine::new();
        let mut broker = InProcessBrokerEngine::new();
        let mut out = Vec::new();
        let err = stream_page(
            &tampered_relays,
            &SsrRequest::new("/", "").with_dom_prefix("wm-ai06-sync"),
            &mut actor,
            &mut broker,
            Arc::clone(&transport),
            &mut out,
        )
        .expect_err("tampered AI-06 manifest.relays must fail closed in stream_page");
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(
            err.to_string().contains("broker_init_relays"),
            "expected broker_init_relays error, got: {err}"
        );
        assert!(out.is_empty(), "must fail closed before emitting any HTML");

        let prepared_bad =
            PreparedBundle::from_bundle(tampered_relays.clone()).expect("prepare tampered relays");
        let mut async_out = VecAsyncOutput::new();
        let async_err = block_on_fut(stream_page_prepared_async(
            &prepared_bad,
            &AsyncSsrRequest::new("/", "").with_dom_prefix("wm-ai06-async"),
            Arc::new(SyncTransportAdapter::new(
                Arc::clone(&transport) as Arc<dyn SsrTransport>
            )),
            &mut async_out,
        ))
        .expect_err(
            "tampered AI-06 manifest.relays must fail closed in stream_page_prepared_async",
        );
        assert_eq!(async_err.kind(), io::ErrorKind::InvalidData);
        assert!(async_err.to_string().contains("broker_init_relays"));
        assert!(async_out.chunks().is_empty());

        // 2. Tampered per-actor WIR slice digest fails closed!
        let mut tampered_wir = base.clone();
        tampered_wir
            .assets
            .get_mut("actor-0.wir")
            .unwrap()
            .bytes
            .push(0xFF);
        let mut a2 = InProcessActorEngine::new();
        let mut b2 = InProcessBrokerEngine::new();
        let mut out2 = Vec::new();
        let wir_err = stream_page(
            &tampered_wir,
            &SsrRequest::new("/", "").with_dom_prefix("wm-tampered-wir"),
            &mut a2,
            &mut b2,
            transport,
            &mut out2,
        )
        .expect_err("tampered actor-0.wir must fail closed");
        assert_eq!(wir_err.kind(), io::ErrorKind::InvalidData);
        assert!(out2.is_empty());
    }

    #[test]
    fn option_b_engine_trait_direct_isolation_and_broker_relay_retirement() {
        let mut broker = InProcessBrokerEngine::new();
        let write_grant = StoreWriteGrant {
            writer_actor: 0,
            cap_id: 0,
            store_id: 0,
            field_id: 0,
        };
        let init_payload = encode_init_relays(&InitRelaysInput {
            actor_count: 3,
            max_relay_passes: 8,
            declared_writes: vec![write_grant],
            approved_writes: vec![write_grant],
            approved_reads: vec![
                StoreReadGrant {
                    reader_actor: 1,
                    store_id: 0,
                },
                StoreReadGrant {
                    reader_actor: 2,
                    store_id: 0,
                },
            ],
            declared_invalidations: vec![],
            approved_invalidations: vec![],
            flow_graph_relays: vec![
                RelayEdge {
                    kind: RELAY_KIND_STORE,
                    writer_actor: 0,
                    reader_actor: 1,
                    channel_id: 0,
                    sub_id: 0,
                },
                RelayEdge {
                    kind: RELAY_KIND_STORE,
                    writer_actor: 0,
                    reader_actor: 2,
                    channel_id: 0,
                    sub_id: 0,
                },
            ],
        });
        assert_eq!(broker.init_relays(&init_payload), 1);

        let route_payload = encode_route_store_write(&RouteStoreWriteInput {
            write: write_grant,
            declared_slot: 0,
            approved_slot: 0,
        });
        let (rc1, out1) = broker.route_store_write(&route_payload);
        assert_eq!(rc1, 1);
        let decoded1 = decode_route_store_write_output(&out1).expect("decode route output");
        assert!(decoded1.admitted);
        assert_eq!(decoded1.relay_seq, 1);
        assert_eq!(decoded1.recipients, vec![1, 2]);

        // Retire faulted actor 1 -> subsequent write routes ONLY to live actor 2!
        assert_eq!(broker.retire_actor(1), 1);
        let (rc2, out2) = broker.route_store_write(&route_payload);
        assert_eq!(rc2, 1);
        let decoded2 = decode_route_store_write_output(&out2).expect("decode route output 2");
        assert!(decoded2.admitted);
        assert_eq!(decoded2.relay_seq, 2);
        assert_eq!(decoded2.recipients, vec![2]);

        // Direct InProcessActorEngine isolated loading + deliver_store_update + deliver_invalidation.
        let prog = Program {
            data_stores: vec![DataStore {
                name: "Shared".to_owned(),
                fields: vec![(
                    "status".to_owned(),
                    actor_wasm_runtime::value::Value::Text("init".to_owned()),
                )],
            }],
            actors: vec![
                Actor {
                    name: "writer".to_owned(),
                    reads: vec![],
                    uses: vec![],
                    state: vec![],
                    scope_fields: vec![],
                    derived: vec![],
                    resources: vec![],
                    resource_order: vec![],
                    interactions: vec![],
                    actions: vec![],
                    view: vec![],
                    headless: true,
                    surfaces: vec![],
                },
                Actor {
                    name: "reader".to_owned(),
                    reads: vec!["Shared".to_owned()],
                    uses: vec![],
                    state: vec![],
                    scope_fields: vec![],
                    derived: vec![],
                    resources: vec![],
                    resource_order: vec![],
                    interactions: vec![],
                    actions: vec![],
                    view: vec![Node::Text {
                        value: Expr::SrcData {
                            store: "Shared".to_owned(),
                            field: "status".to_owned(),
                        },
                    }],
                    headless: false,
                    surfaces: vec![],
                },
            ],
            ..Program::default()
        };
        let full_wir = encode_program(&prog);
        let slice_wir = encode_program(&slice_program_for_actor(&prog, 1).expect("slice actor 1"));

        let mut a_via_slice = InProcessActorEngine::new();
        assert_eq!(a_via_slice.load_program(&slice_wir), 1);
        assert_eq!(a_via_slice.set_isolated_actor(1), 0);
        assert_eq!(a_via_slice.mount_ssr().0, 0);
        let upd_bytes = encode_deliver_store_update(&StoreUpdateInput {
            store: "Shared".to_owned(),
            field: "status".to_owned(),
            relay_seq: 1,
            value_json: "\"updated\"".to_owned(),
        });
        let (urc, _uout) = a_via_slice.deliver_store_update(&upd_bytes);
        assert_eq!(urc, 0);
        let inv_bytes = encode_deliver_invalidation(&InvalidationInput {
            operation: "nonexistent".to_owned(),
            relay_seq: 2,
            is_late: false,
        });
        let (irc, _iout) = a_via_slice.deliver_invalidation(&inv_bytes);
        assert_eq!(irc, 0);

        let mut a_via_for_actor = InProcessActorEngine::new();
        assert_eq!(a_via_for_actor.load_program_for_actor(&full_wir, 1), 1);
        assert_eq!(a_via_for_actor.mount_ssr().0, 0);
        assert_eq!(a_via_for_actor.deliver_store_update(&upd_bytes).0, 0);

        // Direct BrokerEngine::begin_relay_drain resets per-drain pass counter while keeping
        // relay_seq strictly monotonic across drains.
        let mut drain_broker = InProcessBrokerEngine::new();
        let drain_init = encode_init_relays(&InitRelaysInput {
            actor_count: 2,
            max_relay_passes: 2,
            declared_writes: vec![write_grant],
            approved_writes: vec![write_grant],
            approved_reads: vec![StoreReadGrant {
                reader_actor: 1,
                store_id: 0,
            }],
            declared_invalidations: vec![],
            approved_invalidations: vec![],
            flow_graph_relays: vec![RelayEdge {
                kind: RELAY_KIND_STORE,
                writer_actor: 0,
                reader_actor: 1,
                channel_id: 0,
                sub_id: 0,
            }],
        });
        assert_eq!(drain_broker.init_relays(&drain_init), 1);
        assert_eq!(drain_broker.begin_relay_drain(), 1);
        assert_eq!(drain_broker.route_store_write(&route_payload).0, 1);
        assert_eq!(drain_broker.route_store_write(&route_payload).0, 1);
        // 3rd write in the same drain exceeds max_relay_passes=2 and must fail closed.
        let (rc_cap, out_cap) = drain_broker.route_store_write(&route_payload);
        assert!(
            rc_cap == 0 || !decode_route_store_write_output(&out_cap).unwrap().admitted,
            "exceeding max_relay_passes within one drain must fail closed"
        );
        // Resetting for a new drain wave allows writes 3 & 4 with monotonic relay_seq 3, 4.
        assert_eq!(drain_broker.begin_relay_drain(), 1);
        let (rc3, out3) = drain_broker.route_store_write(&route_payload);
        assert_eq!(rc3, 1);
        assert_eq!(decode_route_store_write_output(&out3).unwrap().relay_seq, 3);
        let (rc4, out4) = drain_broker.route_store_write(&route_payload);
        assert_eq!(rc4, 1);
        assert_eq!(decode_route_store_write_output(&out4).unwrap().relay_seq, 4);

        // Direct ActorEngine::deliver_store_update_batch commits atomically and rolls back
        // completely when any entry in the batch has a type mismatch.
        let batch_ok = encode_deliver_store_update_batch(&[
            StoreUpdateInput {
                store: "Shared".to_owned(),
                field: "status".to_owned(),
                relay_seq: 3,
                value_json: "\"batch-1\"".to_owned(),
            },
            StoreUpdateInput {
                store: "Shared".to_owned(),
                field: "status".to_owned(),
                relay_seq: 4,
                value_json: "\"batch-2\"".to_owned(),
            },
        ]);
        let (brc, bout) = a_via_slice.deliver_store_update_batch(&batch_ok);
        assert_eq!(brc, 0);
        let bframe =
            actor_wasm_runtime::ir_bin::decode_ssr_frame(&bout).expect("decode batch WSRM frame");
        assert!(
            bframe.chunks.iter().any(|c| c.html.contains("batch-2")),
            "batch delivery must reflect final value in one WSRM frame"
        );
        let batch_bad = encode_deliver_store_update_batch(&[
            StoreUpdateInput {
                store: "Shared".to_owned(),
                field: "status".to_owned(),
                relay_seq: 5,
                value_json: "\"should-rollback\"".to_owned(),
            },
            StoreUpdateInput {
                store: "Shared".to_owned(),
                field: "status".to_owned(),
                relay_seq: 6,
                value_json: "12345".to_owned(),
            },
        ]);
        assert!(
            a_via_slice.deliver_store_update_batch(&batch_bad).0 < 0,
            "type mismatch in batch must fail transactionally"
        );
    }

    #[test]
    fn option_b_prerender_route_succeeds_with_history_watch_b06_relays_and_fail_closed_checks() {
        let bundle = build_b06_relay_option_b_bundle();

        // 1. Static `prerender_route` natively supports Option B per-actor bundles,
        //    folding initial layout/slot HTML while deferring network queries cleanly
        //    and keeping `replay_json == None`.
        let initial_pre = wodget_ssr::prerender_route(
            &bundle,
            &SsrRequest::new("/", "").with_dom_prefix("wm-b06-pre-init"),
        )
        .expect("prerender_route must succeed natively on Option B bundles");
        assert_eq!(initial_pre.dom_prefix, "wm-b06-pre-init");
        assert!(initial_pre.replay_json.is_none());
        assert!(initial_pre.per_actor_replay_json.is_empty());
        assert!(
            initial_pre
                .root_html
                .contains("<span class=\"badge\">booting</span>"),
            "missing initial dashboard slot HTML: {}",
            initial_pre.root_html
        );
        assert!(
            initial_pre
                .root_html
                .contains("<p class=\"bystander\">bystander-isolated</p>"),
            "missing initial bystander slot HTML: {}",
            initial_pre.root_html
        );
        assert!(
            !initial_pre.root_html.contains("data-wodget-slot=\"a0\""),
            "headless coordinator must never emit a DOM slot"
        );
        assert!(
            !initial_pre.root_html.contains("<template data-wodget-swap"),
            "prerender_route must fold slots without streaming swap templates"
        );

        // 2. Option B `prerender_route` resolves authorized `history_watch` host-ops,
        //    pumps broker-admitted atomic `B06` store-write transactions to approved
        //    readers (`dashboard`), folds final slot HTML, and isolates
        //    `per_actor_replay_json` per actor (`replay_json.is_none()`).
        let mut hw_bundle = bundle.clone();
        let hw_coord_program = Program {
            operations: vec![OperationSpec {
                name: "watch_route".to_owned(),
                kind: actor_wasm_runtime::ir_bin::OP_STREAM,
                invalidates: vec![],
                output_type: None,
                item_type: None,
            }],
            data_stores: vec![DataStore {
                name: "Shared".to_owned(),
                fields: vec![(
                    "status".to_owned(),
                    actor_wasm_runtime::value::Value::Text("booting".to_owned()),
                )],
            }],
            capabilities: vec![(
                "set_status".to_owned(),
                "Shared".to_owned(),
                "status".to_owned(),
            )],
            actors: vec![Actor {
                name: "coordinator".to_owned(),
                reads: vec![],
                uses: vec!["watch_route".to_owned(), "set_status".to_owned()],
                state: vec![],
                scope_fields: vec![],
                derived: vec![],
                resources: vec![Resource {
                    name: "route_q".to_owned(),
                    operation: "watch_route".to_owned(),
                    op_kind: actor_wasm_runtime::ir_bin::OP_STREAM,
                    query: None,
                    argument: Expr::Record(vec![]),
                    when: None,
                    watch: None,
                    ready: Some("apply_route".to_owned()),
                    family: None,
                    cursor: None,
                    cache: None,
                    data_parents: vec![],
                }],
                resource_order: vec!["route_q".to_owned()],
                interactions: vec![],
                actions: vec![Action {
                    name: "apply_route".to_owned(),
                    scope: None,
                    concurrency: CONC_DROP,
                    lifetime: LIFE_ACTOR,
                    params: vec![],
                    body: vec![Stmt::Invoke {
                        capability: "set_status".to_owned(),
                        store: "Shared".to_owned(),
                        field: "status".to_owned(),
                        argument: Expr::Field {
                            base: Box::new(Expr::Field {
                                base: Box::new(Expr::Field {
                                    base: Box::new(Expr::SrcResource {
                                        name: "route_q".to_owned(),
                                        member: "data".to_owned(),
                                    }),
                                    name: "route".to_owned(),
                                }),
                                name: "value".to_owned(),
                            }),
                            name: "id".to_owned(),
                        },
                    }],
                }],
                view: vec![],
                headless: true,
                surfaces: vec![],
            }],
            ..Program::default()
        };
        let hw_actor0_wir = encode_program(&hw_coord_program);
        let hw_actor0_sha = sha256_hex(&hw_actor0_wir);
        hw_bundle.manifest.artifacts.insert(
            "actor-0.wir".to_owned(),
            ArtifactDigest {
                bytes: hw_actor0_wir.len(),
                sha256: hw_actor0_sha,
            },
        );
        hw_bundle.assets.insert(
            "actor-0.wir".to_owned(),
            ServedAsset {
                bytes: hw_actor0_wir,
                mime: "application/octet-stream".to_owned(),
            },
        );
        hw_bundle.manifest.host_ops.insert(
            "watch_route".to_owned(),
            wodget::wasm::HostOpConfig {
                kind: "stream".to_owned(),
                adapter: "history_watch".to_owned(),
                configuration: Some(json!({
                    "routes": [
                        {
                            "tag": "Cluster",
                            "payload": true,
                            "segments": [
                                { "literal": "cluster" },
                                { "field": "id" }
                            ],
                            "query": {}
                        }
                    ],
                    "fallback": "Home"
                })),
            },
        );
        hw_bundle.manifest.actor_host_ops =
            vec![vec!["watch_route".to_owned()], Vec::new(), Vec::new()];

        let pre = wodget_ssr::prerender_route(
            &hw_bundle,
            &SsrRequest::new("/cluster/online-42", "").with_dom_prefix("wm-b06-pre"),
        )
        .expect("Option B prerender_route with history_watch + B06 relay must succeed");
        assert_eq!(pre.dom_prefix, "wm-b06-pre");
        assert!(
            pre.replay_json.is_none(),
            "Option B prerender_route must NEVER populate flat replay_json"
        );
        assert!(
            pre.root_html
                .contains("<span class=\"badge\">online-42</span>"),
            "dashboard slot must fold B06 relayed route value into root_html: {}",
            pre.root_html
        );
        assert!(
            pre.root_html
                .contains("<p class=\"bystander\">bystander-isolated</p>"),
            "bystander slot must remain isolated: {}",
            pre.root_html
        );
        assert!(
            !pre.root_html.contains("<template data-wodget-swap"),
            "prerender_route must fold B06 updates directly into root_html"
        );

        let a0_json = pre
            .per_actor_replay_json
            .get(&0)
            .expect("actor 0 must have per-actor replay envelope for history_watch");
        let a0_val: Value = serde_json::from_str(a0_json).expect("valid actor 0 replay JSON");
        assert_eq!(a0_val["schema_version"], 1);
        assert_eq!(a0_val["actor_idx"], 0);
        assert_eq!(a0_val["entries"].as_array().unwrap().len(), 1);
        assert_eq!(a0_val["entries"][0]["op"], "watch_route");
        assert_eq!(a0_val["entries"][0]["kind"], "ok");

        let a1_json = pre
            .per_actor_replay_json
            .get(&1)
            .expect("actor 1 (approved reader) must have per-actor replay envelope for B06 relay");
        let a1_val: Value = serde_json::from_str(a1_json).expect("valid actor 1 replay JSON");
        assert_eq!(a1_val["schema_version"], 1);
        assert_eq!(a1_val["actor_idx"], 1);
        let a1_entries = a1_val["entries"].as_array().unwrap();
        assert_eq!(a1_entries.len(), 1);
        assert_eq!(a1_entries[0]["kind"], "store_update");
        assert_eq!(a1_entries[0]["store"], "Shared");
        assert_eq!(a1_entries[0]["field"], "status");
        assert_eq!(a1_entries[0]["relay_seq"], 1);
        assert_eq!(a1_entries[0]["value_json"], "\"online-42\"");
        assert_eq!(a1_val["store_revisions"]["Shared.status"], 1);
        assert!(
            !a1_json.contains("watch_route"),
            "actor 1 replay must NEVER contain actor 0's history_watch entry: {a1_json}"
        );
        assert!(
            !pre.per_actor_replay_json.contains_key(&2),
            "bystander (actor 2) must be absent from per_actor_replay_json: {:?}",
            pre.per_actor_replay_json.keys().collect::<Vec<_>>()
        );

        // 3. Fail-closed on tampered AI-06 relay table in `prerender_route`.
        let mut tampered_relays = hw_bundle.clone();
        tampered_relays
            .manifest
            .relays
            .as_mut()
            .unwrap()
            .flow_graph_relays
            .clear();
        let relay_err = wodget_ssr::prerender_route(
            &tampered_relays,
            &SsrRequest::new("/cluster/online-42", "").with_dom_prefix("wm-b06-tamper-ai06"),
        )
        .expect_err("prerender_route must fail closed on uncovered AI-06 relay tables");
        assert_eq!(relay_err.kind(), std::io::ErrorKind::InvalidData);
        assert!(
            relay_err.to_string().contains("AI-06"),
            "expected AI-06 error, got: {relay_err}"
        );

        // 4. Fail-closed on tampered `actor-0.wir` SHA-256 mismatch in `prerender_route`.
        let mut tampered_wir = hw_bundle.clone();
        tampered_wir
            .assets
            .get_mut("actor-0.wir")
            .unwrap()
            .bytes
            .push(0xFF);
        let sha_err = wodget_ssr::prerender_route(
            &tampered_wir,
            &SsrRequest::new("/cluster/online-42", "").with_dom_prefix("wm-b06-tamper-sha"),
        )
        .expect_err("prerender_route must fail closed on actor-0.wir SHA-256 mismatch");
        assert_eq!(sha_err.kind(), std::io::ErrorKind::InvalidData);
        assert!(
            sha_err.to_string().contains("SHA-256 mismatch"),
            "expected SHA-256 mismatch error, got: {sha_err}"
        );

        // 5. `max_ssr_replay_bytes` caps B06 fan-out in `prerender_route` as well as `stream_page`.
        //    (Finding 5: `prerender_route` uses exact sparse JSON byte accounting without
        //    charging phantom `<script>` framing or omitted envelopes, so 750 bytes admits
        //    Actor 0's history_watch replay while retiring Actor 1's oversized B06 update.)
        let big_slug = "z".repeat(300);
        let capped_pre = wodget_ssr::prerender_route(
            &hw_bundle,
            &SsrRequest::new(format!("/cluster/{big_slug}"), "")
                .with_dom_prefix("wm-b06-pre-cap")
                .with_resource_admission(SsrResourceAdmission {
                    max_ssr_replay_bytes: Some(750),
                    ..SsrResourceAdmission::default()
                }),
        )
        .expect("prerender_route should retire oversized reader replay fail-closed");
        assert!(capped_pre.replay_json.is_none());
        assert!(
            capped_pre.per_actor_replay_json.contains_key(&0),
            "Actor 0 history_watch should complete within budget"
        );
        assert!(
            !capped_pre.per_actor_replay_json.contains_key(&1),
            "Reader replay exceeding max_ssr_replay_bytes must be retired without recording oversized B06 update"
        );
        assert!(
            capped_pre
                .root_html
                .contains("<span class=\"badge\">booting</span>"),
            "Retired reader must keep initial slot HTML so HTML and replay never diverge: {}",
            capped_pre.root_html
        );

        // 6. B06 fan-out in `stream_page` must also respect `max_ssr_replay_bytes`
        //    (including exact per-actor `<script>` envelope framing) and retire the
        //    reader fail-closed instead of recording an oversized per-actor replay payload.
        let mut actor = InProcessActorEngine::new();
        let mut broker = InProcessBrokerEngine::new();
        let big_payload = "x".repeat(300);
        let transport = Arc::new(ClosureSsrTransport::new(move |_req: &SsrQueryRequest| {
            SsrQueryOutcome::OkJson(json!({ "state": big_payload }).to_string())
        }));
        let req = SsrRequest::new("/", "")
            .with_dom_prefix("wm-b06-cap")
            .with_deadline_ms(2_000)
            .with_resource_admission(SsrResourceAdmission {
                max_ssr_replay_bytes: Some(1_050),
                ..SsrResourceAdmission::default()
            });
        let mut out = Vec::new();
        let _rep = stream_page(&bundle, &req, &mut actor, &mut broker, transport, &mut out).expect(
            "stream_page should succeed while retiring oversized reader replay fail-closed",
        );
        let html = String::from_utf8(out).expect("utf8");
        let r0 = extract_per_actor_replay(&html, 0);
        let r1 = extract_per_actor_replay(&html, 1);
        assert_eq!(
            r0["entries"].as_array().unwrap().len(),
            1,
            "Actor 0's fetch_status must complete and trigger pump_b06_store_write: {r0}"
        );
        assert!(
            r1["entries"].as_array().unwrap().is_empty(),
            "Reader replay exceeding max_ssr_replay_bytes must be retired without recording the oversized B06 store update: {r1}"
        );
    }
}
