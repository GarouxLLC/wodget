//! End-to-end C1 integration tests for Stage 1 Wave 2B (`crates/wodget-ssr/`):
//! - Static `layout <ident> { ... <actor-slot name="..." /> ... }` Chunk 1 shell (`P2`)
//! - Multi-surface actor progressive streaming swaps (`stream_page` + `stream_page_async`)
//!   and hydration verification (`op 17` `BindSlotRoot` + `BindNode`)
//! - Surfaces-only (`layout_tree` empty, `surfaces` non-empty) slot emission
//! - `headless actor` executing SSR `OP_QUERY` through the broker and updating a
//!   shared store read by a visible peer actor with zero HTML slot/chunk for the
//!   headless actor
//! - Tampered `layout_html` / `layout_tree` / undeclared `slot_id` fail-closed rejection
//! - `P8` `manifest.runtime.actor_modules` validation (valid + invalid digest/path/
//!   duplicate/artifacts/binary rejection) and HTTP allowlisted serving
//!
//! Run with:
//!   cargo test --locked --manifest-path crates/wodget-ssr/Cargo.toml --test layout_slots_ssr

#![forbid(unsafe_code)]

use actor_wasm_runtime::{
    ir_bin::{
        Action, Actor, BIND_ELEMENT, BIND_EMPTY_TEXT, BIND_SVG, BIND_TEXT, CAP_HYDRATE,
        CAP_SSR_HTML, CONC_DROP, DataStore, Expr, LIFE_ACTOR, Node, OP_QUERY, OperationSpec,
        PatchOp, Program, Resource, SsrChunk, Stmt, TelemetryStats, decode_response_frame,
        encode::{encode_deliver_response, encode_program, encode_ssr_frame},
    },
    runtime::Runtime,
    ssr::is_void_element,
    value::Value as WirValue,
};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    future::Future,
    io::{self, Cursor, Write},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    task::{Context, Poll, Wake, Waker},
    thread,
    time::{Duration, Instant},
};
use wodget::{
    check::Policy as WodgetPolicy,
    wasm::{ActorModuleRef, ArtifactDigest, LayoutManifestNode, WasmEmitOptions, compile_wasm},
    web::profile::Profile,
};
use wodget_ssr::{
    ActorEngine, AsyncSsrRequest, InProcessActorEngine, InProcessBrokerEngine, PreparedBundle,
    ServedAsset, SsrBundle, SsrQueryOutcome, SsrQueryRequest, SsrRequest, SsrServerOptions,
    SsrTransport, SyncTransportAdapter, VecAsyncOutput, handle_http_bytes, prerender_route,
    sha256_hex, stream_page, stream_page_async, stream_page_prepared, stream_page_prepared_async,
};

// ============================================================================
// Pure-std Single-Threaded Async Executor & Helpers
// ============================================================================

struct SimpleWake {
    ready: AtomicBool,
    lock: Mutex<()>,
    cv: Condvar,
}

impl SimpleWake {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            ready: AtomicBool::new(false),
            lock: Mutex::new(()),
            cv: Condvar::new(),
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
        let _guard = self.lock.lock().unwrap();
        self.ready.store(true, Ordering::Release);
        self.cv.notify_one();
    }
}

fn block_on<F: Future>(fut: F) -> F::Output {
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

// Minimal HTML fragment parser for verifying hydration BindSlotRoot + BindNode parity.
#[derive(Clone, Debug, PartialEq, Eq)]
enum ParsedDom {
    Element {
        tag: String,
        children: Vec<ParsedDom>,
    },
    Text(String),
    Comment(String),
}

fn parse_html_fragment(html: &str) -> Vec<ParsedDom> {
    let mut pos = 0usize;
    parse_html_children(html, &mut pos, None)
}

fn parse_html_children(html: &str, pos: &mut usize, stop_tag: Option<&str>) -> Vec<ParsedDom> {
    let bytes = html.as_bytes();
    let mut out = Vec::new();
    while *pos < bytes.len() {
        if html[*pos..].starts_with("<!--") {
            let start = *pos + 4;
            let end_rel = html[start..].find("-->").expect("unclosed comment");
            let body = html[start..start + end_rel].to_owned();
            *pos = start + end_rel + 3;
            out.push(ParsedDom::Comment(body));
            continue;
        }
        if html[*pos..].starts_with("</") {
            let start = *pos + 2;
            let end_rel = html[start..].find('>').expect("unclosed closing tag");
            let close_tag = html[start..start + end_rel].trim();
            assert!(
                stop_tag.is_some_and(|st| st.eq_ignore_ascii_case(close_tag)),
                "unexpected closing tag </{close_tag}> while waiting for {stop_tag:?}"
            );
            *pos = start + end_rel + 1;
            return out;
        }
        if bytes[*pos] == b'<' {
            let start = *pos + 1;
            let mut cursor = start;
            while cursor < bytes.len() && !matches!(bytes[cursor], b' ' | b'>' | b'/' | b'\t') {
                cursor += 1;
            }
            let tag = html[start..cursor].to_owned();
            let mut in_quote = false;
            while cursor < bytes.len() {
                let b = bytes[cursor];
                if b == b'"' {
                    in_quote = !in_quote;
                } else if b == b'>' && !in_quote {
                    cursor += 1;
                    break;
                }
                cursor += 1;
            }
            *pos = cursor;
            let children = if is_void_element(&tag) {
                Vec::new()
            } else {
                parse_html_children(html, pos, Some(&tag))
            };
            out.push(ParsedDom::Element { tag, children });
            continue;
        }
        let start = *pos;
        while *pos < bytes.len() && bytes[*pos] != b'<' {
            *pos += 1;
        }
        let raw = &html[start..*pos];
        let unescaped = raw
            .replace("&amp;", "&")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&#39;", "'");
        out.push(ParsedDom::Text(unescaped));
    }
    out
}

fn make_stub_runtime_dir(tag: &str) -> std::path::PathBuf {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "wodget-ssr-layout-slots-rt-{tag}-{}-{n}",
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

/// Extracts all `<script type="application/json" data-wodget-replay="...">` entries
/// from streamed HTML in document order (supporting both legacy Option A arrays and
/// Option B per-actor replay envelopes).
fn extract_replay_entries(html: &str) -> Vec<Value> {
    let mut entries = Vec::new();
    let needle = "<script type=\"application/json\" data-wodget-replay=\"";
    let mut rest = html;
    while let Some(pos) = rest.find(needle) {
        let after_start = &rest[pos + needle.len()..];
        let gt = after_start.find('>').expect("replay script opening >");
        let after_gt = &after_start[gt + 1..];
        let end = after_gt.find("</script>").expect("replay script closing");
        let json_str = &after_gt[..end];
        let val: Value = serde_json::from_str(json_str).expect("valid replay JSON");
        if let Some(arr) = val.as_array() {
            entries.extend(arr.iter().cloned());
        } else if let Some(arr) = val.get("entries").and_then(Value::as_array) {
            entries.extend(arr.iter().cloned());
        } else {
            entries.push(val);
        }
        rest = &after_gt[end + "</script>".len()..];
    }
    entries
}

/// Extracts the final `<template data-wodget-swap="<slot_id>" ...>...</template>`
/// body for `slot_id` (falling back to the initial `<div data-wodget-slot="<slot_id>">...</div>`).
fn extract_final_slot_html(html: &str, slot_id: &str) -> String {
    let tpl_prefix = format!("<template data-wodget-swap=\"{slot_id}\"");
    let mut last_swap: Option<String> = None;
    let mut rest = html;
    while let Some(pos) = rest.find(&tpl_prefix) {
        let after_open = &rest[pos + tpl_prefix.len()..];
        let gt = after_open.find('>').expect("template opening >");
        let after_gt = &after_open[gt + 1..];
        let end = after_gt.find("</template>").expect("template closing");
        last_swap = Some(after_gt[..end].to_owned());
        rest = &after_gt[end + "</template>".len()..];
    }
    if let Some(swapped) = last_swap {
        return swapped;
    }
    let slot_open = format!("<div data-wodget-slot=\"{slot_id}\"");
    let pos = html
        .find(&slot_open)
        .unwrap_or_else(|| panic!("missing slot `{slot_id}` in HTML"));
    let after_open = &html[pos + slot_open.len()..];
    let gt = after_open.find('>').expect("slot opening >");
    let body = &after_open[gt + 1..];
    // Find matching closing </div> using simple depth counting.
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
    panic!("unclosed slot div for `{slot_id}`");
}

/// Replays SSR deliveries on a fresh `actor_wasm_runtime::Runtime`, runs
/// `hydrate()`, and verifies every `PatchOp::BindSlotRoot` (`op 17`) +
/// `PatchOp::BindNode` matches the final streamed slot HTML 1:1.
fn verify_hydration_bind_slot_roots(
    wir_bytes: &[u8],
    dom_prefix: &str,
    streamed_html: &str,
    expected_slots: &[(u32, &str, &str)],
    forbidden_actor_idxs: &[u32],
) {
    let mut rt = Runtime::new();
    let len = rt.set_input_bytes(wir_bytes).expect("set wir bytes");
    assert!(rt.load_program_from_input(len) > 0, "load WIR v11");
    assert_eq!(rt.set_dom_prefix(dom_prefix), 0);
    assert_eq!(rt.hydrate_prepare(), 0);
    let prep_frame = decode_response_frame(rt.output()).expect("decode hydrate_prepare frame");
    assert!(
        prep_frame.patches.is_empty(),
        "hydrate_prepare must emit 0 patches"
    );

    let replays = extract_replay_entries(streamed_html);
    for entry in &replays {
        let effect_id = entry["effect_id"].as_u64().expect("replay effect_id") as u32;
        assert_eq!(entry["kind"].as_str(), Some("ok"));
        let payload = entry["payload"].as_str().expect("replay payload");
        let bytes = encode_deliver_response(effect_id, payload);
        let dlen = rt.set_input_bytes(&bytes).expect("set replay bytes");
        assert_eq!(rt.deliver_response_from_input(dlen), 0);
    }

    assert_eq!(rt.hydrate(), 0);
    let hyd_frame = decode_response_frame(rt.output()).expect("decode hydrate frame");

    let mut dom_tree: BTreeMap<u32, ParsedDom> = BTreeMap::new();
    let mut bound_slots: Vec<(u32, String, String)> = Vec::new();
    for patch in &hyd_frame.patches {
        match patch {
            PatchOp::BindRoot { actor_idx, .. } => {
                assert!(
                    !forbidden_actor_idxs.contains(actor_idx),
                    "headless actor {actor_idx} must not emit BindRoot"
                );
            }
            PatchOp::BindSlotRoot {
                root_id,
                actor_idx,
                slot_id,
                actor_name,
                expected_child_count,
            } => {
                assert!(
                    !forbidden_actor_idxs.contains(actor_idx),
                    "headless actor {actor_idx} must not emit BindSlotRoot"
                );
                let slot_html = extract_final_slot_html(streamed_html, slot_id);
                let parsed = parse_html_fragment(&slot_html);
                assert_eq!(
                    parsed.len(),
                    *expected_child_count as usize,
                    "BindSlotRoot `{slot_id}` child count mismatch (html={slot_html:?})"
                );
                dom_tree.insert(
                    *root_id,
                    ParsedDom::Element {
                        tag: "div".to_owned(),
                        children: parsed,
                    },
                );
                bound_slots.push((*actor_idx, slot_id.clone(), actor_name.clone()));
            }
            PatchOp::BindNode {
                node_id,
                parent_id,
                child_index,
                kind,
                tag,
                expected_child_count,
            } => {
                let ParsedDom::Element { children, .. } = dom_tree
                    .get_mut(parent_id)
                    .expect("BindNode parent must exist")
                else {
                    panic!("BindNode parent must be an element");
                };
                let child = &mut children[*child_index as usize];
                match *kind {
                    BIND_EMPTY_TEXT => {
                        assert_eq!(child, &ParsedDom::Comment("wte".to_owned()));
                        *child = ParsedDom::Text(String::new());
                    }
                    BIND_TEXT => match child {
                        ParsedDom::Text(actual) => assert_eq!(actual, tag),
                        other => panic!("expected text node `{tag}`, got {other:?}"),
                    },
                    BIND_ELEMENT | BIND_SVG => match child {
                        ParsedDom::Element {
                            tag: dom_tag,
                            children: dom_children,
                        } => {
                            assert!(dom_tag.eq_ignore_ascii_case(tag));
                            assert_eq!(dom_children.len(), *expected_child_count as usize);
                        }
                        other => panic!("expected element <{tag}>, got {other:?}"),
                    },
                    other => panic!("unexpected BindNode kind {other}"),
                }
                let cloned = child.clone();
                dom_tree.insert(*node_id, cloned);
            }
            PatchOp::CreateElement { .. }
            | PatchOp::CreateText { .. }
            | PatchOp::InsertChild { .. }
            | PatchOp::MountRoot { .. }
            | PatchOp::MountSlotRoot { .. } => {
                panic!("hydration must not emit creation/mount op: {patch:?}");
            }
            _ => {}
        }
    }

    let expected_owned: Vec<(u32, String, String)> = expected_slots
        .iter()
        .map(|(a, s, n)| (*a, (*s).to_owned(), (*n).to_owned()))
        .collect();
    assert_eq!(
        bound_slots, expected_owned,
        "hydration must emit exact BindSlotRoot (op 17) entries for every declared surface"
    );
}

// ============================================================================
// Test 1: Static Layout (`P2`) + Multi-Surface Progressive Streaming + Hydration
// ============================================================================

const MULTI_SURFACE_APP_SOURCE: &str = r#"
app "Stage1MultiSurfaceSSR" {
  layout workspace {
    <div class="app-shell" data-layout="stage1">
      <header class="top-chrome">
        <h1>Workspace &amp; Ops</h1>
        <actor-slot name="topbar" />
      </header>
      <div class="split-body">
        <aside class="nav-rail"><actor-slot name="sidebar"></actor-slot></aside>
      </div>
    </div>
  }

  record SummaryReq { scope: text; }
  record SummaryRes { title: text; count: number; }

  capability get_summary query(SummaryReq)->SummaryRes;

  actor chrome {
    uses get_summary;
    state scope: text = "ops";
    resource summary: SummaryRes = get_summary(SummaryReq { scope: scope });

    view in topbar {
      <div class="topbar-inner">
        {#if has_value(summary.data)}
          <span class="top-title">{value_or(summary.data, SummaryRes { title: "", count: 0 }).title}</span>
        {:else}
          <span class="top-loading">Loading topbar...</span>
        {/if}
      </div>
    }

    view in sidebar {
      <nav class="sidebar-inner">
        {#if has_value(summary.data)}
          <p class="side-count">Items: {value_or(summary.data, SummaryRes { title: "", count: 0 }).count}</p>
        {:else}
          <p class="side-loading">Loading sidebar...</p>
        {/if}
      </nav>
    }
  }
}
"#;

const MULTI_SURFACE_APP_POLICY: &str = r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {
    "SummaryReq": { "scope": "text" },
    "SummaryRes": { "title": "text", "count": "number" }
  },
  "providers": {
    "summary_api": { "transport": "json", "path": "/api/summary" }
  },
  "operations": {
    "get_summary": {
      "kind": "query",
      "input": { "record": "SummaryReq" },
      "output": { "record": "SummaryRes" },
      "binding": "summary_api"
    }
  },
  "actors": {
    "chrome": { "reads": [], "uses": ["get_summary"] }
  }
}"#;

fn compile_multi_surface_bundle() -> SsrBundle {
    let policy = WodgetPolicy::from_json(MULTI_SURFACE_APP_POLICY).expect("parse policy");
    let wasm = compile_wasm(
        MULTI_SURFACE_APP_SOURCE,
        &policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            per_actor_isolation: false,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile multi-surface Stage 1 app");
    SsrBundle::from_wasm_bundle(&wasm).expect("build SsrBundle")
}

struct GateSummaryTransport {
    first_flush_rx: Option<Mutex<mpsc::Receiver<()>>>,
    calls: AtomicUsize,
}

impl SsrTransport for GateSummaryTransport {
    fn execute_query(&self, req: &SsrQueryRequest) -> SsrQueryOutcome {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if let Some(rx_mtx) = &self.first_flush_rx {
            let guard = rx_mtx.lock().unwrap();
            let _ = guard.recv_timeout(Duration::from_secs(2));
        } else {
            thread::sleep(Duration::from_millis(15));
        }
        assert_eq!(req.path, "/api/summary");
        SsrQueryOutcome::OkJson(r#"{"title":"Ops Live","count":42}"#.to_owned())
    }
}

#[test]
fn static_layout_multi_surface_progressive_streaming_and_hydration_sync_and_async() {
    let bundle = compile_multi_surface_bundle();
    assert!(!bundle.manifest.layout_tree.is_empty());
    assert!(bundle.manifest.layout_html.is_some());
    assert_eq!(bundle.manifest.surfaces.len(), 2);
    let prepared = PreparedBundle::from_bundle(bundle.clone()).expect("prepare bundle");

    // --- 1. Synchronous `stream_page` + Chunk 1 flush-before-query verification ---
    let (flush_tx, flush_rx) = mpsc::channel();
    let transport = Arc::new(GateSummaryTransport {
        first_flush_rx: Some(Mutex::new(flush_rx)),
        calls: AtomicUsize::new(0),
    });
    let req = SsrRequest::new("/", "")
        .with_dom_prefix("wm-s1-sync")
        .with_deadline_ms(2000);
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut recorder = ChunkRecorder::new(Some(flush_tx));

    let report = stream_page_prepared(
        &prepared,
        &req,
        &mut actor,
        &mut broker,
        Arc::clone(&transport),
        &mut recorder,
    )
    .expect("stream_page_prepared multi-surface");

    assert_eq!(transport.calls.load(Ordering::SeqCst), 1);
    assert_eq!(report.queries_dispatched, 1);
    assert_eq!(report.queries_completed, 1);
    assert!(
        recorder.chunks.len() >= 3,
        "expected Chunk 1 + update chunk + final chunk, got {}",
        recorder.chunks.len()
    );

    // Chunk 1 must contain static layout shell + initial loading HTML embedded in BOTH slots!
    let chunk1 = &recorder.chunks[0].1;
    assert!(chunk1.contains("<div class=\"app-shell\" data-layout=\"stage1\">"));
    assert!(chunk1.contains("<h1>Workspace &amp; Ops</h1>"));
    assert!(chunk1.contains(
        "<div data-wodget-slot=\"topbar\" data-compartment=\"chrome\"><div class=\"topbar-inner\"><span class=\"top-loading\">Loading topbar...</span></div></div>"
    ));
    assert!(chunk1.contains(
        "<div data-wodget-slot=\"sidebar\" data-compartment=\"chrome\"><nav class=\"sidebar-inner\"><p class=\"side-loading\">Loading sidebar...</p></nav></div>"
    ));
    assert!(
        !chunk1.contains("Ops Live"),
        "Chunk 1 must flush before async query completes"
    );

    // Update chunk(s) must swap BOTH named slots (`topbar` and `sidebar`) with prefix + sentinel!
    let full_sync = recorder.full_html();
    assert!(
        full_sync
            .contains("<template data-wodget-swap=\"topbar\" data-wodget-prefix=\"wm-s1-sync\">")
    );
    assert!(
        full_sync
            .contains("<meta data-wodget-swap-end=\"topbar\" data-wodget-prefix=\"wm-s1-sync\">")
    );
    assert!(
        full_sync
            .contains("<template data-wodget-swap=\"sidebar\" data-wodget-prefix=\"wm-s1-sync\">")
    );
    assert!(
        full_sync
            .contains("<meta data-wodget-swap-end=\"sidebar\" data-wodget-prefix=\"wm-s1-sync\">")
    );
    assert!(full_sync.contains("Ops Live"));
    assert!(full_sync.contains("42"));

    // Verify op 17 `BindSlotRoot` hydration parity against fresh `actor-wasm-runtime`!
    verify_hydration_bind_slot_roots(
        bundle.wir_bytes.as_deref().expect("app.wir"),
        "wm-s1-sync",
        &full_sync,
        &[(0, "topbar", "chrome"), (0, "sidebar", "chrome")],
        &[],
    );

    // --- 2. Asynchronous `stream_page_async` ---
    let async_transport = Arc::new(SyncTransportAdapter::new(Arc::new(GateSummaryTransport {
        first_flush_rx: None,
        calls: AtomicUsize::new(0),
    })));
    let async_req = AsyncSsrRequest::new("/", "")
        .with_dom_prefix("wm-s1-async")
        .with_deadline_ms(2000);
    let mut out = VecAsyncOutput::new();
    let async_report = block_on(stream_page_prepared_async(
        &prepared,
        &async_req,
        async_transport,
        &mut out,
    ))
    .expect("stream_page_prepared_async multi-surface");

    assert_eq!(async_report.queries_dispatched, 1);
    assert_eq!(async_report.queries_completed, 1);
    assert!(out.chunks().len() >= 3);
    let async_chunk1 = String::from_utf8(out.chunks()[0].1.clone()).expect("utf8 chunk1");
    assert!(async_chunk1.contains("<div data-wodget-slot=\"topbar\" data-compartment=\"chrome\">"));
    assert!(
        async_chunk1.contains("<div data-wodget-slot=\"sidebar\" data-compartment=\"chrome\">")
    );
    let full_async = out.into_string().expect("utf8 async html");
    assert!(
        full_async
            .contains("<template data-wodget-swap=\"topbar\" data-wodget-prefix=\"wm-s1-async\">")
    );
    assert!(
        full_async
            .contains("<template data-wodget-swap=\"sidebar\" data-wodget-prefix=\"wm-s1-async\">")
    );
    verify_hydration_bind_slot_roots(
        bundle.wir_bytes.as_deref().expect("app.wir"),
        "wm-s1-async",
        &full_async,
        &[(0, "topbar", "chrome"), (0, "sidebar", "chrome")],
        &[],
    );

    // --- 3. Static `prerender_route` preserves both slots inside static layout ---
    let prerendered = prerender_route(&bundle, &SsrRequest::new("/", "").with_dom_prefix("wm-pre"))
        .expect("prerender_route multi-surface");
    assert!(
        prerendered
            .root_html
            .contains("<div class=\"app-shell\" data-layout=\"stage1\">")
    );
    assert!(
        prerendered
            .root_html
            .contains("<div data-wodget-slot=\"topbar\" data-compartment=\"chrome\">")
    );
    assert!(
        prerendered
            .root_html
            .contains("<div data-wodget-slot=\"sidebar\" data-compartment=\"chrome\">")
    );
}

#[test]
fn surfaces_without_layout_tree_emits_declared_slots() {
    let source = r#"
app "SurfacesOnlySSR" {
  layout workspace;

  actor panel {
    state label: text = "Ready";
    view in host_top {
      <header>{label}</header>
    }
    view in host_side {
      <aside>{label}</aside>
    }
  }
}
"#;
    let policy = WodgetPolicy::from_json(
        r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"panel":{"reads":[],"uses":[]}}}"#,
    )
    .expect("parse policy");
    let rt_dir = make_stub_runtime_dir("surfaces-only");
    let wasm = compile_wasm(
        source,
        &policy,
        Profile::Legacy,
        &WasmEmitOptions {
            embed: true,
            enable_ssr: true,
            runtime_dir: Some(rt_dir.clone()),
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile surfaces-only app");
    let _ = std::fs::remove_dir_all(&rt_dir);
    assert!(wasm.manifest.layout_tree.is_empty());
    assert!(wasm.manifest.layout_html.is_none());
    assert_eq!(wasm.manifest.surfaces.len(), 2);

    let bundle = SsrBundle::from_wasm_bundle(&wasm).expect("SsrBundle");
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut rec = ChunkRecorder::new(None);
    let req = SsrRequest::new("/", "").with_dom_prefix("wm-surf-only");
    let _ = stream_page(
        &bundle,
        &req,
        &mut actor,
        &mut broker,
        Arc::new(wodget_ssr::DeferringSsrTransport),
        &mut rec,
    )
    .expect("stream surfaces-only bundle");

    let html = rec.full_html();
    assert!(
        html.contains(
            "<div data-wodget-slot=\"host_top\" data-compartment=\"panel\"><header>Ready</header></div>"
        ),
        "unexpected html: {html}"
    );
    assert!(
        html.contains(
            "<div data-wodget-slot=\"host_side\" data-compartment=\"panel\"><aside>Ready</aside></div>"
        ),
        "unexpected html: {html}"
    );
    assert!(
        bundle.wir_bytes.is_none(),
        "default per_actor bundle must not carry aggregate app.wir"
    );
    verify_hydration_bind_slot_roots(
        bundle
            .assets
            .get("actor-0.wir")
            .map(|a| a.bytes.as_slice())
            .expect("actor-0.wir"),
        "wm-surf-only",
        &html,
        &[(0, "host_top", "panel"), (0, "host_side", "panel")],
        &[],
    );
}

// ============================================================================
// Test 2: Headless Actor SSR Query Updating Shared Store Read by Peer Actor
// ============================================================================

const HEADLESS_PEER_SOURCE: &str = r#"
app "Stage1HeadlessPeerSSR" {
  layout workspace {
    <div class="dashboard-shell">
      <header><actor-slot name="status_bar" /></header>
      <section><actor-slot name="detail_pane" /></section>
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
}
"#;

const HEADLESS_PEER_POLICY: &str = r#"{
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
    "dashboard": { "reads": ["Shared"], "uses": [] }
  }
}"#;

struct StatusTransport {
    calls: AtomicUsize,
}

impl SsrTransport for StatusTransport {
    fn execute_query(&self, req: &SsrQueryRequest) -> SsrQueryOutcome {
        self.calls.fetch_add(1, Ordering::SeqCst);
        assert_eq!(req.path, "/api/cluster/status");
        SsrQueryOutcome::OkJson(r#"{"state":"online"}"#.to_owned())
    }
}

#[test]
fn headless_actor_ssr_query_updates_shared_store_for_visible_peer_sync_and_async() {
    let policy = WodgetPolicy::from_json(HEADLESS_PEER_POLICY).expect("parse headless policy");
    let wasm = compile_wasm(
        HEADLESS_PEER_SOURCE,
        &policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            per_actor_isolation: false,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile headless + peer app");
    let bundle = SsrBundle::from_wasm_bundle(&wasm).expect("SsrBundle");
    assert_eq!(bundle.manifest.actor_count, 2);
    assert_eq!(bundle.manifest.surfaces.len(), 2);
    assert!(bundle.manifest.surfaces.iter().all(|s| s.actor_idx == 1));

    // 1. First verify the real compiled `.wodget` bundle (where headless `coordinator`
    //    executes its SSR `OP_QUERY` through the broker with zero HTML slot/chunk emitted).
    {
        let compiled_transport = Arc::new(StatusTransport {
            calls: AtomicUsize::new(0),
        });
        let mut actor = InProcessActorEngine::new();
        let mut broker = InProcessBrokerEngine::new();
        let mut rec = ChunkRecorder::new(None);
        let req = SsrRequest::new("/", "")
            .with_dom_prefix("wm-headless-compiled")
            .with_deadline_ms(2000);
        let report = stream_page(
            &bundle,
            &req,
            &mut actor,
            &mut broker,
            Arc::clone(&compiled_transport),
            &mut rec,
        )
        .expect("stream compiled headless + peer app");
        assert_eq!(compiled_transport.calls.load(Ordering::SeqCst), 1);
        assert_eq!(report.queries_dispatched, 1);
        assert_eq!(report.queries_completed, 1);
        let html = rec.full_html();
        assert!(!html.contains("data-wodget-slot=\"a0\""));
        assert!(!html.contains("data-wodget-swap=\"a0\""));
        let replays = extract_replay_entries(&html);
        assert_eq!(replays.len(), 1);
        assert_eq!(replays[0]["actor"], 0);
        assert_eq!(replays[0]["op"], "fetch_status");
        verify_hydration_bind_slot_roots(
            bundle.wir_bytes.as_deref().expect("app.wir"),
            "wm-headless-compiled",
            &html,
            &[
                (1, "status_bar", "dashboard"),
                (1, "detail_pane", "dashboard"),
            ],
            &[0],
        );
    }

    // 2. Now verify end-to-end headless actor SSR `OP_QUERY` writing shared store
    //    `Shared.status` -> dirtying peer visible actor `dashboard` (`status_bar` +
    //    `detail_pane`) in BOTH `stream_page` and `stream_page_async` + hydration!
    let shared_wir = encode_program(&Program {
        operations: vec![OperationSpec {
            name: "fetch_status".to_owned(),
            kind: OP_QUERY,
            invalidates: vec![],
            output_type: None,
            item_type: None,
        }],
        data_stores: vec![DataStore {
            name: "Shared".to_owned(),
            fields: vec![("status".to_owned(), WirValue::Text("booting".to_owned()))],
        }],
        capabilities: vec![(
            "set_status".to_owned(),
            "Shared".to_owned(),
            "status".to_owned(),
        )],
        actors: vec![
            Actor {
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
                        Expr::Literal(WirValue::Text("prod".to_owned())),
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
            },
            Actor {
                name: "dashboard".to_owned(),
                reads: vec!["Shared".to_owned()],
                uses: vec![],
                state: vec![],
                scope_fields: vec![],
                derived: vec![],
                resources: vec![],
                resource_order: vec![],
                interactions: vec![],
                actions: vec![],
                view: vec![],
                headless: false,
                surfaces: vec![
                    (
                        "status_bar".to_owned(),
                        vec![Node::Element {
                            tag: "span".to_owned(),
                            attributes: vec![("class".to_owned(), "badge".to_owned())],
                            binding: None,
                            events: vec![],
                            dynamic: vec![],
                            children: vec![Node::Text {
                                value: Expr::SrcData {
                                    store: "Shared".to_owned(),
                                    field: "status".to_owned(),
                                },
                            }],
                        }],
                    ),
                    (
                        "detail_pane".to_owned(),
                        vec![Node::Element {
                            tag: "p".to_owned(),
                            attributes: vec![("class".to_owned(), "detail".to_owned())],
                            binding: None,
                            events: vec![],
                            dynamic: vec![],
                            children: vec![
                                Node::Text {
                                    value: Expr::Literal(WirValue::Text("Cluster: ".to_owned())),
                                },
                                Node::Text {
                                    value: Expr::SrcData {
                                        store: "Shared".to_owned(),
                                        field: "status".to_owned(),
                                    },
                                },
                            ],
                        }],
                    ),
                ],
            },
        ],
        ..Program::default()
    });
    let mut bundle = bundle;
    bundle.wir_bytes = Some(shared_wir);

    // --- 2a. Sync `stream_page` ---
    let transport = Arc::new(StatusTransport {
        calls: AtomicUsize::new(0),
    });
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut rec = ChunkRecorder::new(None);
    let req = SsrRequest::new("/", "")
        .with_dom_prefix("wm-headless-sync")
        .with_deadline_ms(2000);

    let report = stream_page(
        &bundle,
        &req,
        &mut actor,
        &mut broker,
        Arc::clone(&transport),
        &mut rec,
    )
    .expect("stream headless + peer sync");

    assert_eq!(transport.calls.load(Ordering::SeqCst), 1);
    assert_eq!(report.queries_dispatched, 1);
    assert_eq!(report.queries_completed, 1);

    // Chunk 1 has initial shared store value ("booting") in peer slots and ZERO slot for headless actor 0!
    let chunk1 = &rec.chunks[0].1;
    assert!(chunk1.contains(
        "<div data-wodget-slot=\"status_bar\" data-compartment=\"dashboard\"><span class=\"badge\">booting</span></div>"
    ));
    assert!(chunk1.contains("<div data-wodget-slot=\"detail_pane\" data-compartment=\"dashboard\"><p class=\"detail\">Cluster: <!--wt-->booting</p></div>"));
    assert!(!chunk1.contains("data-wodget-slot=\"a0\""));
    assert!(!chunk1.contains("data-actor-root=\"coordinator\""));

    // Streamed update swaps BOTH visible peer slots to "online" and emits ZERO swap for headless actor 0!
    let full_sync = rec.full_html();
    assert!(!full_sync.contains("data-wodget-swap=\"a0\""));
    assert!(full_sync.contains("<template data-wodget-swap=\"status_bar\" data-wodget-prefix=\"wm-headless-sync\"><span class=\"badge\">online</span></template>"));
    assert!(full_sync.contains("<template data-wodget-swap=\"detail_pane\" data-wodget-prefix=\"wm-headless-sync\"><p class=\"detail\">Cluster: <!--wt-->online</p></template>"));

    // Replay JSON records actor 0 (`coordinator`)'s query so hydration replays the shared store write cleanly.
    let replays = extract_replay_entries(&full_sync);
    assert_eq!(replays.len(), 1);
    assert_eq!(replays[0]["actor"], 0);
    assert_eq!(replays[0]["op"], "fetch_status");

    // Verify hydration emits ZERO BindRoot/BindSlotRoot for headless actor 0 and exact BindSlotRoot for peer actor 1!
    verify_hydration_bind_slot_roots(
        bundle.wir_bytes.as_deref().expect("app.wir"),
        "wm-headless-sync",
        &full_sync,
        &[
            (1, "status_bar", "dashboard"),
            (1, "detail_pane", "dashboard"),
        ],
        &[0],
    );

    // --- 2. Async `stream_page_async` ---
    let async_transport = Arc::new(SyncTransportAdapter::new(Arc::new(StatusTransport {
        calls: AtomicUsize::new(0),
    })));
    let async_req = AsyncSsrRequest::new("/", "")
        .with_dom_prefix("wm-headless-async")
        .with_deadline_ms(2000);
    let mut out = VecAsyncOutput::new();
    let async_report = block_on(stream_page_async(
        &bundle,
        &async_req,
        async_transport,
        &mut out,
    ))
    .expect("stream headless + peer async");

    assert_eq!(async_report.queries_dispatched, 1);
    assert_eq!(async_report.queries_completed, 1);
    let full_async = out.into_string().expect("utf8 async html");
    assert!(!full_async.contains("data-wodget-slot=\"a0\""));
    assert!(!full_async.contains("data-wodget-swap=\"a0\""));
    assert!(full_async.contains("<template data-wodget-swap=\"status_bar\" data-wodget-prefix=\"wm-headless-async\"><span class=\"badge\">online</span></template>"));
    assert!(full_async.contains("<template data-wodget-swap=\"detail_pane\" data-wodget-prefix=\"wm-headless-async\"><p class=\"detail\">Cluster: <!--wt-->online</p></template>"));
    verify_hydration_bind_slot_roots(
        bundle.wir_bytes.as_deref().expect("app.wir"),
        "wm-headless-async",
        &full_async,
        &[
            (1, "status_bar", "dashboard"),
            (1, "detail_pane", "dashboard"),
        ],
        &[0],
    );
}

// ============================================================================
// Test 3: Tampered `layout_html`, Unsafe `layout_tree`, and Undeclared Slots
// ============================================================================

struct RogueSlotActorEngine {
    bad_slot: String,
    actor_idx: u32,
}

impl ActorEngine for RogueSlotActorEngine {
    fn capabilities_flags(&self) -> u32 {
        CAP_SSR_HTML | CAP_HYDRATE
    }
    fn load_program(&mut self, _wir_bytes: &[u8]) -> i32 {
        0
    }
    fn set_dom_prefix(&mut self, _prefix: &str) -> i32 {
        0
    }
    fn set_ssr_context(&mut self, _ctx_bytes: &[u8]) -> i32 {
        0
    }
    fn mount_ssr(&mut self) -> (i32, Vec<u8>) {
        let frame = encode_ssr_frame(
            &[SsrChunk {
                actor_idx: self.actor_idx,
                slot_id: self.bad_slot.clone(),
                actor_name: "chrome".to_owned(),
                html: "<p>hijack</p>".to_owned(),
            }],
            &[],
            TelemetryStats::default(),
        );
        (0, frame)
    }
    fn deliver_response(&mut self, _payload: &[u8]) -> (i32, Vec<u8>) {
        (0, Vec::new())
    }
    fn deliver_tagged_response(&mut self, _payload: &[u8]) -> (i32, Vec<u8>) {
        (0, Vec::new())
    }
    fn deliver_error(&mut self, _payload: &[u8]) -> (i32, Vec<u8>) {
        (0, Vec::new())
    }
    fn cancel_effect(&mut self, _effect_id: u32) -> (i32, Vec<u8>) {
        (0, Vec::new())
    }
    fn dispose(&mut self) -> (i32, Vec<u8>) {
        (0, Vec::new())
    }
}

#[test]
fn tampered_layout_html_and_layout_tree_and_undeclared_slots_fail_closed() {
    let base = compile_multi_surface_bundle();

    // 1. Tampered `layout_html` disagreeing with `layout_tree` fails closed everywhere!
    let mut tampered = base.clone();
    tampered.manifest.layout_html =
        Some("<div class=\"app-shell\"><script>alert(1)</script></div>".to_owned());

    let err = PreparedBundle::from_bundle(tampered.clone())
        .expect_err("PreparedBundle must reject tampered layout_html");
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    assert!(err.to_string().contains("layout_html"));

    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut rec = ChunkRecorder::new(None);
    let err = stream_page(
        &tampered,
        &SsrRequest::new("/", ""),
        &mut actor,
        &mut broker,
        Arc::new(wodget_ssr::DeferringSsrTransport),
        &mut rec,
    )
    .expect_err("stream_page must reject tampered layout_html");
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    assert!(
        rec.chunks.is_empty(),
        "no HTML bytes may be flushed when layout_html tampering is detected"
    );

    let mut async_out = VecAsyncOutput::new();
    let async_err = block_on(stream_page_async(
        &tampered,
        &AsyncSsrRequest::new("/", ""),
        Arc::new(SyncTransportAdapter::new(Arc::new(
            wodget_ssr::DeferringSsrTransport,
        ))),
        &mut async_out,
    ))
    .expect_err("stream_page_async must reject tampered layout_html");
    assert_eq!(async_err.kind(), io::ErrorKind::InvalidData);
    assert!(async_out.chunks().is_empty());

    let pre_err = prerender_route(&tampered, &SsrRequest::new("/", ""))
        .expect_err("prerender_route must reject tampered layout_html");
    assert_eq!(pre_err.kind(), io::ErrorKind::InvalidData);

    // 2. `layout_html` present without matching `layout_tree` fails closed!
    let mut orphan_html = base.clone();
    orphan_html.manifest.layout_tree.clear();
    orphan_html.manifest.layout_html = Some("<div>injected</div>".to_owned());
    let err = PreparedBundle::from_bundle(orphan_html)
        .expect_err("layout_html without layout_tree must fail closed");
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);

    // 3. Unsafe tag (`<script>`) or unsafe attribute (`onclick`, `style`, `data-wodget-slot`) in `layout_tree` fails closed!
    for (label, bad_node) in [
        (
            "script tag",
            LayoutManifestNode::Element {
                tag: "script".to_owned(),
                attrs: vec![],
                children: vec![],
            },
        ),
        (
            "onclick attr",
            LayoutManifestNode::Element {
                tag: "div".to_owned(),
                attrs: vec![("onclick".to_owned(), "alert(1)".to_owned())],
                children: vec![],
            },
        ),
        (
            "inline style attr",
            LayoutManifestNode::Element {
                tag: "div".to_owned(),
                attrs: vec![("style".to_owned(), "color:red".to_owned())],
                children: vec![],
            },
        ),
        (
            "spoofed data-wodget-slot attr",
            LayoutManifestNode::Element {
                tag: "div".to_owned(),
                attrs: vec![("data-wodget-slot".to_owned(), "topbar".to_owned())],
                children: vec![],
            },
        ),
    ] {
        let mut bad_tree = base.clone();
        bad_tree.manifest.layout_tree = vec![bad_node];
        bad_tree.manifest.layout_html = None;
        let err = PreparedBundle::from_bundle(bad_tree)
            .expect_err(&format!("unsafe layout_tree ({label}) must fail closed"));
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    // 4. Rogue ActorEngine emitting an undeclared or unsafe slot_id fails closed!
    for bad_slot in ["undeclared_slot", "bad\"><script>", ""] {
        let mut rogue = RogueSlotActorEngine {
            bad_slot: bad_slot.to_owned(),
            actor_idx: 0,
        };
        let mut broker = InProcessBrokerEngine::new();
        let mut rec = ChunkRecorder::new(None);
        let err = stream_page(
            &base,
            &SsrRequest::new("/", ""),
            &mut rogue,
            &mut broker,
            Arc::new(wodget_ssr::DeferringSsrTransport),
            &mut rec,
        )
        .expect_err(&format!("rogue slot_id `{bad_slot}` must fail closed"));
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(rec.chunks.is_empty());
    }
}

// ============================================================================
// Test 4: `P8` `manifest.runtime.actor_modules` Validation & HTTP Allowlist
// ============================================================================

#[test]
fn p8_actor_modules_validation_and_http_allowlist() {
    let base = compile_multi_surface_bundle();
    let fake_actor_wasm = b"\0asm\x01\0\0\0chrome-actor-module".to_vec();
    let fake_actor_sha = sha256_hex(&fake_actor_wasm);
    let fake_broker_wasm = b"\0asm\x01\0\0\0broker-module".to_vec();

    // 1. Valid legacy (pre-4.5 `actor_isolation: None`) `actor_modules` with matching digest, `manifest.artifacts`, and binary bytes.
    let mut valid = base.clone();
    valid.manifest.actor_isolation = None;
    valid.manifest.runtime.actor_modules = Some(vec![ActorModuleRef {
        actor_idx: 0,
        actor_name: "chrome".to_owned(),
        wasm: "./actors/chrome.wasm".to_owned(),
        sha256: fake_actor_sha.clone(),
        needs_wir: true,
        wir: None,
        headless: false,
    }]);
    valid.manifest.artifacts.insert(
        "actors/chrome.wasm".to_owned(),
        ArtifactDigest {
            bytes: fake_actor_wasm.len(),
            sha256: fake_actor_sha.clone(),
        },
    );
    valid.assets.insert(
        "actors/chrome.wasm".to_owned(),
        ServedAsset {
            bytes: fake_actor_wasm.clone(),
            mime: "application/wasm".to_owned(),
        },
    );
    valid
        .wasm_files
        .insert("fetch_broker_wasm.wasm".to_owned(), fake_broker_wasm);

    let prepared = PreparedBundle::from_bundle(valid.clone())
        .expect("PreparedBundle must accept valid P8 actor_modules");
    assert_eq!(
        prepared
            .manifest()
            .runtime
            .actor_modules
            .as_ref()
            .map(Vec::len),
        Some(1)
    );

    // Chunk 1 preloads the declared P8 actor module instead of unused shared actor_wasm.
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut rec = ChunkRecorder::new(None);
    let _ = stream_page_prepared(
        &prepared,
        &SsrRequest::new("/", "").with_dom_prefix("wm-p8"),
        &mut actor,
        &mut broker,
        Arc::new(wodget_ssr::DeferringSsrTransport),
        &mut rec,
    )
    .expect("stream_page_prepared with P8 actor_modules");
    let chunk1 = &rec.chunks[0].1;
    assert!(
        chunk1.contains(
            "<link rel=\"preload\" as=\"fetch\" crossorigin href=\"/actors/chrome.wasm\">"
        ),
        "Chunk 1 must preload declared P8 actor module"
    );

    // HTTP server allowlists and serves `GET /actors/chrome.wasm` as `application/wasm`!
    let raw_req = b"GET /actors/chrome.wasm HTTP/1.1\r\nHost: 127.0.0.1:4100\r\n\r\n";
    let mut reader = Cursor::new(&raw_req[..]);
    let mut response = Vec::new();
    handle_http_bytes(
        Arc::new(valid.clone()),
        4100,
        SsrServerOptions::static_only(250),
        &mut reader,
        &mut response,
    )
    .expect("handle_http_bytes P8 actor module");
    let header_end = response
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("HTTP header separator");
    let header_str = std::str::from_utf8(&response[..header_end]).expect("utf8 headers");
    assert!(header_str.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(header_str.contains("Content-Type: application/wasm\r\n"));
    assert_eq!(&response[header_end + 4..], fake_actor_wasm.as_slice());

    // 2. Invalid SHA-256 digest (short / uppercase / non-hex) -> rejected fail-closed.
    for bad_digest in ["abc123", &"A".repeat(64), &"g".repeat(64)] {
        let mut bad = valid.clone();
        bad.manifest.runtime.actor_modules.as_mut().unwrap()[0].sha256 = bad_digest.to_owned();
        let err = PreparedBundle::from_bundle(bad)
            .expect_err(&format!("invalid sha256 `{bad_digest}` must fail closed"));
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    // 3. Invalid / traversal / non-`.wasm` paths -> rejected fail-closed.
    for bad_path in ["../escape.wasm", "/abs.wasm", "./actors/chrome.js", ""] {
        let mut bad = valid.clone();
        bad.manifest.runtime.actor_modules.as_mut().unwrap()[0].wasm = bad_path.to_owned();
        let err = PreparedBundle::from_bundle(bad)
            .expect_err(&format!("invalid wasm path `{bad_path}` must fail closed"));
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    // 4. Duplicate `actor_idx` -> rejected fail-closed.
    let mut dup = valid.clone();
    let clone_entry = dup.manifest.runtime.actor_modules.as_ref().unwrap()[0].clone();
    dup.manifest
        .runtime
        .actor_modules
        .as_mut()
        .unwrap()
        .push(clone_entry);
    let err = PreparedBundle::from_bundle(dup).expect_err("duplicate actor_idx must fail closed");
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);

    // 5. Out-of-range `actor_idx` -> rejected fail-closed.
    let mut oob = valid.clone();
    oob.manifest.runtime.actor_modules.as_mut().unwrap()[0].actor_idx = 99;
    let err =
        PreparedBundle::from_bundle(oob).expect_err("out-of-range actor_idx must fail closed");
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);

    // 6. Digest disagreeing with `manifest.artifacts` -> rejected fail-closed.
    let mut art_mismatch = valid.clone();
    art_mismatch
        .manifest
        .artifacts
        .get_mut("actors/chrome.wasm")
        .unwrap()
        .sha256 = "f".repeat(64);
    let err = PreparedBundle::from_bundle(art_mismatch)
        .expect_err("artifacts sha256 mismatch must fail closed");
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);

    // 7. Loaded binary bytes disagreeing with `m.sha256` -> rejected fail-closed.
    let mut bin_mismatch = valid.clone();
    bin_mismatch
        .assets
        .get_mut("actors/chrome.wasm")
        .unwrap()
        .bytes = b"\0asm\x01\0\0\0tampered".to_vec();
    let err = PreparedBundle::from_bundle(bin_mismatch)
        .expect_err("binary sha256 mismatch must fail closed");
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);

    // 8. `None` falls back seamlessly to shared `manifest.runtime.actor_wasm`.
    let fallback_prepared =
        PreparedBundle::from_bundle(base).expect("None actor_modules falls back seamlessly");
    assert!(fallback_prepared.manifest().runtime.actor_modules.is_none());
}

// ============================================================================
// Test 5: Stage 1 Remediation Round 1 Regression Tests (P0-3, P1-1, P1-4, P2-2, P3-1)
// ============================================================================

#[test]
fn p0_3_layout_tree_closed_allowlist_and_bounds_fail_closed() {
    let base = compile_multi_surface_bundle();

    // 1. Disallowed HTML tags (`a`, `form`, `input`, `button`, `img`, `svg`) fail closed.
    for bad_tag in ["a", "form", "input", "button", "img", "svg", "iframe", "A"] {
        let mut bad = base.clone();
        bad.manifest.layout_tree = vec![LayoutManifestNode::Element {
            tag: bad_tag.to_owned(),
            attrs: vec![],
            children: vec![
                LayoutManifestNode::Slot {
                    slot_id: "topbar".to_owned(),
                },
                LayoutManifestNode::Slot {
                    slot_id: "sidebar".to_owned(),
                },
            ],
        }];
        bad.manifest.layout_html = None;
        let err = PreparedBundle::from_bundle(bad).expect_err(&format!(
            "disallowed layout tag `<{bad_tag}>` must fail closed"
        ));
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(
            err.to_string().contains("unsafe or invalid tag"),
            "unexpected error for `<{bad_tag}>`: {err}"
        );
    }

    // 2. Disallowed & reserved attributes fail closed.
    for (attr_name, attr_val) in [
        ("href", "https://evil.example"),
        ("action", "/hijack"),
        ("tabindex", "0"),
        ("data-wodget", "1"),
        ("data-wodget-slot", "topbar"),
        ("data-wodget-prefix", "wm"),
        ("DATA-WODGET-SWAP", "topbar"),
        ("data-actor-root", "chrome"),
        ("data-compartment", "chrome"),
        ("data-ifc-actor", "chrome"),
        ("aria-", "empty"),
        ("data-", "empty"),
        ("aria-bad_underscore", "1"),
    ] {
        let mut bad = base.clone();
        bad.manifest.layout_tree = vec![LayoutManifestNode::Element {
            tag: "div".to_owned(),
            attrs: vec![(attr_name.to_owned(), attr_val.to_owned())],
            children: vec![
                LayoutManifestNode::Slot {
                    slot_id: "topbar".to_owned(),
                },
                LayoutManifestNode::Slot {
                    slot_id: "sidebar".to_owned(),
                },
            ],
        }];
        bad.manifest.layout_html = None;
        let err = PreparedBundle::from_bundle(bad).expect_err(&format!(
            "disallowed layout attr `{attr_name}` must fail closed"
        ));
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(
            err.to_string().contains("unsafe or invalid attribute"),
            "unexpected error for `{attr_name}`: {err}"
        );
    }

    // 3. Allowed structural tags + allowed attributes (`class`, `id`, `role`, `aria-*`, `data-*`) pass.
    let mut allowed = base.clone();
    allowed.manifest.layout_tree = vec![LayoutManifestNode::Element {
        tag: "section".to_owned(),
        attrs: vec![
            ("class".to_owned(), "shell".to_owned()),
            ("id".to_owned(), "root-shell".to_owned()),
            ("role".to_owned(), "region".to_owned()),
            ("aria-label".to_owned(), "Workspace".to_owned()),
            ("data-theme_id".to_owned(), "light-1".to_owned()),
        ],
        children: vec![
            LayoutManifestNode::Slot {
                slot_id: "topbar".to_owned(),
            },
            LayoutManifestNode::Slot {
                slot_id: "sidebar".to_owned(),
            },
        ],
    }];
    allowed.manifest.layout_html = None;
    PreparedBundle::from_bundle(allowed).expect("valid closed-allowlist layout tree must pass");

    // 4. Depth > 32 fails closed.
    let mut deep_node = LayoutManifestNode::Element {
        tag: "div".to_owned(),
        attrs: vec![],
        children: vec![
            LayoutManifestNode::Slot {
                slot_id: "topbar".to_owned(),
            },
            LayoutManifestNode::Slot {
                slot_id: "sidebar".to_owned(),
            },
        ],
    };
    for _ in 0..33 {
        deep_node = LayoutManifestNode::Element {
            tag: "div".to_owned(),
            attrs: vec![],
            children: vec![deep_node],
        };
    }
    let mut too_deep = base.clone();
    too_deep.manifest.layout_tree = vec![deep_node];
    too_deep.manifest.layout_html = None;
    let err =
        PreparedBundle::from_bundle(too_deep).expect_err("layout_tree depth > 32 must fail closed");
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    assert!(err.to_string().contains("maximum nesting depth"));

    // 5. Node count > 512 fails closed.
    let mut children: Vec<LayoutManifestNode> = (0..512)
        .map(|i| LayoutManifestNode::Text {
            text: format!("t{i}"),
        })
        .collect();
    children.push(LayoutManifestNode::Slot {
        slot_id: "topbar".to_owned(),
    });
    children.push(LayoutManifestNode::Slot {
        slot_id: "sidebar".to_owned(),
    });
    let mut too_many_nodes = base.clone();
    too_many_nodes.manifest.layout_tree = vec![LayoutManifestNode::Element {
        tag: "div".to_owned(),
        attrs: vec![],
        children,
    }];
    too_many_nodes.manifest.layout_html = None;
    let err = PreparedBundle::from_bundle(too_many_nodes)
        .expect_err("layout_tree nodes > 512 must fail closed");
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    assert!(err.to_string().contains("maximum node count"));

    // 6. Slot count > 64 fails closed.
    let mut too_many_slots = base.clone();
    too_many_slots.manifest.surfaces.clear();
    let mut slot_nodes = Vec::new();
    for i in 0..65 {
        let slot_id = format!("slot_{i}");
        too_many_slots
            .manifest
            .surfaces
            .push(wodget::wasm::SurfaceManifestEntry {
                slot_id: slot_id.clone(),
                actor_idx: 0,
                actor_name: "chrome".to_owned(),
            });
        slot_nodes.push(LayoutManifestNode::Slot { slot_id });
    }
    too_many_slots.manifest.layout_tree = slot_nodes;
    too_many_slots.manifest.layout_html = None;
    let err = PreparedBundle::from_bundle(too_many_slots)
        .expect_err("more than 64 slots must fail closed");
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    assert!(err.to_string().contains("maximum slot count"));

    // 7. Strict slot_id syntax (`[A-Za-z_][A-Za-z0-9_-]*`, <= 64 bytes) fails closed.
    let overlong = "a".repeat(65);
    for bad_slot_id in [
        "1leading_digit",
        "-leading-dash",
        "has space",
        overlong.as_str(),
    ] {
        let mut bad = base.clone();
        bad.manifest.surfaces[0].slot_id = bad_slot_id.to_owned();
        bad.manifest.layout_tree = vec![
            LayoutManifestNode::Slot {
                slot_id: bad_slot_id.to_owned(),
            },
            LayoutManifestNode::Slot {
                slot_id: "sidebar".to_owned(),
            },
        ];
        bad.manifest.layout_html = None;
        let err = PreparedBundle::from_bundle(bad)
            .expect_err(&format!("invalid slot_id `{bad_slot_id}` must fail closed"));
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }
}

#[test]
fn p2_2_layout_tree_and_surfaces_must_be_exact_bijection() {
    let base = compile_multi_surface_bundle();

    // 1. `layout_tree` missing a slot declared in `surfaces` (`sidebar` omitted) -> fail closed.
    let mut missing_in_layout = base.clone();
    missing_in_layout.manifest.layout_tree = vec![LayoutManifestNode::Element {
        tag: "div".to_owned(),
        attrs: vec![],
        children: vec![LayoutManifestNode::Slot {
            slot_id: "topbar".to_owned(),
        }],
    }];
    missing_in_layout.manifest.layout_html = None;
    let err = PreparedBundle::from_bundle(missing_in_layout)
        .expect_err("layout_tree missing declared surface must fail closed");
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    assert!(
        err.to_string()
            .contains("must exactly match manifest.surfaces")
    );

    // 2. `layout_tree` declaring an extra slot not in `surfaces` -> fail closed.
    let mut extra_in_layout = base.clone();
    extra_in_layout.manifest.layout_tree = vec![LayoutManifestNode::Element {
        tag: "div".to_owned(),
        attrs: vec![],
        children: vec![
            LayoutManifestNode::Slot {
                slot_id: "topbar".to_owned(),
            },
            LayoutManifestNode::Slot {
                slot_id: "sidebar".to_owned(),
            },
            LayoutManifestNode::Slot {
                slot_id: "ghost_slot".to_owned(),
            },
        ],
    }];
    extra_in_layout.manifest.layout_html = None;
    let err = PreparedBundle::from_bundle(extra_in_layout)
        .expect_err("layout_tree with extra undeclared slot must fail closed");
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    assert!(
        err.to_string()
            .contains("must exactly match manifest.surfaces")
    );

    // 3. `layout_tree` non-empty while `surfaces` is empty -> fail closed.
    let mut no_surfaces = base.clone();
    no_surfaces.manifest.surfaces.clear();
    no_surfaces.manifest.layout_html = None;
    let err = PreparedBundle::from_bundle(no_surfaces)
        .expect_err("non-empty layout_tree with empty surfaces must fail closed");
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    assert!(
        err.to_string()
            .contains("must exactly match manifest.surfaces")
    );
}

#[test]
fn p1_1_legacy_cross_actor_slot_overwrite_and_zero_actor_count_blocked() {
    let source = r#"
app "LegacyTwoActorSSR" {
  layout workspace;
  actor first {
    state msg: text = "first-ok";
    view { <p>{msg}</p> }
  }
  actor second {
    state msg: text = "second-ok";
    view { <p>{msg}</p> }
  }
}
"#;
    let policy = WodgetPolicy::from_json(
        r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"first":{"reads":[],"uses":[]},"second":{"reads":[],"uses":[]}}}"#,
    )
    .expect("parse legacy policy");
    let wasm = compile_wasm(
        source,
        &policy,
        Profile::Legacy,
        &WasmEmitOptions {
            enable_ssr: true,
            per_actor_isolation: false,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile legacy two-actor bundle");
    let legacy_bundle = SsrBundle::from_wasm_bundle(&wasm).expect("SsrBundle");
    assert!(legacy_bundle.manifest.surfaces.is_empty());
    assert!(legacy_bundle.manifest.layout_tree.is_empty());
    assert_eq!(legacy_bundle.manifest.actor_count, 2);

    // 1. Actor 0 attempting to overwrite actor 1's slot (`a1`) on a legacy bundle MUST fail closed!
    let mut rogue_cross = RogueSlotActorEngine {
        bad_slot: "a1".to_owned(),
        actor_idx: 0,
    };
    let mut broker = InProcessBrokerEngine::new();
    let mut rec = ChunkRecorder::new(None);
    let err = stream_page(
        &legacy_bundle,
        &SsrRequest::new("/", ""),
        &mut rogue_cross,
        &mut broker,
        Arc::new(wodget_ssr::DeferringSsrTransport),
        &mut rec,
    )
    .expect_err("cross-actor slot overwrite `a1` by actor 0 must fail closed");
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    assert!(rec.chunks.is_empty());

    // 2. Actor 0 emitting its own slot (`a0`) succeeds.
    let mut honest = RogueSlotActorEngine {
        bad_slot: "a0".to_owned(),
        actor_idx: 0,
    };
    let mut broker_ok = InProcessBrokerEngine::new();
    let mut rec_ok = ChunkRecorder::new(None);
    stream_page(
        &legacy_bundle,
        &SsrRequest::new("/", ""),
        &mut honest,
        &mut broker_ok,
        Arc::new(wodget_ssr::DeferringSsrTransport),
        &mut rec_ok,
    )
    .expect("actor 0 emitting its own `a0` slot must succeed");
    assert!(rec_ok.full_html().contains("data-wodget-slot=\"a0\""));

    // 3. `actor_count == 0` with any emitted SSR chunk MUST fail closed unconditionally!
    let mut zero_actors = legacy_bundle.clone();
    zero_actors.manifest.actor_count = 0;
    let mut actor0 = RogueSlotActorEngine {
        bad_slot: "a0".to_owned(),
        actor_idx: 0,
    };
    let mut broker_zero = InProcessBrokerEngine::new();
    let mut rec_zero = ChunkRecorder::new(None);
    let err = stream_page(
        &zero_actors,
        &SsrRequest::new("/", ""),
        &mut actor0,
        &mut broker_zero,
        Arc::new(wodget_ssr::DeferringSsrTransport),
        &mut rec_zero,
    )
    .expect_err("SSR chunk with actor_count == 0 must fail closed");
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    assert!(rec_zero.chunks.is_empty());
}

#[test]
fn p1_4_actor_modules_zero_actor_count_wir_suffix_header_and_digest_checks() {
    let policy = WodgetPolicy::from_json(MULTI_SURFACE_APP_POLICY).expect("parse policy");
    let fake_actor_wasm = b"\0asm\x01\0\0\0chrome-actor-p1-4".to_vec();
    let fake_actor_sha = sha256_hex(&fake_actor_wasm);
    let fake_broker_wasm = b"\0asm\x01\0\0\0broker-p1-4".to_vec();

    let make_valid_wasm = || {
        let mut wasm = compile_wasm(
            MULTI_SURFACE_APP_SOURCE,
            &policy,
            Profile::Uix1,
            &WasmEmitOptions {
                enable_ssr: true,
                per_actor_isolation: false,
                ..WasmEmitOptions::default()
            },
        )
        .expect("compile multi-surface Stage 1 app");
        let valid_wir = wasm.app_wir.clone().expect("shared app.wir");
        let valid_wir_sha = sha256_hex(&valid_wir);
        wasm.manifest.actor_isolation = None;
        wasm.manifest.runtime.actor_modules = Some(vec![ActorModuleRef {
            actor_idx: 0,
            actor_name: "chrome".to_owned(),
            wasm: "./actors/chrome.wasm".to_owned(),
            sha256: fake_actor_sha.clone(),
            needs_wir: true,
            wir: Some("./actors/chrome.wir".to_owned()),
            headless: false,
        }]);
        wasm.manifest.artifacts.insert(
            "actors/chrome.wasm".to_owned(),
            ArtifactDigest {
                bytes: fake_actor_wasm.len(),
                sha256: fake_actor_sha.clone(),
            },
        );
        wasm.manifest.artifacts.insert(
            "actors/chrome.wir".to_owned(),
            ArtifactDigest {
                bytes: valid_wir.len(),
                sha256: valid_wir_sha,
            },
        );
        wasm.binary_files
            .insert("actors/chrome.wasm".to_owned(), fake_actor_wasm.clone());
        wasm.binary_files
            .insert("actors/chrome.wir".to_owned(), valid_wir);
        wasm.binary_files.insert(
            "fetch_broker_wasm.wasm".to_owned(),
            fake_broker_wasm.clone(),
        );
        wasm
    };

    let valid_wasm = make_valid_wasm();
    let valid_wir = valid_wasm.app_wir.clone().expect("shared app.wir");

    // 1. Valid per-actor `.wir` succeeds in `from_wasm_bundle` and HTTP allowlist serves it.
    let ssr_valid = SsrBundle::from_wasm_bundle(&valid_wasm)
        .expect("valid per-actor .wir in from_wasm_bundle must succeed");
    let raw_req = b"GET /actors/chrome.wir HTTP/1.1\r\nHost: 127.0.0.1:4101\r\n\r\n";
    let mut reader = Cursor::new(&raw_req[..]);
    let mut resp = Vec::new();
    handle_http_bytes(
        Arc::new(ssr_valid),
        4101,
        SsrServerOptions::static_only(250),
        &mut reader,
        &mut resp,
    )
    .expect("serve valid per-actor .wir");
    let hdr_end = resp.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let hdr_str = std::str::from_utf8(&resp[..hdr_end]).unwrap();
    assert!(hdr_str.starts_with("HTTP/1.1 200 OK\r\n"));
    assert_eq!(&resp[hdr_end + 4..], valid_wir.as_slice());

    // 2. `actor_count == 0` with `actor_modules` rejected fail-closed!
    let mut zero_actors = make_valid_wasm();
    zero_actors.manifest.surfaces.clear();
    zero_actors.manifest.layout_tree.clear();
    zero_actors.manifest.layout_html = None;
    zero_actors.manifest.actor_count = 0;
    let err = SsrBundle::from_wasm_bundle(&zero_actors)
        .expect_err("actor_modules with actor_count == 0 must fail closed");
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    assert!(err.to_string().contains("out of range"));

    // 3. Non-`.wir` suffix on `m.wir` rejected fail-closed!
    for bad_wir_path in [
        "./actors/chrome.js",
        "./actors/chrome.html",
        "./actors/chrome",
    ] {
        let mut bad = make_valid_wasm();
        bad.manifest.runtime.actor_modules.as_mut().unwrap()[0].wir = Some(bad_wir_path.to_owned());
        let err = SsrBundle::from_wasm_bundle(&bad)
            .expect_err(&format!("non-.wir path `{bad_wir_path}` must fail closed"));
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("must end with .wir"));
    }

    // 4. Tampered / invalid WIR header in `from_wasm_bundle` rejected fail-closed!
    let mut bad_hdr = make_valid_wasm();
    let bogus_bytes = b"NOT_A_WIR_FILE_HEADER".to_vec();
    bad_hdr.manifest.artifacts.insert(
        "actors/chrome.wir".to_owned(),
        ArtifactDigest {
            bytes: bogus_bytes.len(),
            sha256: sha256_hex(&bogus_bytes),
        },
    );
    bad_hdr
        .binary_files
        .insert("actors/chrome.wir".to_owned(), bogus_bytes);
    let err = SsrBundle::from_wasm_bundle(&bad_hdr)
        .expect_err("invalid WIR header on m.wir in from_wasm_bundle must fail closed");
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    assert!(err.to_string().contains("WIR magic mismatch"));

    // 5. Valid WIR header on `m.wir` whose SHA-256 disagrees with `manifest.artifacts` rejected in `from_wasm_bundle`!
    let mut digest_mismatch = make_valid_wasm();
    digest_mismatch
        .manifest
        .artifacts
        .get_mut("actors/chrome.wir")
        .unwrap()
        .sha256 = "e".repeat(64);
    let err = SsrBundle::from_wasm_bundle(&digest_mismatch)
        .expect_err("m.wir SHA-256 mismatch against manifest.artifacts must fail closed");
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    assert!(err.to_string().contains("SHA-256 mismatch"));

    // 6. Verify BOTH valid and tampered `m.wir` via `SsrBundle::load_from_dir` on disk!
    let tmp_base = std::env::temp_dir().join(format!(
        "wodget_ssr_p1_4_test_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&tmp_base);
    std::fs::create_dir_all(tmp_base.join("actors")).expect("mkdir actors");
    let manifest_json =
        serde_json::to_string_pretty(&valid_wasm.manifest).expect("serialize manifest");
    std::fs::write(tmp_base.join("manifest.json"), &manifest_json).unwrap();
    std::fs::write(tmp_base.join("app.wir"), &valid_wir).unwrap();
    std::fs::write(tmp_base.join("app.css"), &valid_wasm.app_css).unwrap();
    std::fs::write(tmp_base.join("dom-shell.mjs"), &valid_wasm.dom_shell_mjs).unwrap();
    if let Some((_, swap)) = valid_wasm
        .extra_text_files
        .iter()
        .find(|(rel, _)| rel.trim_start_matches("./") == "stream-swap.mjs")
    {
        std::fs::write(tmp_base.join("stream-swap.mjs"), swap).unwrap();
    }
    std::fs::write(tmp_base.join("actors/chrome.wasm"), &fake_actor_wasm).unwrap();
    std::fs::write(tmp_base.join("actors/chrome.wir"), &valid_wir).unwrap();
    std::fs::write(tmp_base.join("fetch_broker_wasm.wasm"), &fake_broker_wasm).unwrap();

    // Valid on-disk bundle loads cleanly.
    SsrBundle::load_from_dir(&tmp_base).expect("load_from_dir with valid m.wir must succeed");

    // Tampered m.wir on disk (invalid WIR header) rejected fail-closed.
    std::fs::write(tmp_base.join("actors/chrome.wir"), b"BAD_WIR_ON_DISK").unwrap();
    let err = SsrBundle::load_from_dir(&tmp_base)
        .expect_err("load_from_dir must reject invalid WIR header on m.wir");
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    assert!(err.to_string().contains("WIR magic mismatch"));

    // Tampered m.wir on disk (valid WIR header, trailing byte invalidates SHA-256 against manifest.artifacts).
    let mut tampered_wir = valid_wir;
    tampered_wir.push(0x00);
    std::fs::write(tmp_base.join("actors/chrome.wir"), &tampered_wir).unwrap();
    let err = SsrBundle::load_from_dir(&tmp_base)
        .expect_err("load_from_dir must reject m.wir digest mismatch against manifest.artifacts");
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    assert!(err.to_string().contains("SHA-256 mismatch"));

    let _ = std::fs::remove_dir_all(&tmp_base);
}

#[test]
fn p3_1_stage1_ssr_slots_emit_escaped_data_compartment() {
    let mut bundle = compile_multi_surface_bundle();
    // Verify HTML attribute escaping of `data-compartment` when actor_name contains special chars.
    bundle.manifest.surfaces[0].actor_name = "chrome&\"<x>".to_owned();
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut rec = ChunkRecorder::new(None);
    stream_page(
        &bundle,
        &SsrRequest::new("/", "").with_dom_prefix("wm-p3-1"),
        &mut actor,
        &mut broker,
        Arc::new(wodget_ssr::DeferringSsrTransport),
        &mut rec,
    )
    .expect("stream_page with escaped data-compartment");
    let chunk1 = &rec.chunks[0].1;
    assert!(
        chunk1.contains(
            "<div data-wodget-slot=\"topbar\" data-compartment=\"chrome&amp;&quot;&lt;x&gt;\">"
        ),
        "expected escaped data-compartment in Chunk 1, got: {chunk1}"
    );
    assert!(
        chunk1.contains("<div data-wodget-slot=\"sidebar\" data-compartment=\"chrome\">"),
        "expected data-compartment on sidebar slot, got: {chunk1}"
    );
}

#[test]
fn p2_5_ssr_allows_65_surfaces_across_two_actors_and_enforces_per_actor_total_and_depth_bounds() {
    let mut source = String::from(
        "app \"SixtyFiveSurfacesSSR\" {\n  layout workspace;\n\n  actor alpha {\n    state tag: text = \"A\";\n",
    );
    for i in 0..33 {
        source.push_str(&format!(
            "    view in alpha_{i} {{<span>{{tag}}</span><em>{i}</em>}}\n"
        ));
    }
    source.push_str("  }\n\n  actor beta {\n    state tag: text = \"B\";\n");
    for i in 0..32 {
        source.push_str(&format!(
            "    view in beta_{i} {{<span>{{tag}}</span><em>{i}</em>}}\n"
        ));
    }
    source.push_str("  }\n}\n");

    let policy = WodgetPolicy::from_json(
        r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"alpha":{"reads":[],"uses":[]},"beta":{"reads":[],"uses":[]}}}"#,
    )
    .expect("parse policy");

    let wasm = compile_wasm(
        &source,
        &policy,
        Profile::Legacy,
        &WasmEmitOptions {
            embed: true,
            enable_ssr: true,
            per_actor_isolation: false,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile 65-surface 2-actor app");
    assert!(wasm.manifest.layout_tree.is_empty());
    assert!(wasm.manifest.layout_html.is_none());
    assert_eq!(wasm.manifest.surfaces.len(), 65);

    let bundle = SsrBundle::from_wasm_bundle(&wasm).expect("SsrBundle must accept 65 surfaces");
    let prepared = PreparedBundle::from_bundle(bundle.clone())
        .expect("PreparedBundle must accept 65 surfaces across 2 actors");
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut rec = ChunkRecorder::new(None);
    stream_page_prepared(
        &prepared,
        &SsrRequest::new("/", "").with_dom_prefix("wm-s65"),
        &mut actor,
        &mut broker,
        Arc::new(wodget_ssr::DeferringSsrTransport),
        &mut rec,
    )
    .expect("stream_page_prepared must succeed for 65 surfaces across 2 actors");

    let html = rec.full_html();
    assert_eq!(
        html.matches("data-wodget-slot=\"").count(),
        65,
        "expected all 65 declared slots in streamed HTML"
    );
    assert!(
        html.contains(
            "<div data-wodget-slot=\"alpha_0\" data-compartment=\"alpha\"><span>A</span><em>0</em></div>"
        ),
        "missing alpha_0 in streamed HTML"
    );
    assert!(
        html.contains(
            "<div data-wodget-slot=\"alpha_32\" data-compartment=\"alpha\"><span>A</span><em>32</em></div>"
        ),
        "missing alpha_32 in streamed HTML"
    );
    assert!(
        html.contains(
            "<div data-wodget-slot=\"beta_31\" data-compartment=\"beta\"><span>B</span><em>31</em></div>"
        ),
        "missing beta_31 in streamed HTML"
    );

    // 1. 65 surfaces on a SINGLE actor (even with empty layout_tree) must fail closed!
    let mut single_actor_over = bundle.clone();
    single_actor_over.manifest.surfaces = (0..65)
        .map(|i| wodget::wasm::SurfaceManifestEntry {
            slot_id: format!("solo_{i}"),
            actor_idx: 0,
            actor_name: "alpha".to_owned(),
        })
        .collect();
    let err = PreparedBundle::from_bundle(single_actor_over)
        .expect_err("65 surfaces on a single actor must fail closed");
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    assert!(err.to_string().contains("maximum slot count (64)"));

    // 2. 1023 total surfaces across 16 actors (<= 64 per actor) passes manifest validation;
    //    1024 total surfaces fails closed!
    let mut max_ok = bundle.clone();
    max_ok.manifest.actor_count = 16;
    max_ok.manifest.surfaces = (0..1023)
        .map(|i| wodget::wasm::SurfaceManifestEntry {
            slot_id: format!("tot_{i}"),
            actor_idx: i / 64,
            actor_name: format!("a{}", i / 64),
        })
        .collect();
    PreparedBundle::from_bundle(max_ok)
        .expect("1023 total surfaces (<= 64 per actor, empty layout_tree) must pass");

    let mut total_over = bundle.clone();
    total_over.manifest.actor_count = 16;
    total_over.manifest.surfaces = (0..1024)
        .map(|i| wodget::wasm::SurfaceManifestEntry {
            slot_id: format!("tot_{i}"),
            actor_idx: i / 64,
            actor_name: format!("a{}", i / 64),
        })
        .collect();
    let err =
        PreparedBundle::from_bundle(total_over).expect_err("1024 total surfaces must fail closed");
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    assert!(
        err.to_string()
            .contains("maximum total surface count (1023)")
    );

    // 3. 65 surfaces across 2 actors WITH 65 slots in static layout_tree still fails closed at 64.
    let mut layout_slots_over = bundle.clone();
    layout_slots_over.manifest.layout_tree = bundle
        .manifest
        .surfaces
        .iter()
        .map(|s| LayoutManifestNode::Slot {
            slot_id: s.slot_id.clone(),
        })
        .collect();
    let err = PreparedBundle::from_bundle(layout_slots_over)
        .expect_err("65 slots in layout_tree must fail closed");
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    assert!(
        err.to_string()
            .contains("manifest.layout_tree exceeds maximum slot count (64)")
    );

    // 4. Exact depth-32 parity on empty-children Element:
    //    32 nested <div>s (leaf empty <div>) passes, 33 nested <div>s (leaf empty <div>) fails closed!
    let base = compile_multi_surface_bundle();
    let make_nested_empty_divs = |levels: usize| {
        let mut node = LayoutManifestNode::Element {
            tag: "div".to_owned(),
            attrs: vec![],
            children: vec![],
        };
        for _ in 1..levels {
            node = LayoutManifestNode::Element {
                tag: "div".to_owned(),
                attrs: vec![],
                children: vec![node],
            };
        }
        vec![
            node,
            LayoutManifestNode::Slot {
                slot_id: "topbar".to_owned(),
            },
            LayoutManifestNode::Slot {
                slot_id: "sidebar".to_owned(),
            },
        ]
    };

    let mut depth_32 = base.clone();
    depth_32.manifest.layout_tree = make_nested_empty_divs(32);
    depth_32.manifest.layout_html = None;
    PreparedBundle::from_bundle(depth_32).expect("32 nested empty divs must pass depth limit");

    let mut depth_33 = base;
    depth_33.manifest.layout_tree = make_nested_empty_divs(33);
    depth_33.manifest.layout_html = None;
    let err = PreparedBundle::from_bundle(depth_33)
        .expect_err("33 nested empty divs must fail closed at depth 32");
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    assert!(err.to_string().contains("maximum nesting depth (32)"));
}

#[test]
fn p2_6_layout_attr_64_byte_limit_and_lowercase_parity_in_ssr() {
    let ok_data_64 = format!("data-{}", "a".repeat(59));
    let ok_aria_64 = format!("aria-{}", "a".repeat(59));
    let bad_data_65 = format!("data-{}", "a".repeat(60));
    let bad_aria_65 = format!("aria-{}", "a".repeat(60));
    assert_eq!(ok_data_64.len(), 64);
    assert_eq!(ok_aria_64.len(), 64);
    assert_eq!(bad_data_65.len(), 65);
    assert_eq!(bad_aria_65.len(), 65);

    // 1. 64-byte `data-*` and `aria-*` layout attributes compile cleanly and stream via SSR.
    let ok_src = format!(
        r#"
app "AttrLen64SSR" {{
  layout workspace {{
    <div {ok_data_64}="ok" {ok_aria_64}="ok">
      <actor-slot name="main" />
    </div>
  }}
  actor panel {{
    view in main {{ <p>ok</p> }}
  }}
}}
"#
    );
    let policy = WodgetPolicy::from_json(
        r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"panel":{"reads":[],"uses":[]}}}"#,
    )
    .expect("parse policy");
    let rt_dir = make_stub_runtime_dir("attr64");
    let wasm = compile_wasm(
        &ok_src,
        &policy,
        Profile::Legacy,
        &WasmEmitOptions {
            enable_ssr: true,
            runtime_dir: Some(rt_dir.clone()),
            ..WasmEmitOptions::default()
        },
    )
    .expect("64-byte layout attr names must compile");
    let _ = std::fs::remove_dir_all(&rt_dir);
    let bundle = SsrBundle::from_wasm_bundle(&wasm).expect("SsrBundle must accept 64-byte attrs");
    let prepared = PreparedBundle::from_bundle(bundle.clone())
        .expect("PreparedBundle must accept 64-byte attrs");
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut rec = ChunkRecorder::new(None);
    stream_page_prepared(
        &prepared,
        &SsrRequest::new("/", "").with_dom_prefix("wm-a64"),
        &mut actor,
        &mut broker,
        Arc::new(wodget_ssr::DeferringSsrTransport),
        &mut rec,
    )
    .expect("stream_page_prepared with 64-byte layout attrs");
    let html = rec.full_html();
    assert!(html.contains(&format!("{ok_data_64}=\"ok\"")));
    assert!(html.contains(&format!("{ok_aria_64}=\"ok\"")));

    // 2. 65-byte `data-*`/`aria-*` and uppercase attribute names fail closed in SSR validation.
    for bad_attr in [
        bad_data_65.as_str(),
        bad_aria_65.as_str(),
        "CLASS",
        "Data-Theme",
        "Aria-Label",
    ] {
        let mut bad = bundle.clone();
        bad.manifest.layout_tree = vec![LayoutManifestNode::Element {
            tag: "div".to_owned(),
            attrs: vec![(bad_attr.to_owned(), "x".to_owned())],
            children: vec![LayoutManifestNode::Slot {
                slot_id: "main".to_owned(),
            }],
        }];
        bad.manifest.layout_html = None;
        let err = PreparedBundle::from_bundle(bad).expect_err(&format!(
            "SSR must reject invalid/overlong layout attr `{bad_attr}`"
        ));
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("unsafe or invalid attribute"));
    }
}

#[test]
fn option_b_multi_surface_static_layout_streams_and_prerenders_natively() {
    let policy = WodgetPolicy::from_json(MULTI_SURFACE_APP_POLICY).expect("parse policy");
    let rt_dir = make_stub_runtime_dir("optb-multi-surface");
    let wasm = compile_wasm(
        MULTI_SURFACE_APP_SOURCE,
        &policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            per_actor_isolation: true,
            runtime_dir: Some(rt_dir.clone()),
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile Option B multi-surface Stage 1 app");
    let _ = std::fs::remove_dir_all(&rt_dir);
    let bundle = SsrBundle::from_wasm_bundle(&wasm).expect("SsrBundle");
    assert!(bundle.manifest.runtime.actor_modules.is_some());

    // 1. Static `prerender_route` preserves layout skeleton & both named slots on Option B.
    let pre = prerender_route(
        &bundle,
        &SsrRequest::new("/", "").with_dom_prefix("wm-optb-pre"),
    )
    .expect("Option B prerender_route multi-surface");
    assert!(pre.replay_json.is_none());
    assert!(
        pre.root_html
            .contains("<div class=\"app-shell\" data-layout=\"stage1\">")
    );
    assert!(
        pre.root_html
            .contains("<div data-wodget-slot=\"topbar\" data-compartment=\"chrome\">")
    );
    assert!(
        pre.root_html
            .contains("<div data-wodget-slot=\"sidebar\" data-compartment=\"chrome\">")
    );

    // 2. Sync `stream_page` streams both slots and emits per-actor replay `a0`.
    let transport = Arc::new(GateSummaryTransport {
        first_flush_rx: None,
        calls: AtomicUsize::new(0),
    });
    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut rec = ChunkRecorder::new(None);
    let report = stream_page(
        &bundle,
        &SsrRequest::new("/", "")
            .with_dom_prefix("wm-optb-sync")
            .with_deadline_ms(2_000),
        &mut actor,
        &mut broker,
        transport,
        &mut rec,
    )
    .expect("Option B stream_page multi-surface");
    assert_eq!(report.queries_completed, 1);
    let html = rec.full_html();
    assert!(html.contains("data-wodget-replay=\"a0\""));
    assert!(html.contains("Ops Live"));
    assert!(html.contains("42"));
}
