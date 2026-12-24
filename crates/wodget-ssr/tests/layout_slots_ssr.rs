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

/// Extracts all `<script type="application/json" data-wodget-replay="...">` entries
/// from streamed HTML in document order.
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
    let slot_open = format!("<div data-wodget-slot=\"{slot_id}\">");
    let pos = html
        .find(&slot_open)
        .unwrap_or_else(|| panic!("missing slot `{slot_id}` in HTML"));
    let body = &html[pos + slot_open.len()..];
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
        "<div data-wodget-slot=\"topbar\"><div class=\"topbar-inner\"><span class=\"top-loading\">Loading topbar...</span></div></div>"
    ));
    assert!(chunk1.contains(
        "<div data-wodget-slot=\"sidebar\"><nav class=\"sidebar-inner\"><p class=\"side-loading\">Loading sidebar...</p></nav></div>"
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
    assert!(async_chunk1.contains("<div data-wodget-slot=\"topbar\">"));
    assert!(async_chunk1.contains("<div data-wodget-slot=\"sidebar\">"));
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
            .contains("<div data-wodget-slot=\"topbar\">")
    );
    assert!(
        prerendered
            .root_html
            .contains("<div data-wodget-slot=\"sidebar\">")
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
    let wasm = compile_wasm(
        source,
        &policy,
        Profile::Legacy,
        &WasmEmitOptions {
            embed: true,
            enable_ssr: true,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile surfaces-only app");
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
        html.contains("<div data-wodget-slot=\"host_top\"><header>Ready</header></div>"),
        "unexpected html: {html}"
    );
    assert!(
        html.contains("<div data-wodget-slot=\"host_side\"><aside>Ready</aside></div>"),
        "unexpected html: {html}"
    );
    verify_hydration_bind_slot_roots(
        bundle.wir_bytes.as_deref().expect("app.wir"),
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
        "<div data-wodget-slot=\"status_bar\"><span class=\"badge\">booting</span></div>"
    ));
    assert!(chunk1.contains("<div data-wodget-slot=\"detail_pane\"><p class=\"detail\">Cluster: <!--wt-->booting</p></div>"));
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

    // 1. Valid `actor_modules` with matching digest, `manifest.artifacts`, and binary bytes.
    let mut valid = base.clone();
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
