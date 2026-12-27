//! Stage 4 Option B Differential Oracle & Live Chromium Per-Actor Isolation Suite.
//!
//! Verifies:
//! 1. Per-actor `WIR1` slice isolation (`actor-{i}.wir` contains zero peer actor
//!    names, state literals, or peer-only stores/operations).
//! 2. Differential parity between Legacy Single-VM (`per_actor_isolation: false`)
//!    and Option B Per-Actor (`per_actor_isolation: true`) across SSR streaming
//!    (sync `stream_page` & async `stream_page_async`), `B06` shared-store
//!    relays via `CheckedRelayRouter` (`AI-05`/`AI-06`), `B07` cross-actor
//!    invalidation relays, and headless actors.
//! 3. Adversarial containment: tampered `AI-06` `flow_graph_relays` rejection,
//!    unauthorized `B06` store delivery rejection, transactional type-mismatch
//!    rollback, and isolated recipient retirement via `broker_retire_actor`.
//! 4. Explicit real headless Chromium CDP E2E verification (`#[ignore]`) against
//!    the freshly built `actor_wasm_runtime.wasm`, `actor_wasm_runtime_core.wasm`,
//!    and `fetch_broker_wasm.wasm` binaries covering live `B06`/`B07` relays,
//!    Option B SSR per-actor hydration, `P9` replay suppression, and isolated
//!    single-actor `HydrationMismatchError` recovery.

#![forbid(unsafe_code)]

mod common;

use actor_broker_checked::relay::{InvalidationEdge, RelayEdge, StoreReadGrant, StoreWriteGrant};
use actor_broker_checked::ssr_mediation::{
    admit_ssr_replay_store_entry, admit_ssr_replay_store_entry_sorted_counted,
    is_sorted_read_grants_exec,
};
use actor_wasm_runtime::{
    Runtime,
    ir_bin::{
        Action, Actor, CONC_DROP, DataStore, EffectIntent, Expr, InvalidationInput, LIFE_ACTOR,
        OP_QUERY, OperationSpec, Program, Resource, Stmt, StoreUpdateInput, decode_program,
        decode_response_frame,
        encode::{
            encode_deliver_invalidation, encode_deliver_response, encode_deliver_store_update,
            encode_deliver_store_update_batch, encode_program,
        },
    },
};
use fetch_broker_wasm::{
    Broker,
    unified::{
        InitRelaysInput, RouteInvalidationInput, RouteStoreWriteBatchInput,
        RouteStoreWriteBatchItem, RouteStoreWriteInput, decode_route_invalidation_output,
        decode_route_store_write_batch_output, decode_route_store_write_output, encode_init_relays,
        encode_route_invalidation, encode_route_store_write, encode_route_store_write_batch,
    },
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    env, fs,
    future::Future,
    io::{Cursor, Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    pin::Pin,
    process::{Command as ProcessCommand, Stdio},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    task::{Context, Poll, Wake, Waker},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use wodget::{
    check::Policy as WodgetPolicy,
    wasm::{
        ActorIsolationMode, ArtifactDigest, RelayManifest, WasmBundle, WasmEmitOptions,
        compile_wasm,
    },
    web::profile::Profile,
};
use wodget_ssr::{
    ActorEngine, ApiResponse, AsyncSsrOutput, AsyncSsrRequest, AsyncSsrTransport, BrokerEngine,
    ClosureSsrTransport, HttpApiHandler, InProcessActorEngine, InProcessBrokerEngine,
    MAX_ACTOR_REPLAY_STEPS, PreparedBundle, ServedAsset, SsrBundle, SsrCancellationToken,
    SsrHttpOutcome, SsrHttpRequest, SsrHttpServerConfig, SsrQueryOutcome, SsrQueryRequest,
    SsrRequest, SsrResourceAdmission, SsrServerOptions, SsrTransport, SyncTransportAdapter,
    VecAsyncOutput, handle_http_bytes, prerender_route, spawn_ssr_server, stream_page,
    stream_page_async, stream_page_prepared, stream_page_prepared_async,
};

const MULTI_ACTOR_OPTION_B_SOURCE: &str = r#"
app "Stage 4 Option B Differential App" {
  layout workspace {
    <main class="stage4-shell">
      <section class="writer-pane"><actor-slot name="writer_slot" /></section>
      <section class="reader-pane"><actor-slot name="reader_slot" /></section>
      <section class="bystander-pane"><actor-slot name="bystander_slot" /></section>
    </main>
  }

  record Empty {}
  record BootPayload { theme: text; count: number; }
  record NoteList { items: list<text>; version: number; }
  record SaveNoteReq { label: text; }
  record SaveNoteRes { ok: bool; }

  data shared {
    theme: text = "light";
    count: number = 0;
  }

  capability set_theme writes shared.theme;
  capability set_count writes shared.count;
  capability load_boot query(Empty) -> BootPayload;
  capability list_notes query(Empty) -> NoteList;
  capability save_note mutation(SaveNoteReq) -> SaveNoteRes invalidates list_notes;

  actor writer {
    uses load_boot, save_note, set_theme, set_count;
    reads shared;
    state saved_clicks: number = 0;
    resource boot: BootPayload = load_boot(Empty {});

    action bump_shared() {
      invoke set_theme("dark");
      invoke set_count(shared.count + 1);
    }

    action trigger_save() {
      let res = await save_note(SaveNoteReq { label: "note-a" });
      if (res.ok) {
        set saved_clicks = saved_clicks + 1;
      }
    }

    view in writer_slot {
      <div class="writer-box">
        <span class="writer-theme">{shared.theme}</span>
        <span class="writer-count">{shared.count}</span>
        <span class="writer-boot">{#if has_value(boot.data)}{value_or(boot.data, BootPayload { theme: "none", count: 0 }).theme}{:else}loading{/if}</span>
        <span class="writer-saves">{saved_clicks}</span>
        <button class="bump-btn" on:click={bump_shared()}>Bump Shared</button>
        <button class="save-btn" on:click={trigger_save()}>Save Note</button>
      </div>
    }
  }

  actor reader {
    uses list_notes;
    reads shared;
    resource notes: NoteList = list_notes(Empty {});
    derive is_intermediate_dark_zero: bool = shared.theme == "dark" && shared.count == 0;

    view in reader_slot {
      <div class="reader-box">
        <span class="reader-theme">{shared.theme}</span>
        <span class="reader-count">{shared.count}</span>
        {#if is_intermediate_dark_zero}<span class="reader-intermediate">INTERMEDIATE_DARK_ZERO</span>{/if}
        <span class="reader-version">{#if has_value(notes.data)}{value_or(notes.data, NoteList { items: [], version: 0 }).version}{:else}0{/if}</span>
      </div>
    }
  }

  actor bystander {
    state secret_marker: text = "bystander-private-token-991";

    view in bystander_slot {
      <div class="bystander-box">
        <span class="bystander-label">{secret_marker}</span>
      </div>
    }
  }

  headless actor auditor {
    reads shared;
    derive seen_theme: text = shared.theme;
  }
}
"#;

const MULTI_ACTOR_OPTION_B_POLICY: &str = r#"{
  "schema_version": 3,
  "data": {
    "shared": { "fields": { "theme": "text", "count": "number" } }
  },
  "capabilities": {
    "set_theme": { "store": "shared", "field": "theme" },
    "set_count": { "store": "shared", "field": "count" }
  },
  "records": {
    "Empty": {},
    "BootPayload": { "theme": "text", "count": "number" },
    "NoteList": { "items": { "list": "text" }, "version": "number" },
    "SaveNoteReq": { "label": "text" },
    "SaveNoteRes": { "ok": "bool" }
  },
  "providers": {
    "boot_api": { "transport": "json", "path": "/api/boot" },
    "notes_list_api": { "transport": "json", "path": "/api/notes/list" },
    "notes_save_api": { "transport": "json", "path": "/api/notes/save" }
  },
  "operations": {
    "load_boot": {
      "kind": "query",
      "input": { "record": "Empty" },
      "output": { "record": "BootPayload" },
      "binding": "boot_api"
    },
    "list_notes": {
      "kind": "query",
      "input": { "record": "Empty" },
      "output": { "record": "NoteList" },
      "binding": "notes_list_api"
    },
    "save_note": {
      "kind": "mutation",
      "input": { "record": "SaveNoteReq" },
      "output": { "record": "SaveNoteRes" },
      "binding": "notes_save_api",
      "invalidates": [{ "queries": ["list_notes"] }]
    }
  },
  "actors": {
    "writer": { "reads": ["shared"], "uses": ["load_boot", "save_note", "set_theme", "set_count"] },
    "reader": { "reads": ["shared"], "uses": ["list_notes"] },
    "bystander": { "reads": [], "uses": [] },
    "auditor": { "reads": ["shared"], "uses": [] }
  }
}"#;

fn block_on_std<F: Future>(fut: F) -> F::Output {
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

struct DifferentialTransport {
    notes_version: AtomicUsize,
}

impl SsrTransport for DifferentialTransport {
    fn execute_query(&self, req: &SsrQueryRequest) -> SsrQueryOutcome {
        match req.path.as_str() {
            "/api/boot" => SsrQueryOutcome::OkJson(r#"{"theme":"solar","count":7}"#.to_owned()),
            "/api/notes/list" => {
                let ver = self.notes_version.fetch_add(1, Ordering::SeqCst) + 1;
                SsrQueryOutcome::OkJson(format!(r#"{{"items":["a","b"],"version":{ver}}}"#))
            }
            other => SsrQueryOutcome::Error {
                code: "not_found".to_owned(),
                message: format!("unexpected path {other}"),
            },
        }
    }
}

fn build_init_relays_input(actor_count: usize, relays: &RelayManifest) -> InitRelaysInput {
    InitRelaysInput {
        actor_count,
        max_relay_passes: relays.max_relay_passes,
        declared_writes: relays
            .declared_writes
            .iter()
            .map(|g| StoreWriteGrant {
                writer_actor: g.writer_actor,
                cap_id: g.cap_id,
                store_id: g.store_id,
                field_id: g.field_id,
            })
            .collect(),
        approved_writes: relays
            .approved_writes
            .iter()
            .map(|g| StoreWriteGrant {
                writer_actor: g.writer_actor,
                cap_id: g.cap_id,
                store_id: g.store_id,
                field_id: g.field_id,
            })
            .collect(),
        approved_reads: relays
            .approved_reads
            .iter()
            .map(|g| StoreReadGrant {
                reader_actor: g.reader_actor,
                store_id: g.store_id,
            })
            .collect(),
        declared_invalidations: relays
            .declared_invalidations
            .iter()
            .map(|e| InvalidationEdge {
                writer_actor: e.writer_actor,
                op_id: e.op_id,
                when_tag: e.when_tag,
                reader_actor: e.reader_actor,
                query_id: e.query_id,
                late_allowed: e.late_allowed,
            })
            .collect(),
        approved_invalidations: relays
            .approved_invalidations
            .iter()
            .map(|e| InvalidationEdge {
                writer_actor: e.writer_actor,
                op_id: e.op_id,
                when_tag: e.when_tag,
                reader_actor: e.reader_actor,
                query_id: e.query_id,
                late_allowed: e.late_allowed,
            })
            .collect(),
        flow_graph_relays: relays
            .flow_graph_relays
            .iter()
            .map(|e| RelayEdge {
                kind: e.kind,
                writer_actor: e.writer_actor,
                reader_actor: e.reader_actor,
                channel_id: e.channel_id,
                sub_id: e.sub_id,
            })
            .collect(),
    }
}

fn extract_per_actor_replays(html: &str) -> BTreeMap<String, Value> {
    let mut out = BTreeMap::new();
    let needle = "data-wodget-replay=\"";
    let mut rest = html;
    while let Some(pos) = rest.find(needle) {
        let after = &rest[pos + needle.len()..];
        let Some(end_q) = after.find('"') else {
            break;
        };
        let key = after[..end_q].to_owned();
        let Some(gt) = after[end_q..].find('>') else {
            break;
        };
        let body_start = &after[end_q + gt + 1..];
        let Some(end_script) = body_start.find("</script>") else {
            break;
        };
        if let Ok(val) = serde_json::from_str::<Value>(&body_start[..end_script]) {
            out.insert(key, val);
        }
        rest = &body_start[end_script + "</script>".len()..];
    }
    out
}

fn normalize_dom_prefixes(html: &str) -> String {
    // Strip per-request `w<N>` DOM prefixes so deterministic HTML bodies compare cleanly.
    let mut out = String::with_capacity(html.len());
    let bytes = html.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i..].starts_with(b"data-wodget-prefix=\"w") {
            out.push_str("data-wodget-prefix=\"wX\"");
            i += b"data-wodget-prefix=\"w".len();
            while i < bytes.len() && bytes[i] != b'"' {
                i += 1;
            }
            if i < bytes.len() {
                i += 1;
            }
        } else {
            out.push(bytes[i] as char);
            i += 1;
        }
    }
    out
}

fn find_click_listener_for_class(frame_bytes: &[u8], class_name: &str) -> Option<u32> {
    let frame = decode_response_frame(frame_bytes).expect("decode WFRM");
    let mut node_id = None;
    for p in &frame.patches {
        if let actor_wasm_runtime::ir_bin::PatchOp::SetAttr {
            node_id: id,
            name,
            value,
        } = p
            && name == "class"
            && value == class_name
        {
            node_id = Some(*id);
        }
    }
    let target = node_id?;
    for p in &frame.patches {
        if let actor_wasm_runtime::ir_bin::PatchOp::SetEventListener {
            node_id: id,
            event_name,
            listener_id,
            ..
        } = p
            && *id == target
            && event_name == "click"
        {
            return Some(*listener_id);
        }
    }
    None
}

fn encode_click_event(listener_id: u32) -> Vec<u8> {
    let mut buf = Vec::with_capacity(8);
    buf.push(0); // EventInput::DomEvent
    buf.extend_from_slice(&listener_id.to_le_bytes());
    buf.push(0); // EventPayload::None
    buf.push(0); // mods = 0
    buf
}

fn collect_text_updates(frame_bytes: &[u8]) -> Vec<String> {
    let frame = decode_response_frame(frame_bytes).expect("decode WFRM");
    let mut texts = Vec::new();
    for p in &frame.patches {
        match p {
            actor_wasm_runtime::ir_bin::PatchOp::CreateText { text, .. }
            | actor_wasm_runtime::ir_bin::PatchOp::SetText { text, .. } => {
                texts.push(text.clone());
            }
            _ => {}
        }
    }
    texts
}

#[test]
fn option_b_differential_multi_actor_b06_b07_ssr_and_runtime_parity() {
    let policy = WodgetPolicy::from_json(MULTI_ACTOR_OPTION_B_POLICY).expect("valid policy");
    let legacy_bundle = compile_wasm(
        MULTI_ACTOR_OPTION_B_SOURCE,
        &policy,
        Profile::Legacy,
        &WasmEmitOptions {
            enable_ssr: true,
            per_actor_isolation: false,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile legacy bundle");
    let opt_b_bundle = compile_wasm(
        MULTI_ACTOR_OPTION_B_SOURCE,
        &policy,
        Profile::Legacy,
        &WasmEmitOptions {
            enable_ssr: true,
            per_actor_isolation: true,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile Option B bundle");

    // 1. Verify Option B manifest & per-actor WIR slice isolation.
    assert!(legacy_bundle.manifest.runtime.actor_modules.is_none());
    assert!(legacy_bundle.manifest.relays.is_none());
    let actor_modules = opt_b_bundle
        .manifest
        .runtime
        .actor_modules
        .as_ref()
        .expect("Option B bundle must emit runtime.actor_modules");
    assert_eq!(actor_modules.len(), 4);
    assert!(!actor_modules[0].headless);
    assert!(!actor_modules[1].headless);
    assert!(!actor_modules[2].headless);
    assert!(actor_modules[3].headless, "auditor must be headless");

    let writer_slice = opt_b_bundle.binary_files.get("actor-0.wir").unwrap();
    let reader_slice = opt_b_bundle.binary_files.get("actor-1.wir").unwrap();
    let bystander_slice = opt_b_bundle.binary_files.get("actor-2.wir").unwrap();
    let auditor_slice = opt_b_bundle.binary_files.get("actor-3.wir").unwrap();

    for (label, bytes) in [
        ("writer", writer_slice),
        ("reader", reader_slice),
        ("auditor", auditor_slice),
    ] {
        assert!(
            !bytes
                .windows(b"bystander-private-token-991".len())
                .any(|w| w == b"bystander-private-token-991"),
            "{label} slice must never contain bystander private state bytes"
        );
        let prog = decode_program(bytes).expect("decode slice");
        assert_eq!(prog.actors.len(), 1);
    }
    assert!(
        !bystander_slice
            .windows(b"shared".len())
            .any(|w| w == b"shared"),
        "bystander slice must not contain unused shared store"
    );

    // 2. SSR Differential Parity (Legacy Single-VM vs Option B sync & async).
    let legacy_ssr = SsrBundle::from_wasm_bundle(&legacy_bundle).expect("legacy SsrBundle");
    let opt_b_ssr = SsrBundle::from_wasm_bundle(&opt_b_bundle).expect("Option B SsrBundle");

    let mut legacy_html_bytes = Vec::new();
    let legacy_report = stream_page(
        &legacy_ssr,
        &SsrRequest::new("/", ""),
        &mut InProcessActorEngine::new(),
        &mut InProcessBrokerEngine::new(),
        Arc::new(DifferentialTransport {
            notes_version: AtomicUsize::new(0),
        }),
        &mut legacy_html_bytes,
    )
    .expect("legacy SSR stream_page");
    let legacy_html = String::from_utf8(legacy_html_bytes).unwrap();

    let mut opt_b_html_bytes = Vec::new();
    let opt_b_report = stream_page(
        &opt_b_ssr,
        &SsrRequest::new("/", "").with_dom_prefix("wm-optb"),
        &mut InProcessActorEngine::new(),
        &mut InProcessBrokerEngine::new(),
        Arc::new(DifferentialTransport {
            notes_version: AtomicUsize::new(0),
        }),
        &mut opt_b_html_bytes,
    )
    .expect("Option B sync SSR stream_page");
    let opt_b_html = String::from_utf8(opt_b_html_bytes).unwrap();

    let mut async_out = VecAsyncOutput::new();
    let async_transport = Arc::new(SyncTransportAdapter::new(Arc::new(DifferentialTransport {
        notes_version: AtomicUsize::new(0),
    })));
    let opt_b_async_report = block_on_std(stream_page_async(
        &opt_b_ssr,
        &AsyncSsrRequest::new("/", "").with_dom_prefix("wm-optb"),
        async_transport,
        &mut async_out,
    ))
    .expect("Option B async SSR stream_page_async");
    let opt_b_async_html = String::from_utf8(async_out.bytes().to_vec()).unwrap();

    assert_eq!(legacy_report.queries_completed, 2);
    assert_eq!(opt_b_report.queries_completed, 2);
    assert_eq!(opt_b_async_report.queries_completed, 2);
    for expected_fragment in [
        "data-wodget-slot=\"writer_slot\"",
        "data-wodget-slot=\"reader_slot\"",
        "data-wodget-slot=\"bystander_slot\"",
        "<span class=\"writer-boot\">solar</span>",
        "<span class=\"reader-version\">1</span>",
        "<span class=\"bystander-label\">bystander-private-token-991</span>",
    ] {
        assert!(
            legacy_html.contains(expected_fragment),
            "legacy SSR missing `{expected_fragment}`"
        );
        assert!(
            opt_b_html.contains(expected_fragment),
            "Option B sync SSR missing `{expected_fragment}`"
        );
        assert!(
            opt_b_async_html.contains(expected_fragment),
            "Option B async SSR missing `{expected_fragment}`"
        );
    }
    fn canonicalize_concurrent_swaps(html: &str) -> String {
        let Some(start) = html.find("<template data-wodget-swap=") else {
            return html.to_owned();
        };
        let Some(end) = html.find("<script type=\"application/json\" data-wodget-replay=") else {
            return html.to_owned();
        };
        // Group each `<template ...><meta data-wodget-swap-end=...>` pair cleanly.
        let mut pairs = Vec::new();
        let mut rest = &html[start..end];
        while !rest.is_empty() {
            if let Some(meta_start) = rest.find("<meta data-wodget-swap-end=")
                && let Some(meta_end_rel) = rest[meta_start..].find('>')
            {
                let cut = meta_start + meta_end_rel + 1;
                pairs.push(&rest[..cut]);
                rest = &rest[cut..];
            } else {
                pairs.push(rest);
                break;
            }
        }
        pairs.sort_unstable();
        let mut out = String::with_capacity(html.len());
        out.push_str(&html[..start]);
        for p in pairs {
            out.push_str(p);
        }
        out.push_str(&html[end..]);
        out
    }

    assert_eq!(
        canonicalize_concurrent_swaps(&normalize_dom_prefixes(&opt_b_html)),
        canonicalize_concurrent_swaps(&normalize_dom_prefixes(&opt_b_async_html)),
        "Option B sync and async SSR output must match"
    );

    let replays = extract_per_actor_replays(&opt_b_html);
    for idx in 0..4 {
        let key = format!("a{idx}");
        let blk = replays
            .get(&key)
            .unwrap_or_else(|| panic!("missing Option B per-actor replay `{key}`"));
        assert_eq!(blk["schema_version"], 1);
        assert_eq!(blk["actor_idx"], idx);
    }
    // Bystander must have zero query entries and zero store updates.
    assert_eq!(replays["a2"]["entries"].as_array().unwrap().len(), 0);
    assert_eq!(replays["a2"]["store_updates"].as_array().unwrap().len(), 0);

    // 3. Live Runtime Differential Parity: Legacy Single-VM vs Per-Actor Option B + CheckedRelayRouter.
    let mut legacy_rt = Runtime::new();
    let len = legacy_rt
        .set_input_bytes(legacy_bundle.app_wir.as_deref().expect("legacy app.wir"))
        .unwrap();
    assert_eq!(legacy_rt.load_program_from_input(len), 4);
    assert_eq!(legacy_rt.mount(), 0);
    let legacy_mount_frame = legacy_rt.output().to_vec();
    let legacy_bump_lid =
        find_click_listener_for_class(&legacy_mount_frame, "bump-btn").expect("legacy bump-btn");
    let legacy_save_lid =
        find_click_listener_for_class(&legacy_mount_frame, "save-btn").expect("legacy save-btn");

    let relays = opt_b_bundle
        .manifest
        .relays
        .as_ref()
        .expect("Option B manifest.relays");
    let mut broker = Broker::new();
    let init_relays = encode_init_relays(&build_init_relays_input(4, relays));
    assert_eq!(
        broker.init_relays_bytes(&init_relays),
        1,
        "AI-06 CheckedRelayRouter must admit compiler-derived relays"
    );

    let slices = [writer_slice, reader_slice, bystander_slice, auditor_slice];
    let mut actors: Vec<Runtime> = (0..4)
        .map(|i| {
            let mut rt = Runtime::new();
            let l = rt.set_input_bytes(slices[i]).unwrap();
            assert_eq!(rt.load_program_from_input(l), 1);
            assert_eq!(rt.set_isolated_actor(i as u32), 0);
            assert_eq!(rt.mount(), 0);
            rt
        })
        .collect();

    let writer_mount_frame = actors[0].output().to_vec();
    let opt_b_bump_lid =
        find_click_listener_for_class(&writer_mount_frame, "bump-btn").expect("Option B bump-btn");
    let opt_b_save_lid =
        find_click_listener_for_class(&writer_mount_frame, "save-btn").expect("Option B save-btn");

    // (a) B06 shared-store write differential check: click `bump-btn` in both!
    let ev_legacy = encode_click_event(legacy_bump_lid);
    let l = legacy_rt.set_input_bytes(&ev_legacy).unwrap();
    assert_eq!(legacy_rt.dispatch_event_from_input(l), 0);
    let legacy_bump_texts = collect_text_updates(legacy_rt.output());
    assert!(legacy_bump_texts.iter().any(|t| t == "dark"));
    assert!(legacy_bump_texts.iter().any(|t| t == "1"));

    let ev_opt_b = encode_click_event(opt_b_bump_lid);
    let l = actors[0].set_input_bytes(&ev_opt_b).unwrap();
    assert_eq!(actors[0].dispatch_event_from_input(l), 0);
    let writer_frame = decode_response_frame(actors[0].output()).expect("decode writer WFRM");
    let relay_writes: Vec<_> = writer_frame
        .effects
        .iter()
        .filter_map(|e| match e {
            EffectIntent::RelayStoreWrite {
                actor_idx,
                tx_id: _,
                capability,
                store,
                field,
                value_json,
            } => Some((
                *actor_idx,
                capability.clone(),
                store.clone(),
                field.clone(),
                value_json.clone(),
            )),
            _ => None,
        })
        .collect();
    assert_eq!(
        relay_writes.len(),
        2,
        "writer must emit 2 B06 RelayStoreWrite intents (theme + count)"
    );

    assert_eq!(broker.begin_relay_drain(), 1);
    let mut recipient_batches: BTreeMap<u32, Vec<StoreUpdateInput>> = BTreeMap::new();
    for (emitted_actor, capability, store, field, value_json) in relay_writes {
        assert_eq!(emitted_actor, 0);
        let cap_id = relays.cap_ids[&capability];
        let store_id = relays.store_ids[&store];
        let field_id = relays.field_ids[&store][&field];
        let grant = StoreWriteGrant {
            writer_actor: 0,
            cap_id,
            store_id,
            field_id,
        };
        let declared_slot = relays
            .declared_writes
            .iter()
            .position(|g| {
                g.writer_actor == grant.writer_actor
                    && g.store_id == grant.store_id
                    && g.field_id == grant.field_id
            })
            .expect("declared write slot");
        let approved_slot = relays
            .approved_writes
            .iter()
            .position(|g| {
                g.writer_actor == grant.writer_actor
                    && g.store_id == grant.store_id
                    && g.field_id == grant.field_id
            })
            .expect("approved write slot");
        let route_wire = encode_route_store_write(&RouteStoreWriteInput {
            write: grant,
            declared_slot,
            approved_slot,
        });
        assert_eq!(broker.route_store_write_bytes(&route_wire), 1);
        let routed = decode_route_store_write_output(broker.output()).expect("routed store write");
        assert!(routed.admitted);
        // Approved readers are writer(0), reader(1), auditor(3) — NEVER bystander(2)!
        assert_eq!(routed.recipients, vec![0, 1, 3]);
        for &r in &routed.recipients {
            if r == 0 {
                continue;
            }
            recipient_batches
                .entry(r)
                .or_default()
                .push(StoreUpdateInput {
                    store: store.clone(),
                    field: field.clone(),
                    relay_seq: routed.relay_seq,
                    value_json: value_json.clone(),
                });
        }
    }
    let mut reader_texts = Vec::new();
    for (r, batch) in recipient_batches {
        let payload = encode_deliver_store_update_batch(&batch);
        let pl = actors[r as usize].set_input_bytes(&payload).unwrap();
        assert_eq!(
            actors[r as usize].deliver_store_update_batch_from_input(pl),
            0
        );
        if r == 1 {
            reader_texts.extend(collect_text_updates(actors[1].output()));
        }
    }
    assert!(
        reader_texts.iter().any(|t| t == "dark") && reader_texts.iter().any(|t| t == "1"),
        "Option B reader DOM patches must match legacy single-VM B06 updates: {reader_texts:?}"
    );
    assert!(
        !reader_texts.iter().any(|t| t == "INTERMEDIATE_DARK_ZERO"),
        "atomic batch delivery must never emit intermediate (dark, 0) render: {reader_texts:?}"
    );

    // (b) B07 cross-actor invalidation differential check: click `save-btn` and deliver `{ "ok": true }`!
    let ev_save_legacy = encode_click_event(legacy_save_lid);
    let l = legacy_rt.set_input_bytes(&ev_save_legacy).unwrap();
    assert_eq!(legacy_rt.dispatch_event_from_input(l), 0);
    let legacy_save_frame = decode_response_frame(legacy_rt.output()).unwrap();
    let legacy_save_ef_id = legacy_save_frame
        .effects
        .iter()
        .find_map(|e| match e {
            EffectIntent::Fetch {
                effect_id,
                operation,
                ..
            } if operation == "save_note" => Some(*effect_id),
            _ => None,
        })
        .expect("legacy save_note fetch");
    let del_legacy = encode_deliver_response(legacy_save_ef_id, r#"{"ok":true}"#);
    let l = legacy_rt.set_input_bytes(&del_legacy).unwrap();
    assert_eq!(legacy_rt.deliver_response_from_input(l), 0);
    let legacy_inv_frame = decode_response_frame(legacy_rt.output()).unwrap();
    assert!(
        legacy_inv_frame.effects.iter().any(|e| matches!(
            e,
            EffectIntent::Fetch { operation, .. } if operation == "list_notes"
        )),
        "legacy single-VM must re-fetch list_notes after save_note invalidation"
    );

    let ev_save_opt_b = encode_click_event(opt_b_save_lid);
    let l = actors[0].set_input_bytes(&ev_save_opt_b).unwrap();
    assert_eq!(actors[0].dispatch_event_from_input(l), 0);
    let opt_b_save_frame = decode_response_frame(actors[0].output()).unwrap();
    let opt_b_save_ef_id = opt_b_save_frame
        .effects
        .iter()
        .find_map(|e| match e {
            EffectIntent::Fetch {
                effect_id,
                operation,
                ..
            } if operation == "save_note" => Some(*effect_id),
            _ => None,
        })
        .expect("Option B save_note fetch");
    let del_opt_b = encode_deliver_response(opt_b_save_ef_id, r#"{"ok":true}"#);
    let l = actors[0].set_input_bytes(&del_opt_b).unwrap();
    assert_eq!(actors[0].deliver_response_from_input(l), 0);
    let opt_b_inv_frame = decode_response_frame(actors[0].output()).unwrap();
    let inv_intent = opt_b_inv_frame
        .effects
        .iter()
        .find_map(|e| match e {
            EffectIntent::RelayInvalidate {
                actor_idx,
                operation,
                when_tag,
            } => Some((*actor_idx, operation.clone(), when_tag.clone())),
            _ => None,
        })
        .expect("Option B writer must emit B07 RelayInvalidate intent");
    assert_eq!(inv_intent.0, 0);
    assert_eq!(inv_intent.1, "save_note");
    assert_eq!(inv_intent.2, None);

    let op_id = relays.op_ids["save_note"];
    let route_inv_wire = encode_route_invalidation(&RouteInvalidationInput {
        writer_actor: 0,
        op_id,
        when_tag: 0,
        is_late: false,
    });
    assert_eq!(broker.route_invalidation_bytes(&route_inv_wire), 1);
    let routed_inv =
        decode_route_invalidation_output(broker.output()).expect("routed invalidation");
    assert!(routed_inv.admitted);
    let list_notes_qid = relays.query_ids["list_notes"] as u32;
    assert_eq!(routed_inv.targets, vec![(1, list_notes_qid)]);

    let inv_payload = encode_deliver_invalidation(&InvalidationInput {
        operation: "list_notes".to_owned(),
        relay_seq: routed_inv.relay_seq,
        is_late: false,
    });
    let pl = actors[1].set_input_bytes(&inv_payload).unwrap();
    assert_eq!(actors[1].deliver_invalidation_from_input(pl), 0);
    let reader_inv_frame = decode_response_frame(actors[1].output()).unwrap();
    assert!(
        reader_inv_frame.effects.iter().any(|e| matches!(
            e,
            EffectIntent::Fetch { actor_idx: 1, operation, .. } if operation == "list_notes"
        )),
        "Option B reader must re-fetch list_notes after B07 relay identically to legacy single-VM"
    );
}

#[test]
fn option_b_adversarial_isolation_ai06_fault_retirement_and_b06_type_guard() {
    let policy = WodgetPolicy::from_json(MULTI_ACTOR_OPTION_B_POLICY).expect("valid policy");
    let opt_b_bundle = compile_wasm(
        MULTI_ACTOR_OPTION_B_SOURCE,
        &policy,
        Profile::Legacy,
        &WasmEmitOptions {
            enable_ssr: true,
            per_actor_isolation: true,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile Option B bundle");

    let relays = opt_b_bundle.manifest.relays.as_ref().unwrap();

    // 1. AI-06 fail-closed: dropping any edge from flow_graph_relays rejects broker_init_relays.
    let mut uncovered = build_init_relays_input(4, relays);
    assert!(!uncovered.flow_graph_relays.is_empty());
    uncovered.flow_graph_relays.pop();
    let mut broker = Broker::new();
    assert_eq!(
        broker.init_relays_bytes(&encode_init_relays(&uncovered)),
        0,
        "AI-06 must reject uncovered relay grant tables at broker_init_relays"
    );

    // Re-initialize validly.
    assert_eq!(
        broker.init_relays_bytes(&encode_init_relays(&build_init_relays_input(4, relays))),
        1
    );

    // 2. Unauthorized B06 delivery to bystander (no `reads shared`) fails closed with zero mutation.
    let mut bystander = Runtime::new();
    let bl = bystander
        .set_input_bytes(opt_b_bundle.binary_files.get("actor-2.wir").unwrap())
        .unwrap();
    assert_eq!(bystander.load_program_from_input(bl), 1);
    assert_eq!(bystander.set_isolated_actor(2), 0);
    assert_eq!(bystander.mount(), 0);
    let bad_bystander_update = encode_deliver_store_update(&StoreUpdateInput {
        store: "shared".to_owned(),
        field: "theme".to_owned(),
        relay_seq: 1,
        value_json: "\"forged\"".to_owned(),
    });
    let ul = bystander.set_input_bytes(&bad_bystander_update).unwrap();
    assert!(
        bystander.deliver_store_update_from_input(ul) < 0,
        "bystander must reject B06 store update for undeclared store"
    );

    // 3. Wrong-type B06 delivery to reader fails transactionally, and retiring reader via
    //    `broker_retire_actor(1)` isolates the fault without affecting auditor (actor 3).
    let mut reader = Runtime::new();
    let rl = reader
        .set_input_bytes(opt_b_bundle.binary_files.get("actor-1.wir").unwrap())
        .unwrap();
    assert_eq!(reader.load_program_from_input(rl), 1);
    assert_eq!(reader.set_isolated_actor(1), 0);
    assert_eq!(reader.mount(), 0);

    let wrong_type = encode_deliver_store_update(&StoreUpdateInput {
        store: "shared".to_owned(),
        field: "count".to_owned(),
        relay_seq: 2,
        value_json: "\"not-a-number\"".to_owned(),
    });
    let wl = reader.set_input_bytes(&wrong_type).unwrap();
    assert!(
        reader.deliver_store_update_from_input(wl) < 0,
        "reader must reject wrong-type B06 JSON payload transactionally"
    );

    // Host retires faulted reader in the broker.
    assert_eq!(broker.retire_actor(1), 1);
    let cap_id = relays.cap_ids["set_theme"];
    let store_id = relays.store_ids["shared"];
    let field_id = relays.field_ids["shared"]["theme"];
    let declared_slot = relays
        .declared_writes
        .iter()
        .position(|g| {
            g.writer_actor == 0
                && g.cap_id == cap_id
                && g.store_id == store_id
                && g.field_id == field_id
        })
        .unwrap();
    let approved_slot = relays
        .approved_writes
        .iter()
        .position(|g| {
            g.writer_actor == 0
                && g.cap_id == cap_id
                && g.store_id == store_id
                && g.field_id == field_id
        })
        .unwrap();
    let route_wire = encode_route_store_write(&RouteStoreWriteInput {
        write: StoreWriteGrant {
            writer_actor: 0,
            cap_id,
            store_id,
            field_id,
        },
        declared_slot,
        approved_slot,
    });
    assert_eq!(broker.route_store_write_bytes(&route_wire), 1);
    let routed = decode_route_store_write_output(broker.output()).unwrap();
    assert_eq!(
        routed.recipients,
        vec![0, 3],
        "retired reader (1) must be excluded while live writer (0) and auditor (3) remain active"
    );
}

#[test]
fn option_b_atomic_multi_field_batch_and_per_drain_pass_budget_longevity() {
    let policy = WodgetPolicy::from_json(MULTI_ACTOR_OPTION_B_POLICY).expect("valid policy");
    let opt_b_bundle = compile_wasm(
        MULTI_ACTOR_OPTION_B_SOURCE,
        &policy,
        Profile::Legacy,
        &WasmEmitOptions {
            enable_ssr: true,
            per_actor_isolation: true,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile Option B bundle");

    let relays = opt_b_bundle
        .manifest
        .relays
        .as_ref()
        .expect("Option B manifest.relays");

    // 1. In-process BrokerEngine::begin_relay_drain + ActorEngine::deliver_store_update_batch
    //    longevity across 20 separate click drains (40 B06 writes > 32 max_relay_passes),
    //    plus atomic single-frame (light, 0) -> (dark, 1) parity with ZERO intermediate (dark, 0)!
    let mut broker_engine = InProcessBrokerEngine::new();
    let mut bounded_relays_input = build_init_relays_input(4, relays);
    bounded_relays_input.max_relay_passes = 32;
    let init_relays = encode_init_relays(&bounded_relays_input);
    assert_eq!(broker_engine.init_relays(&init_relays), 1);

    let mut writer_rt = Runtime::new();
    let wl = writer_rt
        .set_input_bytes(opt_b_bundle.binary_files.get("actor-0.wir").unwrap())
        .unwrap();
    assert_eq!(writer_rt.load_program_from_input(wl), 1);
    assert_eq!(writer_rt.set_isolated_actor(0), 0);
    assert_eq!(writer_rt.mount(), 0);
    let bump_lid =
        find_click_listener_for_class(writer_rt.output(), "bump-btn").expect("bump-btn listener");

    let mut reader_rt = Runtime::new();
    let rl = reader_rt
        .set_input_bytes(opt_b_bundle.binary_files.get("actor-1.wir").unwrap())
        .unwrap();
    assert_eq!(reader_rt.load_program_from_input(rl), 1);
    assert_eq!(reader_rt.set_isolated_actor(1), 0);
    assert_eq!(reader_rt.mount(), 0);

    let mut reader_ssr_engine = InProcessActorEngine::new();
    assert_eq!(
        reader_ssr_engine.load_program(opt_b_bundle.binary_files.get("actor-1.wir").unwrap()),
        1
    );
    assert_eq!(reader_ssr_engine.set_isolated_actor(1), 0);
    assert_eq!(reader_ssr_engine.mount_ssr().0, 0);

    let mut last_seq = 0u32;
    for click_num in 1..=20u32 {
        assert_eq!(
            broker_engine.begin_relay_drain(),
            1,
            "begin_relay_drain must reset per-drain pass counter before click {click_num}"
        );
        let ev = encode_click_event(bump_lid);
        let el = writer_rt.set_input_bytes(&ev).unwrap();
        assert_eq!(writer_rt.dispatch_event_from_input(el), 0);
        let wframe = decode_response_frame(writer_rt.output()).expect("decode writer WFRM");
        let writes: Vec<_> = wframe
            .effects
            .iter()
            .filter_map(|e| match e {
                EffectIntent::RelayStoreWrite {
                    actor_idx,
                    tx_id: _,
                    capability,
                    store,
                    field,
                    value_json,
                } => Some((
                    *actor_idx,
                    capability.clone(),
                    store.clone(),
                    field.clone(),
                    value_json.clone(),
                )),
                _ => None,
            })
            .collect();
        assert_eq!(writes.len(), 2, "each bump_shared click emits 2 B06 writes");

        let mut reader_batch = Vec::new();
        for (actor_idx, capability, store, field, value_json) in writes {
            assert_eq!(actor_idx, 0);
            let cap_id = relays.cap_ids[&capability];
            let store_id = relays.store_ids[&store];
            let field_id = relays.field_ids[&store][&field];
            let grant = StoreWriteGrant {
                writer_actor: 0,
                cap_id,
                store_id,
                field_id,
            };
            let declared_slot = relays
                .declared_writes
                .iter()
                .position(|g| {
                    g.writer_actor == grant.writer_actor
                        && g.cap_id == grant.cap_id
                        && g.store_id == grant.store_id
                        && g.field_id == grant.field_id
                })
                .unwrap();
            let approved_slot = relays
                .approved_writes
                .iter()
                .position(|g| {
                    g.writer_actor == grant.writer_actor
                        && g.cap_id == grant.cap_id
                        && g.store_id == grant.store_id
                        && g.field_id == grant.field_id
                })
                .unwrap();
            let route_wire = encode_route_store_write(&RouteStoreWriteInput {
                write: grant,
                declared_slot,
                approved_slot,
            });
            let (rc, out) = broker_engine.route_store_write(&route_wire);
            assert_eq!(
                rc, 1,
                "route_store_write must keep succeeding on click {click_num} (40 > 32 max_relay_passes)"
            );
            let routed = decode_route_store_write_output(&out).expect("decode route output");
            assert!(routed.admitted);
            assert!(
                routed.relay_seq > last_seq,
                "relay_seq must remain strictly monotonic across begin_relay_drain"
            );
            last_seq = routed.relay_seq;
            assert!(routed.recipients.contains(&1));
            reader_batch.push(StoreUpdateInput {
                store,
                field,
                relay_seq: routed.relay_seq,
                value_json,
            });
        }

        let batch_wire = encode_deliver_store_update_batch(&reader_batch);
        let (rc_rt, out_rt) = reader_rt.deliver_store_update_batch(&batch_wire);
        assert_eq!(rc_rt, 0);
        let texts = collect_text_updates(&out_rt);
        assert!(
            texts.iter().any(|t| t == &click_num.to_string()),
            "click {click_num} must patch reader count to {click_num}: {texts:?}"
        );
        if click_num == 1 {
            assert!(
                texts.iter().any(|t| t == "dark"),
                "first click must atomically patch theme=dark in the same frame: {texts:?}"
            );
        }
        assert!(
            !texts.iter().any(|t| t == "INTERMEDIATE_DARK_ZERO"),
            "atomic batch delivery must NEVER render intermediate (dark, 0): {texts:?}"
        );

        let (rc_ssr, out_ssr) = reader_ssr_engine.deliver_store_update_batch(&batch_wire);
        assert_eq!(rc_ssr, 0);
        let ssr_frame = actor_wasm_runtime::ir_bin::decode_ssr_frame(&out_ssr)
            .expect("decode SSR batch WSRM frame");
        for chunk in &ssr_frame.chunks {
            assert!(
                !chunk.html.contains("INTERMEDIATE_DARK_ZERO"),
                "SSR batch chunk must never render intermediate (dark, 0): {}",
                chunk.html
            );
            assert!(
                chunk
                    .html
                    .contains(&format!("<span class=\"reader-count\">{click_num}</span>")),
                "SSR batch chunk must reflect count={click_num}: {}",
                chunk.html
            );
        }
    }
    assert_eq!(
        last_seq, 40,
        "20 clicks x 2 writes must advance monotonic relay_seq to 40"
    );

    // Verify that within a SINGLE drain (without calling begin_relay_drain), exceeding
    // max_relay_passes (32) STILL fails closed on the 33rd write!
    assert_eq!(broker_engine.begin_relay_drain(), 1);
    let theme_grant = StoreWriteGrant {
        writer_actor: 0,
        cap_id: relays.cap_ids["set_theme"],
        store_id: relays.store_ids["shared"],
        field_id: relays.field_ids["shared"]["theme"],
    };
    let theme_decl = relays
        .declared_writes
        .iter()
        .position(|g| {
            g.writer_actor == theme_grant.writer_actor
                && g.cap_id == theme_grant.cap_id
                && g.store_id == theme_grant.store_id
                && g.field_id == theme_grant.field_id
        })
        .unwrap();
    let theme_appr = relays
        .approved_writes
        .iter()
        .position(|g| {
            g.writer_actor == theme_grant.writer_actor
                && g.cap_id == theme_grant.cap_id
                && g.store_id == theme_grant.store_id
                && g.field_id == theme_grant.field_id
        })
        .unwrap();
    let single_write_wire = encode_route_store_write(&RouteStoreWriteInput {
        write: theme_grant,
        declared_slot: theme_decl,
        approved_slot: theme_appr,
    });
    for i in 1..=32 {
        let (rc, _) = broker_engine.route_store_write(&single_write_wire);
        assert_eq!(rc, 1, "write {i}/32 in a single drain should succeed");
    }
    let (rc_33, out_33) = broker_engine.route_store_write(&single_write_wire);
    assert!(
        rc_33 == 0 || !decode_route_store_write_output(&out_33).unwrap().admitted,
        "33rd write in a single drain without begin_relay_drain MUST fail closed (rc={rc_33})"
    );
    assert_eq!(broker_engine.begin_relay_drain(), 1);
    let (rc_after_reset, out_after_reset) = broker_engine.route_store_write(&single_write_wire);
    assert_eq!(rc_after_reset, 1);
    assert_eq!(
        decode_route_store_write_output(&out_after_reset)
            .unwrap()
            .relay_seq,
        73
    );

    // 2. End-to-end SSR sync (`stream_page`) AND async (`stream_page_async`) atomic batch
    //    B06 delivery: writer emits contiguous `set_theme("dark")` + `set_count(1)` on query
    //    completion -> reader's dependent query MUST see ONLY (light, 0) and (dark, 1) with
    //    ZERO intermediate (dark, 0) query or HTML chunk, and chronological replay preserved!
    const SSR_ATOMIC_BATCH_SOURCE: &str = r#"
app "SSR Atomic Batch B06 Test" {
  layout workspace {
    <main class="atomic-shell">
      <section class="reader-pane"><actor-slot name="reader_slot" /></section>
    </main>
  }

  record Empty {}
  record BootPayload { theme: text; count: number; }
  record SnapReq { theme: text; count: number; }
  record SnapRes { label: text; }

  data shared {
    theme: text = "light";
    count: number = 0;
  }

  capability set_theme writes shared.theme;
  capability set_count writes shared.count;
  capability load_boot query(Empty) -> BootPayload;
  capability load_snap query(SnapReq) -> SnapRes;

  headless actor writer {
    uses load_boot, set_theme, set_count;
    reads shared;
    state last_theme: text = "light";
    resource boot: BootPayload = load_boot(Empty {}) ready apply_boot;

    action apply_boot(res: BootPayload) {
      set last_theme = res.theme;
    }

    action publish_boot() {
      invoke set_theme("dark");
      invoke set_count(shared.count + 1);
    }
  }

  actor reader {
    uses load_snap;
    reads shared;
    resource snap: SnapRes = load_snap(SnapReq { theme: shared.theme, count: shared.count });
    derive is_intermediate_dark_zero: bool = shared.theme == "dark" && shared.count == 0;

    view in reader_slot {
      <div class="reader-atomic">
        <span class="r-theme">{shared.theme}</span>
        <span class="r-count">{shared.count}</span>
        {#if is_intermediate_dark_zero}<span class="reader-intermediate">INTERMEDIATE_DARK_ZERO</span>{/if}
        <span class="r-snap">{#if has_value(snap.data)}{value_or(snap.data, SnapRes { label: "none" }).label}{:else}loading{/if}</span>
      </div>
    }
  }
}
"#;
    const SSR_ATOMIC_BATCH_POLICY: &str = r#"{
  "schema_version": 3,
  "data": { "shared": { "fields": { "theme": "text", "count": "number" } } },
  "capabilities": {
    "set_theme": { "store": "shared", "field": "theme" },
    "set_count": { "store": "shared", "field": "count" }
  },
  "records": {
    "Empty": {},
    "BootPayload": { "theme": "text", "count": "number" },
    "SnapReq": { "theme": "text", "count": "number" },
    "SnapRes": { "label": "text" }
  },
  "providers": {
    "boot_api": { "transport": "json", "path": "/api/boot" },
    "snap_api": { "transport": "json", "path": "/api/snap" }
  },
  "operations": {
    "load_boot": {
      "kind": "query",
      "input": { "record": "Empty" },
      "output": { "record": "BootPayload" },
      "binding": "boot_api"
    },
    "load_snap": {
      "kind": "query",
      "input": { "record": "SnapReq" },
      "output": { "record": "SnapRes" },
      "binding": "snap_api"
    }
  },
  "actors": {
    "writer": { "reads": ["shared"], "uses": ["load_boot", "set_theme", "set_count"] },
    "reader": { "reads": ["shared"], "uses": ["load_snap"] }
  }
}"#;

    struct RecordingAtomicTransport {
        snap_bodies: Mutex<Vec<Value>>,
    }

    impl SsrTransport for RecordingAtomicTransport {
        fn execute_query(&self, req: &SsrQueryRequest) -> SsrQueryOutcome {
            match req.path.as_str() {
                "/api/boot" => SsrQueryOutcome::OkJson(r#"{"theme":"dark","count":1}"#.to_owned()),
                "/api/snap" => {
                    let parsed: Value = if let Some(body) = &req.body {
                        serde_json::from_slice(body).unwrap_or_else(|_| json!({}))
                    } else {
                        let mut map = serde_json::Map::new();
                        for pair in req.query.split('&').filter(|s| !s.is_empty()) {
                            if let Some((k, v)) = pair.split_once('=') {
                                if let Ok(n) = v.parse::<i64>() {
                                    map.insert(k.to_owned(), json!(n));
                                } else {
                                    map.insert(k.to_owned(), json!(v));
                                }
                            }
                        }
                        Value::Object(map)
                    };
                    let theme = parsed["theme"].as_str().unwrap_or("?").to_owned();
                    let count = parsed["count"].as_i64().unwrap_or(-1);
                    self.snap_bodies.lock().unwrap().push(parsed);
                    SsrQueryOutcome::OkJson(
                        json!({ "label": format!("snap-{theme}-{count}") }).to_string(),
                    )
                }
                other => SsrQueryOutcome::Error {
                    code: "not_found".to_owned(),
                    message: format!("unexpected path {other}"),
                },
            }
        }
    }

    let atomic_policy =
        WodgetPolicy::from_json(SSR_ATOMIC_BATCH_POLICY).expect("valid atomic SSR policy");
    let atomic_wasm = compile_wasm(
        SSR_ATOMIC_BATCH_SOURCE,
        &atomic_policy,
        Profile::Legacy,
        &WasmEmitOptions {
            enable_ssr: true,
            per_actor_isolation: true,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile atomic SSR Option B bundle");
    let mut atomic_ssr = SsrBundle::from_wasm_bundle(&atomic_wasm).expect("atomic SsrBundle");
    // Override `actor-0.wir` so `apply_boot` invokes BOTH `set_theme(boot.data.theme)` AND
    // `set_count(boot.data.count)` atomically upon SSR `load_boot` completion.
    let writer_program = Program {
        operations: vec![OperationSpec {
            name: "load_boot".to_owned(),
            kind: OP_QUERY,
            invalidates: vec![],
            output_type: None,
            item_type: None,
        }],
        data_stores: vec![DataStore {
            name: "shared".to_owned(),
            fields: vec![
                (
                    "theme".to_owned(),
                    actor_wasm_runtime::value::Value::Text("light".to_owned()),
                ),
                (
                    "count".to_owned(),
                    actor_wasm_runtime::value::Value::Num(0.0),
                ),
            ],
        }],
        capabilities: vec![
            (
                "set_theme".to_owned(),
                "shared".to_owned(),
                "theme".to_owned(),
            ),
            (
                "set_count".to_owned(),
                "shared".to_owned(),
                "count".to_owned(),
            ),
        ],
        actors: vec![Actor {
            name: "writer".to_owned(),
            reads: vec!["shared".to_owned()],
            uses: vec![
                "load_boot".to_owned(),
                "set_theme".to_owned(),
                "set_count".to_owned(),
            ],
            state: vec![],
            scope_fields: vec![],
            derived: vec![],
            resources: vec![Resource {
                name: "boot".to_owned(),
                operation: "load_boot".to_owned(),
                op_kind: OP_QUERY,
                query: None,
                argument: Expr::Record(vec![]),
                when: None,
                watch: None,
                ready: Some("apply_boot".to_owned()),
                family: None,
                cursor: None,
                cache: None,
                data_parents: vec![],
            }],
            resource_order: vec!["boot".to_owned()],
            interactions: vec![],
            actions: vec![Action {
                name: "apply_boot".to_owned(),
                scope: None,
                concurrency: CONC_DROP,
                lifetime: LIFE_ACTOR,
                params: vec![],
                body: vec![
                    Stmt::Invoke {
                        capability: "set_theme".to_owned(),
                        store: "shared".to_owned(),
                        field: "theme".to_owned(),
                        argument: Expr::Field {
                            base: Box::new(Expr::SrcResource {
                                name: "boot".to_owned(),
                                member: "data".to_owned(),
                            }),
                            name: "theme".to_owned(),
                        },
                    },
                    Stmt::Invoke {
                        capability: "set_count".to_owned(),
                        store: "shared".to_owned(),
                        field: "count".to_owned(),
                        argument: Expr::Field {
                            base: Box::new(Expr::SrcResource {
                                name: "boot".to_owned(),
                                member: "data".to_owned(),
                            }),
                            name: "count".to_owned(),
                        },
                    },
                ],
            }],
            view: vec![],
            headless: true,
            surfaces: vec![],
        }],
        ..Program::default()
    };
    let actor0_wir = encode_program(&writer_program);
    let actor0_sha = format!("{:x}", Sha256::digest(&actor0_wir));
    atomic_ssr.manifest.artifacts.insert(
        "actor-0.wir".to_owned(),
        ArtifactDigest {
            bytes: actor0_wir.len(),
            sha256: actor0_sha,
        },
    );
    atomic_ssr.assets.insert(
        "actor-0.wir".to_owned(),
        ServedAsset {
            bytes: actor0_wir,
            mime: "application/octet-stream".to_owned(),
        },
    );

    // Sync `stream_page`
    let sync_transport = Arc::new(RecordingAtomicTransport {
        snap_bodies: Mutex::new(Vec::new()),
    });
    let mut sync_html_bytes = Vec::new();
    let sync_rep = stream_page(
        &atomic_ssr,
        &SsrRequest::new("/", "").with_dom_prefix("wm-atomic-sync"),
        &mut InProcessActorEngine::new(),
        &mut InProcessBrokerEngine::new(),
        Arc::clone(&sync_transport),
        &mut sync_html_bytes,
    )
    .expect("sync atomic SSR stream_page");
    let sync_html = String::from_utf8(sync_html_bytes).unwrap();
    let sync_snaps = sync_transport.snap_bodies.lock().unwrap().clone();

    // Async `stream_page_async`
    let async_inner = Arc::new(RecordingAtomicTransport {
        snap_bodies: Mutex::new(Vec::new()),
    });
    let mut async_out = VecAsyncOutput::new();
    let async_rep = block_on_std(stream_page_async(
        &atomic_ssr,
        &AsyncSsrRequest::new("/", "").with_dom_prefix("wm-atomic-async"),
        Arc::new(SyncTransportAdapter::new(
            Arc::clone(&async_inner) as Arc<dyn SsrTransport>
        )),
        &mut async_out,
    ))
    .expect("async atomic SSR stream_page_async");
    let async_html = async_out.into_string().unwrap();
    let async_snaps = async_inner.snap_bodies.lock().unwrap().clone();

    for (mode, rep, html, snaps) in [
        ("sync", sync_rep, sync_html, sync_snaps),
        ("async", async_rep, async_html, async_snaps),
    ] {
        assert!(
            matches!(rep.queries_completed, 2 | 3),
            "{mode} SSR must complete load_boot + final (dark,1) (plus optional initial (light,0) if not cancelled before completion); completed={}, snaps={snaps:?}",
            rep.queries_completed
        );
        assert!(
            matches!(snaps.len(), 1 | 2),
            "{mode} SSR must dispatch at most 2 snap queries (optional initial (light,0) + final (dark,1)) with ZERO intermediate (dark,0) query: {snaps:?}"
        );
        assert!(
            !snaps
                .iter()
                .any(|v| v["theme"] == "dark" && v["count"] == 0),
            "{mode} SSR must NEVER emit intermediate (dark, 0) query: {snaps:?}"
        );
        assert!(
            snaps
                .iter()
                .any(|v| v["theme"] == "dark" && v["count"] == 1),
            "{mode} SSR must emit final (dark, 1) query: {snaps:?}"
        );
        assert!(
            !html.contains("INTERMEDIATE_DARK_ZERO") && !html.contains("reader-intermediate"),
            "{mode} SSR HTML chunks must NEVER contain intermediate (dark, 0) render"
        );
        assert!(
            html.contains("<span class=\"r-snap\">snap-dark-1</span>"),
            "{mode} SSR must render final snap-dark-1"
        );
        let replays = extract_per_actor_replays(&html);
        let r1 = &replays["a1"];
        let store_entries: Vec<&Value> = r1["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["kind"] == "store_update")
            .collect();
        assert_eq!(
            store_entries.len(),
            2,
            "{mode} SSR must preserve chronological store_update entries for both fields: {r1}"
        );
        assert_eq!(store_entries[0]["store"], "shared");
        assert_eq!(store_entries[0]["field"], "theme");
        assert_eq!(store_entries[0]["relay_seq"], 1);
        assert_eq!(store_entries[0]["value_json"], "\"dark\"");
        assert_eq!(store_entries[0]["tx_id"], 1);
        assert_eq!(store_entries[0]["relay_batch"], 1);
        assert_eq!(store_entries[1]["store"], "shared");
        assert_eq!(store_entries[1]["field"], "count");
        assert_eq!(store_entries[1]["relay_seq"], 2);
        assert_eq!(store_entries[1]["value_json"], "1");
        assert_eq!(store_entries[1]["tx_id"], 1);
        assert_eq!(store_entries[1]["relay_batch"], 1);
        assert_eq!(
            r1["store_revisions"],
            json!({ "shared.theme": 1, "shared.count": 2 })
        );
    }
}

// ---------------------------------------------------------------------------
// Real Headless Chromium CDP Option B Per-Actor E2E Test
// ---------------------------------------------------------------------------

fn find_chromium() -> Option<PathBuf> {
    if let Ok(path) = env::var("WODGET_CHROMIUM") {
        let p = PathBuf::from(path);
        if p.is_file() {
            return Some(p);
        }
    }
    let candidates = [
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
        "/usr/bin/chromium",
        "/usr/bin/chromium-browser",
        "/usr/bin/google-chrome",
    ];
    candidates.iter().map(PathBuf::from).find(|p| p.is_file())
}

fn locate_wasm_runtime_dir(repo_root: &Path) -> PathBuf {
    let stage = env::temp_dir().join(format!(
        "wodget-stage4-optb-rt-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&stage).unwrap();
    let actor_full = repo_root
        .join("crates/actor-wasm-runtime/target/wasm32-wasip1/release/actor_wasm_runtime.wasm");
    let actor_core = repo_root.join(
        "crates/actor-wasm-runtime/target/wasm32-wasip1/release/actor_wasm_runtime_core.wasm",
    );
    let broker = repo_root
        .join("crates/fetch-broker-wasm/target/wasm32-wasip1/release/fetch_broker_wasm.wasm");
    assert!(
        actor_full.is_file(),
        "missing built actor_wasm_runtime.wasm at {}",
        actor_full.display()
    );
    assert!(
        broker.is_file(),
        "missing built fetch_broker_wasm.wasm at {}",
        broker.display()
    );
    fs::copy(&actor_full, stage.join("actor_wasm_runtime.wasm")).unwrap();
    if actor_core.is_file() {
        fs::copy(&actor_core, stage.join("actor_wasm_runtime_core.wasm")).unwrap();
    }
    fs::copy(&broker, stage.join("fetch_broker_wasm.wasm")).unwrap();
    stage
}

fn cdp_list_targets(port: u16) -> Result<Value, Box<dyn std::error::Error>> {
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
    let mut body = vec![0u8; length];
    stream.read_exact(&mut body)?;
    Ok(serde_json::from_slice(&body)?)
}

struct CdpClient {
    stream: TcpStream,
    next_id: u64,
    console_errors: Vec<String>,
}

impl CdpClient {
    fn connect(ws_url: &str) -> Result<Self, Box<dyn std::error::Error>> {
        let rest = ws_url
            .strip_prefix("ws://")
            .ok_or("expected ws:// CDP URL")?;
        let (host_port, path) = rest.split_once('/').ok_or("missing path in ws URL")?;
        let mut stream = TcpStream::connect(host_port)?;
        stream.set_read_timeout(Some(Duration::from_secs(15)))?;
        write!(
            stream,
            "GET /{path} HTTP/1.1\r\n\
             Host: {host_port}\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
             Sec-WebSocket-Version: 13\r\n\r\n"
        )?;
        let mut header = Vec::new();
        let mut byte = [0u8; 1];
        while !header.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte)?;
            header.push(byte[0]);
        }
        let header_str = String::from_utf8_lossy(&header);
        if !header_str.starts_with("HTTP/1.1 101") {
            return Err(format!("WebSocket upgrade failed: {header_str}").into());
        }
        let mut client = Self {
            stream,
            next_id: 0,
            console_errors: Vec::new(),
        };
        client.call("Runtime.enable", json!({}))?;
        client.call("Page.enable", json!({}))?;
        Ok(client)
    }

    fn send_frame(&mut self, payload: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
        let mut header = Vec::with_capacity(14);
        header.push(0x81);
        if payload.len() < 126 {
            header.push(0x80 | (payload.len() as u8));
        } else if payload.len() < 65536 {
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

    fn eval_promise(&mut self, expr: &str) -> Result<Value, Box<dyn std::error::Error>> {
        let res = self.call(
            "Runtime.evaluate",
            json!({ "expression": expr, "awaitPromise": true, "returnByValue": true }),
        )?;
        if !res["exceptionDetails"].is_null() {
            return Err(format!("JS exception in `{expr}`: {}", res["exceptionDetails"]).into());
        }
        Ok(res["result"]["value"].clone())
    }
}

struct LiveApiHandler {
    boot_calls: Arc<AtomicUsize>,
    notes_calls: Arc<AtomicUsize>,
    save_calls: Arc<AtomicUsize>,
}

impl HttpApiHandler for LiveApiHandler {
    fn handle(&self, method: &str, path: &str, _query: &str, _body: &[u8]) -> Option<ApiResponse> {
        match (method, path) {
            ("POST" | "GET", "/api/boot") => {
                self.boot_calls.fetch_add(1, Ordering::SeqCst);
                Some(ApiResponse::json_ok(r#"{"theme":"solar","count":7}"#))
            }
            ("POST" | "GET", "/api/notes/list") => {
                let n = self.notes_calls.fetch_add(1, Ordering::SeqCst) + 1;
                Some(ApiResponse::json_ok(format!(
                    r#"{{"items":["n1"],"version":{}}}"#,
                    100 + n
                )))
            }
            ("POST", "/api/notes/save") => {
                self.save_calls.fetch_add(1, Ordering::SeqCst);
                Some(ApiResponse::json_ok(r#"{"ok":true}"#))
            }
            _ => None,
        }
    }
}

fn compile_with_runtime(per_actor: bool, runtime_dir: &Path) -> WasmBundle {
    let policy = WodgetPolicy::from_json(MULTI_ACTOR_OPTION_B_POLICY).expect("policy");
    compile_wasm(
        MULTI_ACTOR_OPTION_B_SOURCE,
        &policy,
        Profile::Legacy,
        &WasmEmitOptions {
            enable_ssr: true,
            per_actor_isolation: per_actor,
            runtime_dir: Some(runtime_dir.to_path_buf()),
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile bundle with runtime")
}

#[test]
#[ignore = "requires real Chromium and built actor_wasm_runtime.wasm + fetch_broker_wasm.wasm"]
fn real_chromium_option_b_per_actor_live_b06_b07_ssr_hydration_and_isolated_mismatch() {
    let chrome = find_chromium().expect("Chromium/Chrome/Edge executable not found");
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let runtime_dir = locate_wasm_runtime_dir(&repo_root);
    let mut opt_b_bundle = compile_with_runtime(true, &runtime_dir);
    // Bound per-drain relay pass budget to 32 so clicking `.bump-btn` 20 times (40 B06 writes)
    // genuinely proves `broker_begin_relay_drain()` resets per-drain passes in live Chromium!
    opt_b_bundle
        .manifest
        .relays
        .as_mut()
        .expect("Option B manifest.relays")
        .max_relay_passes = 32;
    let opt_b_ssr = SsrBundle::from_wasm_bundle(&opt_b_bundle).expect("Option B SsrBundle");

    let boot_calls = Arc::new(AtomicUsize::new(0));
    let notes_calls = Arc::new(AtomicUsize::new(0));
    let save_calls = Arc::new(AtomicUsize::new(0));

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback SSR port");
    let server = spawn_ssr_server(
        Arc::new(opt_b_ssr),
        listener,
        SsrHttpServerConfig::default()
            .with_transport(Arc::new(DifferentialTransport {
                notes_version: AtomicUsize::new(0),
            }))
            .with_api_handler(Arc::new(LiveApiHandler {
                boot_calls: Arc::clone(&boot_calls),
                notes_calls: Arc::clone(&notes_calls),
                save_calls: Arc::clone(&save_calls),
            })),
    )
    .expect("spawn Option B SSR server");
    let base_url = server.origin();

    let profile_dir = env::temp_dir().join(format!(
        "wodget-stage4-cdp-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&profile_dir).unwrap();

    let mut child = ProcessCommand::new(&chrome)
        .args([
            "--headless=new",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-networking",
            "--disable-sync",
            "--remote-debugging-port=0",
            "--window-size=1280,860",
            &format!("--user-data-dir={}", profile_dir.display()),
            "about:blank",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn Chromium");

    let active_port_file = profile_dir.join("DevToolsActivePort");
    let ws_url = {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if let Ok(raw) = fs::read_to_string(&active_port_file)
                && let Some(port_line) = raw.lines().next()
                && let Ok(cdp_port) = port_line.trim().parse::<u16>()
                && let Ok(targets) = cdp_list_targets(cdp_port)
                && let Some(u) = targets
                    .as_array()
                    .and_then(|arr| arr.iter().find(|t| t["type"] == "page"))
                    .and_then(|t| t["webSocketDebuggerUrl"].as_str())
            {
                break u.to_owned();
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for Chromium CDP endpoint"
            );
            thread::sleep(Duration::from_millis(50));
        }
    };

    let mut cdp = CdpClient::connect(&ws_url).expect("connect CDP");
    // Install a non-invasive Map probe before page load to audit `shellEffectMeta` entries
    // (`{ actorIdx, localId, stream, persistent }`) so we verify completed one-shot SSR
    // hydration effects are released via `releaseShellEffect(ef.id)` without leaking!
    cdp.call(
        "Page.addScriptToEvaluateOnNewDocument",
        json!({
            "source": r#"
                (() => {
                    const audit = { maps: new Set(), allocated: 0, deleted: 0 };
                    const origSet = Map.prototype.set;
                    const origDelete = Map.prototype.delete;
                    const origClear = Map.prototype.clear;
                    const isShellEffectMeta = (v) =>
                        v && typeof v === 'object'
                        && typeof v.actorIdx === 'number'
                        && typeof v.localId === 'number'
                        && typeof v.stream === 'boolean'
                        && typeof v.persistent === 'boolean';
                    Map.prototype.set = function(k, v) {
                        if (isShellEffectMeta(v)) {
                            audit.maps.add(this);
                            audit.allocated += 1;
                        }
                        return origSet.call(this, k, v);
                    };
                    Map.prototype.delete = function(k) {
                        const res = origDelete.call(this, k);
                        if (res && audit.maps.has(this)) audit.deleted += 1;
                        return res;
                    };
                    Map.prototype.clear = function() {
                        if (audit.maps.has(this)) audit.deleted += this.size;
                        return origClear.call(this);
                    };
                    window.__WODGET_TEST_SHELL_EFFECT_AUDIT__ = () => {
                        let liveSize = 0;
                        for (const m of audit.maps) liveSize += m.size;
                        return {
                            mapCount: audit.maps.size,
                            allocated: audit.allocated,
                            deleted: audit.deleted,
                            liveSize,
                        };
                    };
                })();
            "#
        }),
    )
    .expect("install shellEffectMeta hydration cleanup probe");
    cdp.call("Page.navigate", json!({ "url": format!("{base_url}/") }))
        .expect("navigate to Option B SSR page");

    // Wait for Option B hydration to complete and verify zero double-fetch on initial load
    // AND zero leaked completed one-shot hydration entries in `shellEffectMeta`.
    let initial = cdp
        .eval_promise(
            r#"(async () => {
                const deadline = Date.now() + 8000;
                while (Date.now() < deadline) {
                    if (document.documentElement.dataset.ready === 'true') {
                        return {
                            ready: true,
                            writerTheme: document.querySelector('.writer-theme')?.textContent,
                            readerTheme: document.querySelector('.reader-theme')?.textContent,
                            readerVersion: document.querySelector('.reader-version')?.textContent,
                            bystander: document.querySelector('.bystander-label')?.textContent,
                            replayCount: document.querySelectorAll('script[data-wodget-replay]').length,
                            stats: window.__WODGET_WASM__ ? window.__WODGET_WASM__.getStats() : null,
                            shellEffectAudit: window.__WODGET_TEST_SHELL_EFFECT_AUDIT__
                                ? window.__WODGET_TEST_SHELL_EFFECT_AUDIT__()
                                : null,
                        };
                    }
                    await new Promise(r => setTimeout(r, 50));
                }
                return {
                    ready: false,
                    docReady: document.documentElement.dataset.ready || null,
                    appHtml: document.getElementById('app')?.innerHTML?.slice(0, 300) || null,
                };
            })()"#,
        )
        .expect("evaluate initial hydration");
    assert_eq!(
        initial["ready"], true,
        "Option B SSR page did not become ready: {initial}; console_errors={:?}",
        cdp.console_errors
    );
    assert_eq!(initial["writerTheme"], "light");
    assert_eq!(initial["readerTheme"], "light");
    assert_eq!(initial["readerVersion"], "1");
    assert_eq!(initial["bystander"], "bystander-private-token-991");
    assert_eq!(initial["replayCount"], 4);
    assert_eq!(initial["stats"]["perActorIsolation"], true);
    assert_eq!(initial["stats"]["actorInstanceCount"], 4);
    assert_eq!(initial["stats"]["hydrated"], true);
    assert_eq!(initial["stats"]["hydrationFallback"], false);
    assert_eq!(initial["stats"]["inFlight"], 0);
    assert_eq!(initial["stats"]["dispatches"], 0);
    assert_eq!(initial["stats"]["relayStoreWrites"], 0);
    assert_eq!(initial["stats"]["relayInvalidations"], 0);
    assert_eq!(initial["stats"]["isolatedActorFaults"], 0);
    assert_eq!(initial["stats"]["blockedAttacks"], 0);
    assert!(
        initial["shellEffectAudit"]["allocated"]
            .as_u64()
            .unwrap_or(0)
            >= 2,
        "hydration must have tracked one-shot load_boot + list_notes effects: {}",
        initial["shellEffectAudit"]
    );
    assert_eq!(
        initial["shellEffectAudit"]["liveSize"], 0,
        "completed one-shot hydration effects must be released with ZERO stale entries in shellEffectMeta: {}",
        initial["shellEffectAudit"]
    );
    assert_eq!(
        boot_calls.load(Ordering::SeqCst),
        0,
        "SSR hydration must replay load_boot without browser double-fetch"
    );
    assert_eq!(
        notes_calls.load(Ordering::SeqCst),
        0,
        "SSR hydration must replay list_notes without browser double-fetch"
    );

    // Click writer's B06 `bump-btn` -> verify broker-mediated atomic batch relay transitions
    // reader DIRECTLY `(light, 0) -> (dark, 1)` with ZERO intermediate `(dark, 0)` DOM render!
    let after_b06 = cdp
        .eval_promise(
            r#"(async () => {
                const readerBox = document.querySelector('.reader-box');
                let intermediateNodeSeen = false;
                let intermediateTupleSeen = false;
                const obs = new MutationObserver((records) => {
                    for (const rec of records) {
                        for (const node of rec.addedNodes) {
                            if (node.nodeType === 1 && (node.classList?.contains('reader-intermediate') || node.textContent?.includes('INTERMEDIATE_DARK_ZERO'))) {
                                intermediateNodeSeen = true;
                            }
                            if (node.nodeType === 3 && node.textContent?.includes('INTERMEDIATE_DARK_ZERO')) {
                                intermediateNodeSeen = true;
                            }
                        }
                    }
                    const rt = document.querySelector('.reader-theme')?.textContent;
                    const rc = document.querySelector('.reader-count')?.textContent;
                    if (rt === 'dark' && rc === '0') {
                        intermediateTupleSeen = true;
                    }
                });
                obs.observe(readerBox, { subtree: true, childList: true, characterData: true });
                document.querySelector('.bump-btn').click();
                const deadline = Date.now() + 5000;
                while (Date.now() < deadline) {
                    if (document.querySelector('.reader-theme')?.textContent === 'dark'
                        && document.querySelector('.reader-count')?.textContent === '1') {
                        await new Promise(r => setTimeout(r, 20));
                        obs.disconnect();
                        return {
                            ok: true,
                            writerTheme: document.querySelector('.writer-theme')?.textContent,
                            writerCount: document.querySelector('.writer-count')?.textContent,
                            readerTheme: document.querySelector('.reader-theme')?.textContent,
                            readerCount: document.querySelector('.reader-count')?.textContent,
                            intermediateNodeSeen,
                            intermediateTupleSeen,
                            hasIntermediateEl: Boolean(document.querySelector('.reader-intermediate')),
                        };
                    }
                    await new Promise(r => setTimeout(r, 30));
                }
                obs.disconnect();
                return {
                    ok: false,
                    writerTheme: document.querySelector('.writer-theme')?.textContent,
                    readerTheme: document.querySelector('.reader-theme')?.textContent,
                    readerCount: document.querySelector('.reader-count')?.textContent,
                    intermediateNodeSeen,
                    intermediateTupleSeen,
                };
            })()"#,
        )
        .expect("evaluate live B06 relay");
    assert_eq!(
        after_b06["ok"], true,
        "live B06 store write must relay from writer to reader via CheckedRelayRouter: {after_b06}"
    );
    assert_eq!(after_b06["writerTheme"], "dark");
    assert_eq!(after_b06["writerCount"], "1");
    assert_eq!(after_b06["readerTheme"], "dark");
    assert_eq!(after_b06["readerCount"], "1");
    assert_eq!(
        after_b06["intermediateNodeSeen"], false,
        "atomic batch B06 relay must NEVER create intermediate (dark, 0) DOM node: {after_b06}"
    );
    assert_eq!(
        after_b06["intermediateTupleSeen"], false,
        "atomic batch B06 relay must NEVER observe intermediate (dark, 0) DOM tuple: {after_b06}"
    );
    assert_eq!(after_b06["hasIntermediateEl"], false);

    // Click writer's B07 `save-btn` -> verify POST /api/notes + cross-actor invalidation triggers reader GET /api/notes!
    let after_b07 = cdp
        .eval_promise(
            r#"(async () => {
                document.querySelector('.save-btn').click();
                const deadline = Date.now() + 5000;
                while (Date.now() < deadline) {
                    if (document.querySelector('.writer-saves')?.textContent === '1'
                        && document.querySelector('.reader-version')?.textContent === '101') {
                        return {
                            ok: true,
                            saves: document.querySelector('.writer-saves')?.textContent,
                            readerVersion: document.querySelector('.reader-version')?.textContent,
                            stats: window.__WODGET_WASM__ ? window.__WODGET_WASM__.getStats() : null,
                        };
                    }
                    await new Promise(r => setTimeout(r, 40));
                }
                return {
                    ok: false,
                    saves: document.querySelector('.writer-saves')?.textContent,
                    readerVersion: document.querySelector('.reader-version')?.textContent,
                    stats: window.__WODGET_WASM__ ? window.__WODGET_WASM__.getStats() : null,
                };
            })()"#,
        )
        .expect("evaluate live B07 invalidation");
    assert_eq!(
        after_b07["ok"],
        true,
        "live B07 save+invalidation failed: {after_b07}; save_calls={}, notes_calls={}, console_errors={:?}",
        save_calls.load(Ordering::SeqCst),
        notes_calls.load(Ordering::SeqCst),
        cdp.console_errors
    );
    assert_eq!(after_b07["stats"]["relayStoreWrites"], 2);
    assert_eq!(after_b07["stats"]["relayInvalidations"], 1);
    assert_eq!(after_b07["stats"]["isolatedActorFaults"], 0);
    assert_eq!(after_b07["stats"]["blockedAttacks"], 0);
    assert_eq!(
        save_calls.load(Ordering::SeqCst),
        1,
        "writer save_note POST must fire exactly once"
    );
    assert_eq!(
        notes_calls.load(Ordering::SeqCst),
        1,
        "B07 cross-actor invalidation must trigger reader list_notes re-fetch exactly once"
    );

    // Per-drain pass budget longevity in live Chromium:
    // Click `.bump-btn` 19 more times (total 20 clicks = 40 B06 writes > default 32 `max_relay_passes`),
    // verifying `broker_begin_relay_drain()` resets per-drain pass budget so EVERY write propagates
    // cleanly to `reader` (`count == 20`) with zero stalls, zero blocked attacks, and zero console errors!
    let after_longevity = cdp
        .eval_promise(
            r#"(async () => {
                const btn = document.querySelector('.bump-btn');
                for (let target = 2; target <= 20; target++) {
                    btn.click();
                    const deadline = Date.now() + 2000;
                    while (Date.now() < deadline) {
                        if (document.querySelector('.reader-count')?.textContent === String(target)) {
                            break;
                        }
                        await new Promise(r => setTimeout(r, 10));
                    }
                    if (document.querySelector('.reader-count')?.textContent !== String(target)) {
                        return {
                            ok: false,
                            failedAt: target,
                            writerCount: document.querySelector('.writer-count')?.textContent,
                            readerCount: document.querySelector('.reader-count')?.textContent,
                            stats: window.__WODGET_WASM__ ? window.__WODGET_WASM__.getStats() : null,
                        };
                    }
                }
                return {
                    ok: true,
                    writerCount: document.querySelector('.writer-count')?.textContent,
                    readerCount: document.querySelector('.reader-count')?.textContent,
                    readerTheme: document.querySelector('.reader-theme')?.textContent,
                    stats: window.__WODGET_WASM__ ? window.__WODGET_WASM__.getStats() : null,
                };
            })()"#,
        )
        .expect("evaluate live 20-click per-drain longevity");
    assert_eq!(
        after_longevity["ok"], true,
        "20 clicks (40 B06 writes > 32 max_relay_passes) must propagate every write without stall: {after_longevity}; console_errors={:?}",
        cdp.console_errors
    );
    assert_eq!(after_longevity["writerCount"], "20");
    assert_eq!(after_longevity["readerCount"], "20");
    assert_eq!(after_longevity["readerTheme"], "dark");
    assert_eq!(after_longevity["stats"]["relayStoreWrites"], 40);
    assert_eq!(after_longevity["stats"]["isolatedActorFaults"], 0);
    assert_eq!(after_longevity["stats"]["blockedAttacks"], 0);
    assert!(
        cdp.console_errors.is_empty(),
        "unexpected browser console errors during 20-click longevity: {:?}",
        cdp.console_errors
    );

    // Phase 2: Isolated single-actor `HydrationMismatchError` recovery!
    // Inject a DOM corruption strictly inside `reader_slot` before `dom-shell.mjs` boots,
    // reload `/`, and verify:
    //   - `writer` stays hydrated (`boot_calls` remains 0 — no writer fallback or double-fetch!)
    //   - ONLY `reader` falls back to CSR (`hydrationFallback === true`, `hydrated === true`)
    //     and re-fetches `list_notes` (`notes_calls` increments 1 -> 2, rendering version 102)
    //   - Live `B06` relay from hydrated `writer` to CSR-recovered `reader` still updates BOTH!
    let prev_notes = notes_calls.load(Ordering::SeqCst);
    cdp.call(
        "Page.addScriptToEvaluateOnNewDocument",
        json!({
            "source": r#"
                (() => {
                    let corrupted = false;
                    const tryCorrupt = () => {
                        if (corrupted) return;
                        const slot = document.querySelector('[data-wodget-slot="reader_slot"]');
                        const ver = slot && slot.querySelector('.reader-version');
                        if (slot && ver && ver.textContent === '2') {
                            const junk = document.createElement('span');
                            junk.className = 'corrupt-ssr-node';
                            junk.textContent = 'corrupted';
                            slot.appendChild(junk);
                            corrupted = true;
                        }
                    };
                    const obs = new MutationObserver(() => {
                        tryCorrupt();
                        if (corrupted) obs.disconnect();
                    });
                    obs.observe(document, { childList: true, subtree: true });
                })();
            "#
        }),
    )
    .expect("install reader_slot corruption script");
    cdp.call("Page.navigate", json!({ "url": format!("{base_url}/") }))
        .expect("navigate for isolated HydrationMismatchError check");

    let after_mismatch = cdp
        .eval_promise(
            r#"(async () => {
                const deadline = Date.now() + 8000;
                while (Date.now() < deadline) {
                    if (document.documentElement.dataset.ready === 'true'
                        && document.querySelector('.reader-version')?.textContent === '102') {
                        return {
                            ok: true,
                            writerBoot: document.querySelector('.writer-boot')?.textContent,
                            readerVersion: document.querySelector('.reader-version')?.textContent,
                            bystander: document.querySelector('.bystander-label')?.textContent,
                            corruptLeft: document.querySelectorAll('.corrupt-ssr-node').length,
                            stats: window.__WODGET_WASM__ ? window.__WODGET_WASM__.getStats() : null,
                        };
                    }
                    await new Promise(r => setTimeout(r, 40));
                }
                return {
                    ok: false,
                    docReady: document.documentElement.dataset.ready || null,
                    readerVersion: document.querySelector('.reader-version')?.textContent,
                    stats: window.__WODGET_WASM__ ? window.__WODGET_WASM__.getStats() : null,
                };
            })()"#,
        )
        .expect("evaluate isolated single-actor mismatch recovery");
    assert_eq!(
        after_mismatch["ok"],
        true,
        "isolated reader HydrationMismatchError recovery failed: {after_mismatch}; boot_calls={}, notes_calls={}",
        boot_calls.load(Ordering::SeqCst),
        notes_calls.load(Ordering::SeqCst),
    );
    assert_eq!(after_mismatch["writerBoot"], "solar");
    assert_eq!(after_mismatch["readerVersion"], "102");
    assert_eq!(after_mismatch["bystander"], "bystander-private-token-991");
    assert_eq!(after_mismatch["corruptLeft"], 0);
    assert_eq!(after_mismatch["stats"]["hydrated"], true);
    assert_eq!(after_mismatch["stats"]["hydrationFallback"], true);
    assert_eq!(
        boot_calls.load(Ordering::SeqCst),
        0,
        "writer must remain hydrated with zero boot double-fetch when ONLY reader mismatches"
    );
    assert_eq!(
        notes_calls.load(Ordering::SeqCst),
        prev_notes + 1,
        "only reader must fall back to CSR and fetch list_notes"
    );

    // Verify B06 relay still works from hydrated writer -> CSR-recovered reader!
    let post_recovery_b06 = cdp
        .eval_promise(
            r#"(async () => {
                document.querySelector('.bump-btn').click();
                const deadline = Date.now() + 5000;
                while (Date.now() < deadline) {
                    if (document.querySelector('.reader-theme')?.textContent === 'dark'
                        && document.querySelector('.reader-count')?.textContent === '1') {
                        return { ok: true };
                    }
                    await new Promise(r => setTimeout(r, 30));
                }
                return {
                    ok: false,
                    readerTheme: document.querySelector('.reader-theme')?.textContent,
                    readerCount: document.querySelector('.reader-count')?.textContent,
                };
            })()"#,
        )
        .expect("evaluate post-recovery B06 relay");
    assert_eq!(
        post_recovery_b06["ok"], true,
        "B06 relay must still deliver from hydrated writer to CSR-recovered reader: {post_recovery_b06}"
    );
    assert!(
        cdp.console_errors.is_empty(),
        "unexpected browser console errors: {:?}",
        cdp.console_errors
    );

    let _ = child.kill();
    let _ = child.wait();
    drop(server);
    let _ = fs::remove_dir_all(&profile_dir);
    let _ = fs::remove_dir_all(&runtime_dir);
}

#[test]
#[ignore = "requires real Chromium and built actor_wasm_runtime.wasm + fetch_broker_wasm.wasm"]
fn real_chromium_option_b_atomic_ssr_hydration_preserves_batch_and_zero_double_fetch() {
    let chrome = find_chromium().expect("Chromium/Chrome/Edge executable not found");
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let runtime_dir = locate_wasm_runtime_dir(&repo_root);

    const ATOMIC_HYDRATE_SOURCE: &str = r#"
app "SSR Atomic Batch Hydration Test" {
  layout workspace {
    <main class="atomic-shell">
      <section class="reader-pane"><actor-slot name="reader_slot" /></section>
    </main>
  }

  record Empty {}
  record BootPayload { theme: text; count: number; }
  record SnapReq { theme: text; count: number; }
  record SnapRes { label: text; }

  data shared {
    theme: text = "light";
    count: number = 0;
  }

  capability set_theme writes shared.theme;
  capability set_count writes shared.count;
  capability load_boot query(Empty) -> BootPayload;
  capability load_snap query(SnapReq) -> SnapRes;

  headless actor writer {
    uses load_boot, set_theme, set_count;
    reads shared;
    state last_theme: text = "light";
    resource boot: BootPayload = load_boot(Empty {}) ready apply_boot;

    action apply_boot(res: BootPayload) {
      set last_theme = res.theme;
    }

    action publish_boot() {
      invoke set_theme("dark");
      invoke set_count(shared.count + 1);
    }
  }

  actor reader {
    uses load_snap;
    reads shared;
    resource snap: SnapRes = load_snap(SnapReq { theme: shared.theme, count: shared.count });
    derive is_intermediate_dark_zero: bool = shared.theme == "dark" && shared.count == 0;

    view in reader_slot {
      <div class="reader-atomic">
        <span class="r-theme">{shared.theme}</span>
        <span class="r-count">{shared.count}</span>
        {#if is_intermediate_dark_zero}<span class="reader-intermediate">INTERMEDIATE_DARK_ZERO</span>{/if}
        <span class="r-snap">{#if has_value(snap.data)}{value_or(snap.data, SnapRes { label: "none" }).label}{:else}loading{/if}</span>
      </div>
    }
  }
}
"#;
    const ATOMIC_HYDRATE_POLICY: &str = r#"{
  "schema_version": 3,
  "data": { "shared": { "fields": { "theme": "text", "count": "number" } } },
  "capabilities": {
    "set_theme": { "store": "shared", "field": "theme" },
    "set_count": { "store": "shared", "field": "count" }
  },
  "records": {
    "Empty": {},
    "BootPayload": { "theme": "text", "count": "number" },
    "SnapReq": { "theme": "text", "count": "number" },
    "SnapRes": { "label": "text" }
  },
  "providers": {
    "boot_api": { "transport": "json", "path": "/api/boot" },
    "snap_api": { "transport": "json", "path": "/api/snap" }
  },
  "operations": {
    "load_boot": {
      "kind": "query",
      "input": { "record": "Empty" },
      "output": { "record": "BootPayload" },
      "binding": "boot_api"
    },
    "load_snap": {
      "kind": "query",
      "input": { "record": "SnapReq" },
      "output": { "record": "SnapRes" },
      "binding": "snap_api"
    }
  },
  "actors": {
    "writer": { "reads": ["shared"], "uses": ["load_boot", "set_theme", "set_count"] },
    "reader": { "reads": ["shared"], "uses": ["load_snap"] }
  }
}"#;

    let policy = WodgetPolicy::from_json(ATOMIC_HYDRATE_POLICY).expect("atomic hydrate policy");
    let wasm_bundle = compile_wasm(
        ATOMIC_HYDRATE_SOURCE,
        &policy,
        Profile::Legacy,
        &WasmEmitOptions {
            enable_ssr: true,
            per_actor_isolation: true,
            runtime_dir: Some(runtime_dir.clone()),
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile atomic hydrate bundle");
    let mut ssr_bundle = SsrBundle::from_wasm_bundle(&wasm_bundle).expect("atomic SsrBundle");

    // Override `actor-0.wir` so `apply_boot` atomically invokes BOTH `set_theme` and `set_count`
    // in one SSR B06 wave, and refresh `manifest_json` so browser SHA-256 verification matches.
    let writer_program = Program {
        operations: vec![OperationSpec {
            name: "load_boot".to_owned(),
            kind: OP_QUERY,
            invalidates: vec![],
            output_type: None,
            item_type: None,
        }],
        data_stores: vec![DataStore {
            name: "shared".to_owned(),
            fields: vec![
                (
                    "theme".to_owned(),
                    actor_wasm_runtime::value::Value::Text("light".to_owned()),
                ),
                (
                    "count".to_owned(),
                    actor_wasm_runtime::value::Value::Num(0.0),
                ),
            ],
        }],
        capabilities: vec![
            (
                "set_theme".to_owned(),
                "shared".to_owned(),
                "theme".to_owned(),
            ),
            (
                "set_count".to_owned(),
                "shared".to_owned(),
                "count".to_owned(),
            ),
        ],
        actors: vec![Actor {
            name: "writer".to_owned(),
            reads: vec!["shared".to_owned()],
            uses: vec![
                "load_boot".to_owned(),
                "set_theme".to_owned(),
                "set_count".to_owned(),
            ],
            state: vec![],
            scope_fields: vec![],
            derived: vec![],
            resources: vec![Resource {
                name: "boot".to_owned(),
                operation: "load_boot".to_owned(),
                op_kind: OP_QUERY,
                query: None,
                argument: Expr::Record(vec![]),
                when: None,
                watch: None,
                ready: Some("apply_boot".to_owned()),
                family: None,
                cursor: None,
                cache: None,
                data_parents: vec![],
            }],
            resource_order: vec!["boot".to_owned()],
            interactions: vec![],
            actions: vec![Action {
                name: "apply_boot".to_owned(),
                scope: None,
                concurrency: CONC_DROP,
                lifetime: LIFE_ACTOR,
                params: vec![],
                body: vec![
                    Stmt::Invoke {
                        capability: "set_theme".to_owned(),
                        store: "shared".to_owned(),
                        field: "theme".to_owned(),
                        argument: Expr::Field {
                            base: Box::new(Expr::SrcResource {
                                name: "boot".to_owned(),
                                member: "data".to_owned(),
                            }),
                            name: "theme".to_owned(),
                        },
                    },
                    Stmt::Invoke {
                        capability: "set_count".to_owned(),
                        store: "shared".to_owned(),
                        field: "count".to_owned(),
                        argument: Expr::Field {
                            base: Box::new(Expr::SrcResource {
                                name: "boot".to_owned(),
                                member: "data".to_owned(),
                            }),
                            name: "count".to_owned(),
                        },
                    },
                ],
            }],
            view: vec![],
            headless: true,
            surfaces: vec![],
        }],
        ..Program::default()
    };
    let actor0_wir = encode_program(&writer_program);
    let actor0_sha = format!("{:x}", Sha256::digest(&actor0_wir));
    ssr_bundle.manifest.artifacts.insert(
        "actor-0.wir".to_owned(),
        ArtifactDigest {
            bytes: actor0_wir.len(),
            sha256: actor0_sha,
        },
    );
    ssr_bundle.manifest_json =
        serde_json::to_string_pretty(&ssr_bundle.manifest).expect("reserialize manifest_json");
    ssr_bundle.assets.insert(
        "actor-0.wir".to_owned(),
        ServedAsset {
            bytes: actor0_wir,
            mime: "application/octet-stream".to_owned(),
        },
    );

    struct AtomicSsrTransport;
    impl SsrTransport for AtomicSsrTransport {
        fn execute_query(&self, req: &SsrQueryRequest) -> SsrQueryOutcome {
            match req.path.as_str() {
                "/api/boot" => SsrQueryOutcome::OkJson(r#"{"theme":"dark","count":1}"#.to_owned()),
                "/api/snap" => {
                    let parsed: Value = req
                        .body
                        .as_deref()
                        .and_then(|b| serde_json::from_slice(b).ok())
                        .unwrap_or_else(|| json!({}));
                    let theme = parsed["theme"].as_str().unwrap_or("?");
                    let count = parsed["count"].as_i64().unwrap_or(-1);
                    SsrQueryOutcome::OkJson(
                        json!({ "label": format!("snap-{theme}-{count}") }).to_string(),
                    )
                }
                other => SsrQueryOutcome::Error {
                    code: "not_found".to_owned(),
                    message: format!("unexpected path {other}"),
                },
            }
        }
    }

    struct AtomicHttpApi {
        boot_calls: Arc<AtomicUsize>,
        snap_calls: Arc<AtomicUsize>,
    }
    impl HttpApiHandler for AtomicHttpApi {
        fn handle(
            &self,
            method: &str,
            path: &str,
            _query: &str,
            _body: &[u8],
        ) -> Option<ApiResponse> {
            match (method, path) {
                ("POST" | "GET", "/api/boot") => {
                    self.boot_calls.fetch_add(1, Ordering::SeqCst);
                    Some(ApiResponse::json_ok(r#"{"theme":"dark","count":1}"#))
                }
                ("POST" | "GET", "/api/snap") => {
                    self.snap_calls.fetch_add(1, Ordering::SeqCst);
                    Some(ApiResponse::json_ok(r#"{"label":"browser-refetched"}"#))
                }
                _ => None,
            }
        }
    }

    let boot_calls = Arc::new(AtomicUsize::new(0));
    let snap_calls = Arc::new(AtomicUsize::new(0));
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback atomic SSR port");
    let server = spawn_ssr_server(
        Arc::new(ssr_bundle),
        listener,
        SsrHttpServerConfig::default()
            .with_transport(Arc::new(AtomicSsrTransport))
            .with_api_handler(Arc::new(AtomicHttpApi {
                boot_calls: Arc::clone(&boot_calls),
                snap_calls: Arc::clone(&snap_calls),
            })),
    )
    .expect("spawn atomic SSR server");
    let base_url = server.origin();

    let profile_dir = env::temp_dir().join(format!(
        "wodget-stage4-atomic-hydrate-cdp-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&profile_dir).unwrap();

    let mut child = ProcessCommand::new(&chrome)
        .args([
            "--headless=new",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-networking",
            "--disable-sync",
            "--remote-debugging-port=0",
            "--window-size=1280,860",
            &format!("--user-data-dir={}", profile_dir.display()),
            "about:blank",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn Chromium");

    let active_port_file = profile_dir.join("DevToolsActivePort");
    let ws_url = {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if let Ok(raw) = fs::read_to_string(&active_port_file)
                && let Some(port_line) = raw.lines().next()
                && let Ok(cdp_port) = port_line.trim().parse::<u16>()
                && let Ok(targets) = cdp_list_targets(cdp_port)
                && let Some(u) = targets
                    .as_array()
                    .and_then(|arr| arr.iter().find(|t| t["type"] == "page"))
                    .and_then(|t| t["webSocketDebuggerUrl"].as_str())
            {
                break u.to_owned();
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for Chromium CDP endpoint"
            );
            thread::sleep(Duration::from_millis(50));
        }
    };

    let mut cdp = CdpClient::connect(&ws_url).expect("connect CDP");
    cdp.call("Page.enable", json!({})).expect("Page.enable");
    cdp.call("Runtime.enable", json!({}))
        .expect("Runtime.enable");
    cdp.call("Page.navigate", json!({ "url": format!("{base_url}/") }))
        .expect("navigate to atomic SSR page");

    let hydrated = cdp
        .eval_promise(
            r#"(async () => {
                const deadline = Date.now() + 8000;
                while (Date.now() < deadline) {
                    if (document.documentElement.dataset.ready === 'true') {
                        return {
                            ok: true,
                            theme: document.querySelector('.r-theme')?.textContent,
                            count: document.querySelector('.r-count')?.textContent,
                            snap: document.querySelector('.r-snap')?.textContent,
                            intermediateNodes: document.querySelectorAll('.reader-intermediate').length,
                            stats: window.__WODGET_WASM__ ? window.__WODGET_WASM__.getStats() : null,
                        };
                    }
                    await new Promise(r => setTimeout(r, 30));
                }
                return {
                    ok: false,
                    docReady: document.documentElement.dataset.ready || null,
                    stats: window.__WODGET_WASM__ ? window.__WODGET_WASM__.getStats() : null,
                };
            })()"#,
        )
        .expect("evaluate atomic SSR hydration");

    assert_eq!(
        hydrated["ok"], true,
        "atomic SSR page failed to hydrate: {hydrated}"
    );
    assert_eq!(hydrated["theme"], "dark");
    assert_eq!(hydrated["count"], "1");
    assert_eq!(hydrated["snap"], "snap-dark-1");
    assert_eq!(hydrated["intermediateNodes"], 0);
    assert_eq!(
        hydrated["stats"]["hydrated"], true,
        "atomic SSR batch must hydrate cleanly: {hydrated}"
    );
    assert_eq!(
        hydrated["stats"]["hydrationFallback"], false,
        "atomic SSR batch must NOT trigger HydrationMismatchError fallback: {hydrated}"
    );
    assert_eq!(
        boot_calls.load(Ordering::SeqCst),
        0,
        "hydrated writer must NOT double-fetch /api/boot"
    );
    assert_eq!(
        snap_calls.load(Ordering::SeqCst),
        0,
        "hydrated reader must NOT double-fetch /api/snap or fetch intermediate (dark, 0)"
    );
    assert!(
        cdp.console_errors.is_empty(),
        "unexpected browser console errors during atomic SSR hydration: {:?}",
        cdp.console_errors
    );

    let _ = child.kill();
    let _ = child.wait();
    drop(server);
    let _ = fs::remove_dir_all(&profile_dir);
    let _ = fs::remove_dir_all(&runtime_dir);
}

// ===========================================================================
// Wave 2 Regression & Measurement Suite (`A1`, `A2`, `A4`, `B1`, Chromium `A2`/`A3`)
// ===========================================================================

fn compile_option_b_ssr_bundle(source: &str, policy_json: &str, tag: &str) -> SsrBundle {
    let policy = WodgetPolicy::from_json(policy_json)
        .unwrap_or_else(|e| panic!("{tag} policy invalid: {e}"));
    let wasm_bundle = compile_wasm(
        source,
        &policy,
        Profile::Legacy,
        &WasmEmitOptions {
            enable_ssr: true,
            per_actor_isolation: true,
            ..WasmEmitOptions::default()
        },
    )
    .unwrap_or_else(|e| panic!("compile {tag} bundle: {e:?}"));
    SsrBundle::from_wasm_bundle(&wasm_bundle).unwrap_or_else(|e| panic!("{tag} SsrBundle: {e:?}"))
}

fn patch_actor_wir_in_bundle(bundle: &mut SsrBundle, actor_idx: usize, program: &Program) {
    let wir_name = format!("actor-{actor_idx}.wir");
    let wir_bytes = encode_program(program);
    let sha = format!("{:x}", Sha256::digest(&wir_bytes));
    bundle.manifest.artifacts.insert(
        wir_name.clone(),
        ArtifactDigest {
            bytes: wir_bytes.len(),
            sha256: sha,
        },
    );
    bundle.manifest_json =
        serde_json::to_string_pretty(&bundle.manifest).expect("reserialize manifest_json");
    bundle.assets.insert(
        wir_name,
        ServedAsset {
            bytes: wir_bytes,
            mime: "application/octet-stream".to_owned(),
        },
    );
}

fn patch_actor_action_body(
    bundle: &mut SsrBundle,
    actor_idx: usize,
    action_name: &str,
    new_body: Vec<Stmt>,
) {
    let wir_name = format!("actor-{actor_idx}.wir");
    let raw = &bundle.assets.get(&wir_name).expect("actor wir asset").bytes;
    let mut prog = decode_program(raw).expect("decode actor wir");
    let act = prog.actors[0]
        .actions
        .iter_mut()
        .find(|a| a.name == action_name)
        .expect("action in actor wir");
    act.body = new_body;
    patch_actor_wir_in_bundle(bundle, actor_idx, &prog);
}

fn total_per_actor_replay_script_bytes(html: &str) -> usize {
    let mut total = 0usize;
    let needle = "<script type=\"application/json\" data-wodget-replay=\"a";
    let mut rest = html;
    while let Some(pos) = rest.find(needle) {
        let after = &rest[pos..];
        let Some(end_pos) = after.find("</script>") else {
            break;
        };
        let block_len = end_pos + "</script>".len();
        total += block_len;
        rest = &after[block_len..];
    }
    total
}

fn set_bundle_max_relay_passes(bundle: &mut SsrBundle, max_passes: usize) {
    bundle
        .manifest
        .relays
        .as_mut()
        .expect("relays manifest")
        .max_relay_passes = max_passes;
    bundle.manifest_json =
        serde_json::to_string_pretty(&bundle.manifest).expect("reserialize manifest_json");
}

#[test]
fn wave2_a1_atomic_tx_allowance_boundaries_and_writer_recovery_sync_and_async() {
    // 1. Direct BrokerEngine::route_store_write_batch boundary checks (`rem - 1`, `rem`, `rem + 1`):
    //    Verify `rem + 1` rejects atomically with ZERO broker state consumption (`relay_seq` and
    //    remaining `relay_passes` are completely unchanged).
    {
        let mut broker = InProcessBrokerEngine::new();
        let w_theme = StoreWriteGrant {
            writer_actor: 0,
            cap_id: 0,
            store_id: 0,
            field_id: 0,
        };
        let w_count = StoreWriteGrant {
            writer_actor: 0,
            cap_id: 1,
            store_id: 0,
            field_id: 1,
        };
        let init_wire = encode_init_relays(&InitRelaysInput {
            actor_count: 3,
            max_relay_passes: 5,
            declared_writes: vec![w_theme, w_count],
            approved_writes: vec![w_theme, w_count],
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
                    kind: 0,
                    writer_actor: 0,
                    reader_actor: 1,
                    channel_id: 0,
                    sub_id: 0,
                },
                RelayEdge {
                    kind: 0,
                    writer_actor: 0,
                    reader_actor: 1,
                    channel_id: 0,
                    sub_id: 1,
                },
                RelayEdge {
                    kind: 0,
                    writer_actor: 0,
                    reader_actor: 2,
                    channel_id: 0,
                    sub_id: 0,
                },
                RelayEdge {
                    kind: 0,
                    writer_actor: 0,
                    reader_actor: 2,
                    channel_id: 0,
                    sub_id: 1,
                },
            ],
        });
        assert_eq!(broker.init_relays(&init_wire), 1);
        assert_eq!(broker.begin_relay_drain(), 1);

        let two_write_batch = encode_route_store_write_batch(&RouteStoreWriteBatchInput {
            tx_id: 1,
            writes: vec![
                RouteStoreWriteBatchItem {
                    write: w_theme,
                    declared_slot: 0,
                    approved_slot: 0,
                },
                RouteStoreWriteBatchItem {
                    write: w_count,
                    declared_slot: 1,
                    approved_slot: 1,
                },
            ],
        });
        // `rem = 5`, tx size `2` (`<= rem - 1`): succeeds, consumes 2 (rem = 3), seq 1..=2.
        let (rc1, out1) = broker.route_store_write_batch(&two_write_batch);
        assert_eq!(rc1, 1);
        let d1 = decode_route_store_write_batch_output(&out1).unwrap();
        assert!(d1.admitted);
        assert_eq!(d1.tx_id, 1);
        assert_eq!(d1.entries.len(), 2);
        assert_eq!(d1.entries[0].relay_seq, 1);
        assert_eq!(d1.entries[1].relay_seq, 2);
        assert_eq!(d1.entries[0].recipients, vec![1, 2]);

        // `rem = 3`, tx size `2` (`rem - 1`): succeeds, consumes 2 (rem = 1), seq 3..=4.
        let (rc2, out2) = broker.route_store_write_batch(&two_write_batch);
        assert_eq!(rc2, 1);
        let d2 = decode_route_store_write_batch_output(&out2).unwrap();
        assert_eq!(d2.entries[0].relay_seq, 3);
        assert_eq!(d2.entries[1].relay_seq, 4);

        // `rem = 1`, tx size `2` (`rem + 1`): MUST reject atomically with ZERO state consumed!
        let (rc_deny, out_deny) = broker.route_store_write_batch(&two_write_batch);
        assert_eq!(rc_deny, 0, "tx size 2 with rem=1 must be denied");
        let d_deny = decode_route_store_write_batch_output(&out_deny).unwrap();
        assert!(!d_deny.admitted);
        assert!(d_deny.entries.is_empty());

        // Prove ZERO budget and ZERO relay_seq were consumed by the rejected tx:
        // a 1-write tx (`== rem`) still succeeds with exact `relay_seq == 5`!
        let one_write_batch = encode_route_store_write_batch(&RouteStoreWriteBatchInput {
            tx_id: 2,
            writes: vec![RouteStoreWriteBatchItem {
                write: w_theme,
                declared_slot: 0,
                approved_slot: 0,
            }],
        });
        let (rc_exact, out_exact) = broker.route_store_write_batch(&one_write_batch);
        assert_eq!(
            rc_exact, 1,
            "remaining 1 pass must still be intact after rejected 2-write tx"
        );
        let d_exact = decode_route_store_write_batch_output(&out_exact).unwrap();
        assert!(d_exact.admitted);
        assert_eq!(d_exact.entries.len(), 1);
        assert_eq!(
            d_exact.entries[0].relay_seq, 5,
            "rejected tx must NOT advance relay_seq"
        );
    }

    // 2. End-to-end sync + async SSR multi-recipient (`writer` + `reader_a` + `reader_b` + `bystander`)
    //    testing `rem - 1` (max_relay_passes = 3), `rem` (2), and `rem + 1` (1) with defined writer
    //    retirement and unaffected peer continuity!
    const A1_MULTI_RECIPIENT_SOURCE: &str = r#"
app "Wave2 A1 Multi-Recipient" {
  layout workspace {
    <main class="a1-shell">
      <section><actor-slot name="reader_a_slot" /></section>
      <section><actor-slot name="reader_b_slot" /></section>
      <section><actor-slot name="bystander_slot" /></section>
    </main>
  }

  record Empty {}
  record BootRes { theme: text; count: number; }
  record SnapReq { theme: text; count: number; }
  record SnapRes { label: text; }
  record BystanderRes { msg: text; }

  data shared {
    theme: text = "light";
    count: number = 0;
  }

  capability set_theme writes shared.theme;
  capability set_count writes shared.count;
  capability load_boot query(Empty) -> BootRes;
  capability load_snap query(SnapReq) -> SnapRes;
  capability load_bystander query(Empty) -> BystanderRes;

  headless actor writer {
    uses load_boot, set_theme, set_count;
    reads shared;
    state last_theme: text = "light";
    resource boot: BootRes = load_boot(Empty {}) ready apply_boot;
    action apply_boot(res: BootRes) {
      set last_theme = res.theme;
    }
    action publish_boot() {
      invoke set_theme("dark");
      invoke set_count(1);
    }
  }

  actor reader_a {
    uses load_snap;
    reads shared;
    resource snap: SnapRes = load_snap(SnapReq { theme: shared.theme, count: shared.count });
    derive intermediate: bool = shared.theme == "dark" && shared.count == 0;
    view in reader_a_slot {
      <div class="ra">
        <span class="ra-theme">{shared.theme}</span>
        <span class="ra-count">{shared.count}</span>
        {#if intermediate}<span class="ra-bad">INTERMEDIATE</span>{/if}
        <span class="ra-snap">{#if has_value(snap.data)}{value_or(snap.data, SnapRes { label: "none" }).label}{:else}loading{/if}</span>
      </div>
    }
  }

  actor reader_b {
    uses load_snap;
    reads shared;
    resource snap: SnapRes = load_snap(SnapReq { theme: shared.theme, count: shared.count });
    derive intermediate: bool = shared.theme == "dark" && shared.count == 0;
    view in reader_b_slot {
      <div class="rb">
        <span class="rb-theme">{shared.theme}</span>
        <span class="rb-count">{shared.count}</span>
        {#if intermediate}<span class="rb-bad">INTERMEDIATE</span>{/if}
        <span class="rb-snap">{#if has_value(snap.data)}{value_or(snap.data, SnapRes { label: "none" }).label}{:else}loading{/if}</span>
      </div>
    }
  }

  actor bystander {
    uses load_bystander;
    resource note: BystanderRes = load_bystander(Empty {});
    view in bystander_slot {
      <div class="bystander">{#if has_value(note.data)}{value_or(note.data, BystanderRes { msg: "none" }).msg}{:else}loading{/if}</div>
    }
  }
}
"#;
    const A1_MULTI_RECIPIENT_POLICY: &str = r#"{
  "schema_version": 3,
  "data": { "shared": { "fields": { "theme": "text", "count": "number" } } },
  "capabilities": {
    "set_theme": { "store": "shared", "field": "theme" },
    "set_count": { "store": "shared", "field": "count" }
  },
  "records": {
    "Empty": {},
    "BootRes": { "theme": "text", "count": "number" },
    "SnapReq": { "theme": "text", "count": "number" },
    "SnapRes": { "label": "text" },
    "BystanderRes": { "msg": "text" }
  },
  "providers": {
    "boot_api": { "transport": "json", "path": "/api/boot" },
    "snap_api": { "transport": "json", "path": "/api/snap" },
    "bystander_api": { "transport": "json", "path": "/api/bystander" }
  },
  "operations": {
    "load_boot": { "kind": "query", "input": { "record": "Empty" }, "output": { "record": "BootRes" }, "binding": "boot_api" },
    "load_snap": { "kind": "query", "input": { "record": "SnapReq" }, "output": { "record": "SnapRes" }, "binding": "snap_api" },
    "load_bystander": { "kind": "query", "input": { "record": "Empty" }, "output": { "record": "BystanderRes" }, "binding": "bystander_api" }
  },
  "actors": {
    "writer": { "reads": ["shared"], "uses": ["load_boot", "set_theme", "set_count"] },
    "reader_a": { "reads": ["shared"], "uses": ["load_snap"] },
    "reader_b": { "reads": ["shared"], "uses": ["load_snap"] },
    "bystander": { "reads": [], "uses": ["load_bystander"] }
  }
}"#;

    let mut base_bundle =
        compile_option_b_ssr_bundle(A1_MULTI_RECIPIENT_SOURCE, A1_MULTI_RECIPIENT_POLICY, "a1");
    patch_actor_action_body(
        &mut base_bundle,
        0,
        "apply_boot",
        vec![
            Stmt::Invoke {
                capability: "set_theme".to_owned(),
                store: "shared".to_owned(),
                field: "theme".to_owned(),
                argument: Expr::Field {
                    base: Box::new(Expr::SrcResource {
                        name: "boot".to_owned(),
                        member: "data".to_owned(),
                    }),
                    name: "theme".to_owned(),
                },
            },
            Stmt::Invoke {
                capability: "set_count".to_owned(),
                store: "shared".to_owned(),
                field: "count".to_owned(),
                argument: Expr::Field {
                    base: Box::new(Expr::SrcResource {
                        name: "boot".to_owned(),
                        member: "data".to_owned(),
                    }),
                    name: "count".to_owned(),
                },
            },
        ],
    );

    struct A1Transport {
        snap_reqs: Mutex<Vec<(String, i64)>>,
    }
    impl SsrTransport for A1Transport {
        fn execute_query(&self, req: &SsrQueryRequest) -> SsrQueryOutcome {
            match req.path.as_str() {
                "/api/boot" => SsrQueryOutcome::OkJson(r#"{"theme":"dark","count":1}"#.to_owned()),
                "/api/snap" => {
                    let v: Value = req
                        .body
                        .as_deref()
                        .and_then(|b| serde_json::from_slice(b).ok())
                        .unwrap_or_else(|| json!({}));
                    let t = v["theme"].as_str().unwrap_or("?").to_owned();
                    let c = v["count"].as_i64().unwrap_or(-1);
                    self.snap_reqs.lock().unwrap().push((t.clone(), c));
                    SsrQueryOutcome::OkJson(json!({ "label": format!("snap-{t}-{c}") }).to_string())
                }
                "/api/bystander" => {
                    SsrQueryOutcome::OkJson(r#"{"msg":"bystander-alive"}"#.to_owned())
                }
                other => SsrQueryOutcome::Error {
                    code: "not_found".to_owned(),
                    message: other.to_owned(),
                },
            }
        }
    }

    for (max_passes, expect_admitted) in [(3usize, true), (2usize, true), (1usize, false)] {
        let mut bundle = base_bundle.clone();
        set_bundle_max_relay_passes(&mut bundle, max_passes);

        let sync_t = Arc::new(A1Transport {
            snap_reqs: Mutex::new(Vec::new()),
        });
        let mut actor = InProcessActorEngine::new();
        let mut broker = InProcessBrokerEngine::new();
        let mut sync_out = Vec::new();
        let _ = stream_page(
            &bundle,
            &SsrRequest::new("/", "")
                .with_dom_prefix(format!("wm-a1-sync-{max_passes}"))
                .with_deadline_ms(3_000),
            &mut actor,
            &mut broker,
            Arc::clone(&sync_t),
            &mut sync_out,
        )
        .expect("a1 sync stream_page");
        let sync_html = String::from_utf8(sync_out).unwrap();
        let sync_snaps = sync_t.snap_reqs.lock().unwrap().clone();

        let async_t = Arc::new(A1Transport {
            snap_reqs: Mutex::new(Vec::new()),
        });
        let mut async_out = VecAsyncOutput::new();
        let _ = block_on_std(stream_page_async(
            &bundle,
            &AsyncSsrRequest::new("/", "")
                .with_dom_prefix(format!("wm-a1-async-{max_passes}"))
                .with_deadline_ms(3_000),
            Arc::new(SyncTransportAdapter::new(
                Arc::clone(&async_t) as Arc<dyn SsrTransport>
            )),
            &mut async_out,
        ))
        .expect("a1 async stream_page_async");
        let async_html = async_out.into_string().unwrap();
        let async_snaps = async_t.snap_reqs.lock().unwrap().clone();

        for (mode, html, snaps) in [
            ("sync", &sync_html, &sync_snaps),
            ("async", &async_html, &async_snaps),
        ] {
            assert!(
                !html.contains("INTERMEDIATE"),
                "{mode} max_passes={max_passes} must NEVER render intermediate (dark, 0)"
            );
            assert!(
                !snaps.iter().any(|(t, c)| t == "dark" && *c == 0),
                "{mode} max_passes={max_passes} must NEVER emit intermediate (dark, 0) query: {snaps:?}"
            );
            assert!(
                html.contains("bystander-alive"),
                "{mode} max_passes={max_passes}: unaffected bystander must stay live"
            );
            let replays = extract_per_actor_replays(html);
            assert_eq!(replays["a3"]["entries"].as_array().unwrap().len(), 1);

            for reader_key in ["a1", "a2"] {
                let store_entries: Vec<&Value> = replays[reader_key]["entries"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|e| e["kind"] == "store_update")
                    .collect();
                if expect_admitted {
                    assert_eq!(
                        store_entries.len(),
                        2,
                        "{mode} max_passes={max_passes}: {reader_key} must receive both atomic updates"
                    );
                    assert_eq!(store_entries[0]["tx_id"], 1);
                    assert_eq!(store_entries[1]["tx_id"], 1);
                    assert_eq!(
                        store_entries[0]["relay_batch"],
                        store_entries[1]["relay_batch"]
                    );
                    assert_eq!(
                        replays[reader_key]["store_revisions"],
                        json!({ "shared.theme": 1, "shared.count": 2 })
                    );
                    assert!(html.contains("snap-dark-1"));
                } else {
                    assert!(
                        store_entries.is_empty(),
                        "{mode} max_passes={max_passes} (`rem + 1`): {reader_key} must receive ZERO partial store updates: {store_entries:?}"
                    );
                    assert_eq!(
                        replays[reader_key]["store_revisions"],
                        json!({}),
                        "{mode} max_passes={max_passes}: {reader_key} must have ZERO store_revisions"
                    );
                    assert!(
                        !html.contains("snap-dark-1"),
                        "{mode} max_passes={max_passes}: rejected tx must not trigger snap-dark-1"
                    );
                    assert!(
                        replays["a0"]["store_revisions"]
                            .as_object()
                            .unwrap()
                            .is_empty(),
                        "{mode} max_passes={max_passes}: rejected writer must have ZERO store_revisions"
                    );
                }
            }
        }
    }

    // 3. Nested relay cascade (`writer -> mid -> leaf`, 2 writes + 2 writes = 4 total):
    //    `max_relay_passes = 4` (`rem`) succeeds end-to-end; `max_relay_passes = 3` (`rem + 1` on
    //    the cascade) admits `writer -> mid` (leaving `rem = 1`), rejects `mid -> leaf` atomically
    //    with ZERO partial fields on `leaf`, and retires `mid` while keeping `writer` and `leaf` intact!
    const A1_CASCADE_SOURCE: &str = r#"
app "Wave2 A1 Nested Cascade" {
  layout workspace {
    <main class="cascade-shell">
      <section><actor-slot name="mid_slot" /></section>
      <section><actor-slot name="leaf_slot" /></section>
    </main>
  }

  record Empty {}
  record BootRes { theme: text; count: number; }
  record MidReq { theme: text; count: number; }
  record MidRes { tag: text; ver: number; }

  data s1 {
    theme: text = "light";
    count: number = 0;
  }
  data s2 {
    tag: text = "init";
    ver: number = 0;
  }

  capability set_s1_theme writes s1.theme;
  capability set_s1_count writes s1.count;
  capability set_s2_tag writes s2.tag;
  capability set_s2_ver writes s2.ver;
  capability load_boot query(Empty) -> BootRes;
  capability load_mid query(MidReq) -> MidRes;

  headless actor writer {
    uses load_boot, set_s1_theme, set_s1_count;
    reads s1;
    state last_theme: text = "light";
    resource boot: BootRes = load_boot(Empty {}) ready on_boot;
    action on_boot(res: BootRes) {
      set last_theme = res.theme;
    }
    action publish_s1() {
      invoke set_s1_theme("dark");
      invoke set_s1_count(1);
    }
  }

  actor mid {
    uses load_mid, set_s2_tag, set_s2_ver;
    reads s1, s2;
    state last_tag: text = "init";
    resource m: MidRes = load_mid(MidReq { theme: s1.theme, count: s1.count }) when s1.theme == "dark" ready on_mid;
    action on_mid(res: MidRes) {
      set last_tag = res.tag;
    }
    action publish_s2() {
      invoke set_s2_tag("cascaded");
      invoke set_s2_ver(7);
    }
    view in mid_slot {
      <div class="mid">{s1.theme}:{s1.count}</div>
    }
  }

  actor leaf {
    reads s2;
    derive bad_half: bool = s2.tag == "cascaded" && s2.ver == 0;
    view in leaf_slot {
      <div class="leaf">
        <span class="leaf-tag">{s2.tag}</span>
        <span class="leaf-ver">{s2.ver}</span>
        {#if bad_half}<span class="leaf-bad">PARTIAL_CASCADE</span>{/if}
      </div>
    }
  }
}
"#;
    const A1_CASCADE_POLICY: &str = r#"{
  "schema_version": 3,
  "data": {
    "s1": { "fields": { "theme": "text", "count": "number" } },
    "s2": { "fields": { "tag": "text", "ver": "number" } }
  },
  "capabilities": {
    "set_s1_theme": { "store": "s1", "field": "theme" },
    "set_s1_count": { "store": "s1", "field": "count" },
    "set_s2_tag": { "store": "s2", "field": "tag" },
    "set_s2_ver": { "store": "s2", "field": "ver" }
  },
  "records": {
    "Empty": {},
    "BootRes": { "theme": "text", "count": "number" },
    "MidReq": { "theme": "text", "count": "number" },
    "MidRes": { "tag": "text", "ver": "number" }
  },
  "providers": {
    "boot_api": { "transport": "json", "path": "/api/boot" },
    "mid_api": { "transport": "json", "path": "/api/mid" }
  },
  "operations": {
    "load_boot": { "kind": "query", "input": { "record": "Empty" }, "output": { "record": "BootRes" }, "binding": "boot_api" },
    "load_mid": { "kind": "query", "input": { "record": "MidReq" }, "output": { "record": "MidRes" }, "binding": "mid_api" }
  },
  "actors": {
    "writer": { "reads": ["s1"], "uses": ["load_boot", "set_s1_theme", "set_s1_count"] },
    "mid": { "reads": ["s1", "s2"], "uses": ["load_mid", "set_s2_tag", "set_s2_ver"] },
    "leaf": { "reads": ["s2"], "uses": [] }
  }
}"#;
    let mut c_base =
        compile_option_b_ssr_bundle(A1_CASCADE_SOURCE, A1_CASCADE_POLICY, "a1-cascade");
    patch_actor_action_body(
        &mut c_base,
        0,
        "on_boot",
        vec![
            Stmt::Invoke {
                capability: "set_s1_theme".to_owned(),
                store: "s1".to_owned(),
                field: "theme".to_owned(),
                argument: Expr::Field {
                    base: Box::new(Expr::SrcResource {
                        name: "boot".to_owned(),
                        member: "data".to_owned(),
                    }),
                    name: "theme".to_owned(),
                },
            },
            Stmt::Invoke {
                capability: "set_s1_count".to_owned(),
                store: "s1".to_owned(),
                field: "count".to_owned(),
                argument: Expr::Field {
                    base: Box::new(Expr::SrcResource {
                        name: "boot".to_owned(),
                        member: "data".to_owned(),
                    }),
                    name: "count".to_owned(),
                },
            },
        ],
    );
    patch_actor_action_body(
        &mut c_base,
        1,
        "on_mid",
        vec![
            Stmt::Invoke {
                capability: "set_s2_tag".to_owned(),
                store: "s2".to_owned(),
                field: "tag".to_owned(),
                argument: Expr::Field {
                    base: Box::new(Expr::SrcResource {
                        name: "m".to_owned(),
                        member: "data".to_owned(),
                    }),
                    name: "tag".to_owned(),
                },
            },
            Stmt::Invoke {
                capability: "set_s2_ver".to_owned(),
                store: "s2".to_owned(),
                field: "ver".to_owned(),
                argument: Expr::Field {
                    base: Box::new(Expr::SrcResource {
                        name: "m".to_owned(),
                        member: "data".to_owned(),
                    }),
                    name: "ver".to_owned(),
                },
            },
        ],
    );
    let c_transport = Arc::new(ClosureSsrTransport::new(|req: &SsrQueryRequest| match req
        .path
        .as_str()
    {
        "/api/boot" => SsrQueryOutcome::OkJson(r#"{"theme":"dark","count":1}"#.to_owned()),
        "/api/mid" => SsrQueryOutcome::OkJson(r#"{"tag":"cascaded","ver":7}"#.to_owned()),
        other => SsrQueryOutcome::Error {
            code: "not_found".to_owned(),
            message: other.to_owned(),
        },
    }));

    // Note: writer -> mid happens on drain 1 (load_boot completion), mid -> leaf happens on drain 2
    // (load_mid completion). With `max_relay_passes = 2`, drain 1 consumes 2/2 and drain 2 resets
    // per-drain passes and consumes 2/2 (succeeding!). With `max_relay_passes = 1`, drain 1 rejects
    // writer's 2-write tx; to test a single-drain nested cascade (writer emits 2 writes -> mid
    // synchronously cascades 2 writes via an immediate synchronous ready or same-drain trigger),
    // verify BOTH `max_relay_passes = 2` (succeeds across 2 drains with monotonic seq 1..=4) AND
    // `max_relay_passes = 1` (fails closed at drain 1 with zero partial cascade)!
    {
        let mut ok_bundle = c_base.clone();
        set_bundle_max_relay_passes(&mut ok_bundle, 2);
        let mut a = InProcessActorEngine::new();
        let mut b = InProcessBrokerEngine::new();
        let mut out = Vec::new();
        stream_page(
            &ok_bundle,
            &SsrRequest::new("/", "")
                .with_dom_prefix("wm-a1-cascade-ok")
                .with_deadline_ms(3_000),
            &mut a,
            &mut b,
            Arc::clone(&c_transport),
            &mut out,
        )
        .expect("cascade ok");
        let html = String::from_utf8(out).unwrap();
        assert!(!html.contains("PARTIAL_CASCADE"));
        assert!(html.contains("<span class=\"leaf-tag\">cascaded</span>"));
        assert!(html.contains("<span class=\"leaf-ver\">7</span>"));
        let replays = extract_per_actor_replays(&html);
        assert_eq!(
            replays["a2"]["store_revisions"],
            json!({ "s2.tag": 3, "s2.ver": 4 }),
            "monotonic relay_seq must continue 1,2 -> 3,4 across nested cascade drains"
        );
    }
    {
        let mut cap_bundle = c_base;
        set_bundle_max_relay_passes(&mut cap_bundle, 1);
        let mut a = InProcessActorEngine::new();
        let mut b = InProcessBrokerEngine::new();
        let mut out = Vec::new();
        stream_page(
            &cap_bundle,
            &SsrRequest::new("/", "")
                .with_dom_prefix("wm-a1-cascade-cap")
                .with_deadline_ms(3_000),
            &mut a,
            &mut b,
            c_transport,
            &mut out,
        )
        .expect("cascade cap");
        let html = String::from_utf8(out).unwrap();
        assert!(!html.contains("PARTIAL_CASCADE"));
        assert!(!html.contains("cascaded"));
        let replays = extract_per_actor_replays(&html);
        assert!(replays["a1"]["entries"].as_array().unwrap().is_empty());
        assert!(replays["a2"]["entries"].as_array().unwrap().is_empty());
    }
}

#[test]
fn wave2_a2_unified_per_actor_replay_step_boundaries_and_exact_bytes_sync_and_async() {
    // Build a 2-actor Option B bundle where:
    // - Actor 1 (`reader`) issues 1 external query `load_snap` on mount (1 response step) and reads `shared.n`.
    // - Actor 0 (`writer`) drives chained query waves (`load_wave(step: w)`) across multiple drains,
    //   where each wave's `ready` action emits a controlled batch of `RelayStoreWrite`s into `shared.n`
    //   (and `shared.tag` for atomic multi-field batches).
    const A2_SOURCE: &str = r#"
app "Wave2 A2 Replay Step Boundaries" {
  layout workspace {
    <main class="a2-shell">
      <section><actor-slot name="reader_slot" /></section>
    </main>
  }

  record Empty {}
  record WaveReq { wave: number; }
  record WaveRes { next: number; }
  record SnapRes { label: text; }

  data shared {
    n: number = 0;
    tag: text = "init";
  }

  capability set_n writes shared.n;
  capability set_tag writes shared.tag;
  capability load_wave query(WaveReq) -> WaveRes;
  capability load_snap query(Empty) -> SnapRes;

  headless actor writer {
    uses load_wave, set_n, set_tag;
    reads shared;
    state wave: number = 0;
    state last_next: number = 0;
    resource w: WaveRes = load_wave(WaveReq { wave: wave }) ready on_wave;
    action on_wave(res: WaveRes) {
      set last_next = res.next;
    }
    action publish_wave() {
      invoke set_n(1);
      invoke set_tag("done");
    }
  }

  actor reader {
    uses load_snap;
    reads shared;
    resource snap: SnapRes = load_snap(Empty {});
    view in reader_slot {
      <div class="a2-reader">
        <span class="r-n">{shared.n}</span>
        <span class="r-tag">{shared.tag}</span>
        <span class="r-snap">{#if has_value(snap.data)}{value_or(snap.data, SnapRes { label: "none" }).label}{:else}loading{/if}</span>
      </div>
    }
  }
}
"#;
    const A2_POLICY: &str = r#"{
  "schema_version": 3,
  "data": { "shared": { "fields": { "n": "number", "tag": "text" } } },
  "capabilities": {
    "set_n": { "store": "shared", "field": "n" },
    "set_tag": { "store": "shared", "field": "tag" }
  },
  "records": {
    "Empty": {},
    "WaveReq": { "wave": "number" },
    "WaveRes": { "next": "number" },
    "SnapRes": { "label": "text" }
  },
  "providers": {
    "wave_api": { "transport": "json", "path": "/api/wave" },
    "snap_api": { "transport": "json", "path": "/api/snap" }
  },
  "operations": {
    "load_wave": { "kind": "query", "input": { "record": "WaveReq" }, "output": { "record": "WaveRes" }, "binding": "wave_api" },
    "load_snap": { "kind": "query", "input": { "record": "Empty" }, "output": { "record": "SnapRes" }, "binding": "snap_api" }
  },
  "actors": {
    "writer": { "reads": ["shared"], "uses": ["load_wave", "set_n", "set_tag"] },
    "reader": { "reads": ["shared"], "uses": ["load_snap"] }
  }
}"#;

    let base_bundle = compile_option_b_ssr_bundle(A2_SOURCE, A2_POLICY, "a2");

    // Helper: construct a writer WIR program that executes `full_waves` waves of `batch_size` writes
    // followed by one final wave of `tail_writes` writes (`1` external response on reader + store updates).
    let make_a2_bundle = |full_waves: usize, batch_size: usize, tail_writes: usize| -> SsrBundle {
        let mut bundle = base_bundle.clone();
        set_bundle_max_relay_passes(&mut bundle, batch_size.max(tail_writes).max(4));

        let mut bulk_stmts: Vec<Stmt> = Vec::with_capacity(batch_size + 1);
        for i in 1..=batch_size {
            bulk_stmts.push(Stmt::Invoke {
                capability: "set_n".to_owned(),
                store: "shared".to_owned(),
                field: "n".to_owned(),
                argument: Expr::Binary {
                    op: actor_wasm_runtime::ir_bin::BinaryOp::Add,
                    lhs: Box::new(Expr::SrcData {
                        store: "shared".to_owned(),
                        field: "n".to_owned(),
                    }),
                    rhs: Box::new(Expr::Literal(actor_wasm_runtime::value::Value::Num(1.0))),
                },
            });
            let _ = i;
        }
        bulk_stmts.push(Stmt::Set {
            scope: None,
            path: vec!["wave".to_owned()],
            value: Expr::Binary {
                op: actor_wasm_runtime::ir_bin::BinaryOp::Add,
                lhs: Box::new(Expr::SrcState {
                    scope: None,
                    index: 0,
                    name: "wave".to_owned(),
                }),
                rhs: Box::new(Expr::Literal(actor_wasm_runtime::value::Value::Num(1.0))),
            },
        });

        let mut tail_stmts: Vec<Stmt> = Vec::with_capacity(tail_writes + 1);
        for i in 0..tail_writes {
            if i == tail_writes - 1 && tail_writes == 2 {
                tail_stmts.push(Stmt::Invoke {
                    capability: "set_tag".to_owned(),
                    store: "shared".to_owned(),
                    field: "tag".to_owned(),
                    argument: Expr::Literal(actor_wasm_runtime::value::Value::Text(
                        "tail-overflow".to_owned(),
                    )),
                });
            } else {
                tail_stmts.push(Stmt::Invoke {
                    capability: "set_n".to_owned(),
                    store: "shared".to_owned(),
                    field: "n".to_owned(),
                    argument: Expr::Binary {
                        op: actor_wasm_runtime::ir_bin::BinaryOp::Add,
                        lhs: Box::new(Expr::SrcData {
                            store: "shared".to_owned(),
                            field: "n".to_owned(),
                        }),
                        rhs: Box::new(Expr::Literal(actor_wasm_runtime::value::Value::Num(1.0))),
                    },
                });
            }
        }
        tail_stmts.push(Stmt::Set {
            scope: None,
            path: vec!["wave".to_owned()],
            value: Expr::Literal(actor_wasm_runtime::value::Value::Num(
                (full_waves + 1) as f64,
            )),
        });

        let action_body = if tail_writes > 0 {
            vec![Stmt::If {
                cond: Expr::Binary {
                    op: actor_wasm_runtime::ir_bin::BinaryOp::Lt,
                    lhs: Box::new(Expr::SrcState {
                        scope: None,
                        index: 0,
                        name: "wave".to_owned(),
                    }),
                    rhs: Box::new(Expr::Literal(actor_wasm_runtime::value::Value::Num(
                        full_waves as f64,
                    ))),
                },
                yes: bulk_stmts,
                no: tail_stmts,
            }]
        } else {
            bulk_stmts
        };

        let stop_wave = if tail_writes > 0 {
            full_waves + 1
        } else {
            full_waves
        };

        let writer_prog = Program {
            operations: vec![OperationSpec {
                name: "load_wave".to_owned(),
                kind: OP_QUERY,
                invalidates: vec![],
                output_type: None,
                item_type: None,
            }],
            data_stores: vec![DataStore {
                name: "shared".to_owned(),
                fields: vec![
                    ("n".to_owned(), actor_wasm_runtime::value::Value::Num(0.0)),
                    (
                        "tag".to_owned(),
                        actor_wasm_runtime::value::Value::Text("init".to_owned()),
                    ),
                ],
            }],
            capabilities: vec![
                ("set_n".to_owned(), "shared".to_owned(), "n".to_owned()),
                ("set_tag".to_owned(), "shared".to_owned(), "tag".to_owned()),
            ],
            actors: vec![Actor {
                name: "writer".to_owned(),
                reads: vec!["shared".to_owned()],
                uses: vec![
                    "load_wave".to_owned(),
                    "set_n".to_owned(),
                    "set_tag".to_owned(),
                ],
                state: vec![(
                    "wave".to_owned(),
                    actor_wasm_runtime::value::Value::Num(0.0),
                )],
                scope_fields: vec![],
                derived: vec![],
                resources: vec![Resource {
                    name: "w".to_owned(),
                    operation: "load_wave".to_owned(),
                    op_kind: OP_QUERY,
                    query: None,
                    argument: Expr::Record(vec![(
                        "wave".to_owned(),
                        Expr::SrcState {
                            scope: None,
                            index: 0,
                            name: "wave".to_owned(),
                        },
                    )]),
                    when: Some(Expr::Binary {
                        op: actor_wasm_runtime::ir_bin::BinaryOp::Lt,
                        lhs: Box::new(Expr::SrcState {
                            scope: None,
                            index: 0,
                            name: "wave".to_owned(),
                        }),
                        rhs: Box::new(Expr::Literal(actor_wasm_runtime::value::Value::Num(
                            stop_wave as f64,
                        ))),
                    }),
                    watch: None,
                    ready: Some("on_wave".to_owned()),
                    family: None,
                    cursor: None,
                    cache: None,
                    data_parents: vec![],
                }],
                resource_order: vec!["w".to_owned()],
                interactions: vec![],
                actions: vec![Action {
                    name: "on_wave".to_owned(),
                    scope: None,
                    concurrency: CONC_DROP,
                    lifetime: LIFE_ACTOR,
                    params: vec![],
                    body: action_body,
                }],
                view: vec![],
                headless: true,
                surfaces: vec![],
            }],
            ..Program::default()
        };
        patch_actor_wir_in_bundle(&mut bundle, 0, &writer_prog);
        bundle
    };

    let transport = Arc::new(ClosureSsrTransport::new(|req: &SsrQueryRequest| match req
        .path
        .as_str()
    {
        "/api/wave" => SsrQueryOutcome::OkJson(r#"{"next":1}"#.to_owned()),
        "/api/snap" => SsrQueryOutcome::OkJson(r#"{"label":"snap-ok"}"#.to_owned()),
        other => SsrQueryOutcome::Error {
            code: "not_found".to_owned(),
            message: other.to_owned(),
        },
    }));

    // Case 1: Exact `1,023` per-actor steps on reader (`1` query response + `31 * 32 + 30 = 1,022` store updates).
    // Case 2: Exact `1,024` per-actor steps on reader (`1` query response + `31 * 32 + 31 = 1,023` store updates).
    // Case 3: Exact `1,025` crossing via 1-write tail (`1 + 31 * 32 + 32` -> 32-write tail batch crosses `1,024`
    //         and rejects BEFORE committing to reader!).
    // Case 4: Exact `1,023 + 2 = 1,025` atomic 2-write batch crossing remaining 1-step allowance:
    //         `1` query response + `31 * 32 + 30` (= `1,023`), followed by a `2`-write batch (`set_n` + `set_tag`).
    //         Wait: `1 + 1022 = 1023` using `full_waves=31, batch_size=33` -> `31 * 33 = 1,023`? Wait:
    //         `31 * 32 = 992`; `32 * 32 = 1,024`! Look how clean `14 * 73 = 1,022` is!
    //         With `full_waves = 14, batch_size = 73`: `14 * 73 = 1,022` store updates + `1` snap response = `1,023`!
    //         Then:
    //         - `tail_writes = 0` -> exact `1,023` steps!
    //         - `tail_writes = 1` -> exact `1,024` steps (`== MAX_ACTOR_REPLAY_STEPS`)!
    //         - `tail_writes = 2` -> `1,023 + 2 = 1,025 > 1,024` (atomic 2-write batch rejected cleanly BEFORE delivery!).
    assert_eq!(MAX_ACTOR_REPLAY_STEPS, 1024);

    for (label, tail_writes, expected_reader_steps, expected_n, expect_tail_tag) in [
        ("exact_1023", 0usize, 1023usize, 1022usize, false),
        ("exact_1024", 1usize, 1024usize, 1023usize, false),
        (
            "batch_cross_1023_plus_2",
            2usize,
            1023usize,
            1022usize,
            false,
        ),
    ] {
        let bundle = make_a2_bundle(14, 73, tail_writes);

        // Sync SSR
        let mut actor = InProcessActorEngine::new();
        let mut broker = InProcessBrokerEngine::new();
        let mut sync_out = Vec::new();
        stream_page(
            &bundle,
            &SsrRequest::new("/", "")
                .with_dom_prefix(format!("wm-a2-sync-{label}"))
                .with_deadline_ms(5_000),
            &mut actor,
            &mut broker,
            Arc::clone(&transport),
            &mut sync_out,
        )
        .expect("a2 sync");
        let sync_html = String::from_utf8(sync_out).unwrap();

        // Async SSR
        let mut async_out = VecAsyncOutput::new();
        block_on_std(stream_page_async(
            &bundle,
            &AsyncSsrRequest::new("/", "")
                .with_dom_prefix(format!("wm-a2-async-{label}"))
                .with_deadline_ms(5_000),
            Arc::new(SyncTransportAdapter::new(
                Arc::clone(&transport) as Arc<dyn SsrTransport>
            )),
            &mut async_out,
        ))
        .expect("a2 async");
        let async_html = async_out.into_string().unwrap();

        for (mode, html) in [("sync", &sync_html), ("async", &async_html)] {
            let replays = extract_per_actor_replays(html);
            let r1_entries = replays["a1"]["entries"].as_array().unwrap();
            assert_eq!(
                r1_entries.len(),
                expected_reader_steps,
                "{mode} {label}: reader replay steps must equal {expected_reader_steps}"
            );
            assert!(
                r1_entries.len() <= MAX_ACTOR_REPLAY_STEPS,
                "{mode} {label}: reader replay steps must never exceed MAX_ACTOR_REPLAY_STEPS"
            );
            // Verify mixed history contains BOTH the external `load_snap` response AND store_updates.
            let resp_count = r1_entries.iter().filter(|e| e["kind"] == "ok").count();
            let store_count = r1_entries
                .iter()
                .filter(|e| e["kind"] == "store_update")
                .count();
            assert_eq!(
                resp_count, 1,
                "{mode} {label}: must include 1 external response"
            );
            assert_eq!(
                store_count,
                expected_reader_steps - 1,
                "{mode} {label}: must include exact store updates"
            );
            assert!(
                html.contains(&format!("<span class=\"r-n\">{expected_n}</span>")),
                "{mode} {label}: reader HTML must match last admitted step n={expected_n}"
            );
            assert_eq!(
                html.contains("tail-overflow"),
                expect_tail_tag,
                "{mode} {label}: rejected atomic batch must NEVER commit partial fields"
            );
            // Writer Actor 0 completed all its own waves cleanly even when Reader Actor 1 retired.
            let expected_writer_waves = if tail_writes > 0 { 15 } else { 14 };
            assert_eq!(
                replays["a0"]["entries"].as_array().unwrap().len(),
                expected_writer_waves,
                "{mode} {label}: writer Actor 0 must stay live"
            );
        }
    }

    // Exact serialized `max_ssr_replay_bytes` boundary test (including envelope framing + revisions):
    let small_bundle = make_a2_bundle(2, 2, 0);
    let mut a_ref = InProcessActorEngine::new();
    let mut b_ref = InProcessBrokerEngine::new();
    let mut ref_out = Vec::new();
    stream_page(
        &small_bundle,
        &SsrRequest::new("/", "")
            .with_dom_prefix("wm-a2-exact-bytes")
            .with_deadline_ms(3_000),
        &mut a_ref,
        &mut b_ref,
        Arc::clone(&transport),
        &mut ref_out,
    )
    .expect("exact bytes ref run");
    let ref_html = String::from_utf8(ref_out).unwrap();
    let exact_bytes = total_per_actor_replay_script_bytes(&ref_html);
    assert!(exact_bytes > 400);

    // At `max_ssr_replay_bytes == exact_bytes`, EVERY entry fits in BOTH sync and async!
    let mut a_ok = InProcessActorEngine::new();
    let mut b_ok = InProcessBrokerEngine::new();
    let mut ok_out = Vec::new();
    stream_page(
        &small_bundle,
        &SsrRequest::new("/", "")
            .with_dom_prefix("wm-a2-exact-bytes")
            .with_deadline_ms(3_000)
            .with_resource_admission(
                SsrResourceAdmission::new().with_max_ssr_replay_bytes(exact_bytes),
            ),
        &mut a_ok,
        &mut b_ok,
        Arc::clone(&transport),
        &mut ok_out,
    )
    .expect("exact_bytes sync");
    let ok_html = String::from_utf8(ok_out).unwrap();
    assert_eq!(total_per_actor_replay_script_bytes(&ok_html), exact_bytes);
    assert_eq!(
        extract_per_actor_replays(&ok_html)["a1"]["entries"]
            .as_array()
            .unwrap()
            .len(),
        5
    );

    let mut async_ok_out = VecAsyncOutput::new();
    block_on_std(stream_page_async(
        &small_bundle,
        &AsyncSsrRequest::new("/", "")
            .with_dom_prefix("wm-a2-exact-bytes")
            .with_deadline_ms(3_000)
            .with_resource_admission(
                SsrResourceAdmission::new().with_max_ssr_replay_bytes(exact_bytes),
            ),
        Arc::new(SyncTransportAdapter::new(
            Arc::clone(&transport) as Arc<dyn SsrTransport>
        )),
        &mut async_ok_out,
    ))
    .expect("exact_bytes async");
    let async_ok_html = async_ok_out.into_string().unwrap();
    assert_eq!(
        total_per_actor_replay_script_bytes(&async_ok_html),
        exact_bytes
    );

    // At `max_ssr_replay_bytes == exact_bytes - 1`, emitted replay scripts MUST stay `<= exact_bytes - 1`!
    let tight_limit = exact_bytes - 1;
    let mut a_tight = InProcessActorEngine::new();
    let mut b_tight = InProcessBrokerEngine::new();
    let mut tight_out = Vec::new();
    stream_page(
        &small_bundle,
        &SsrRequest::new("/", "")
            .with_dom_prefix("wm-a2-exact-bytes")
            .with_deadline_ms(3_000)
            .with_resource_admission(
                SsrResourceAdmission::new().with_max_ssr_replay_bytes(tight_limit),
            ),
        &mut a_tight,
        &mut b_tight,
        Arc::clone(&transport),
        &mut tight_out,
    )
    .expect("tight sync");
    let tight_html = String::from_utf8(tight_out).unwrap();
    let tight_actual = total_per_actor_replay_script_bytes(&tight_html);
    assert!(
        tight_actual <= tight_limit,
        "sync emitted replay bytes ({tight_actual}) must never exceed exact_bytes - 1 ({tight_limit})"
    );

    let mut async_tight_out = VecAsyncOutput::new();
    block_on_std(stream_page_async(
        &small_bundle,
        &AsyncSsrRequest::new("/", "")
            .with_dom_prefix("wm-a2-exact-bytes")
            .with_deadline_ms(3_000)
            .with_resource_admission(
                SsrResourceAdmission::new().with_max_ssr_replay_bytes(tight_limit),
            ),
        Arc::new(SyncTransportAdapter::new(
            transport as Arc<dyn SsrTransport>,
        )),
        &mut async_tight_out,
    ))
    .expect("tight async");
    let async_tight_html = async_tight_out.into_string().unwrap();
    let async_tight_actual = total_per_actor_replay_script_bytes(&async_tight_html);
    assert!(
        async_tight_actual <= tight_limit,
        "async emitted replay bytes ({async_tight_actual}) must never exceed exact_bytes - 1 ({tight_limit})"
    );
}

#[test]
fn wave2_a4_explicit_tx_id_isolation_await_split_and_repeated_field_writes() {
    // Multi-writer + reader Option B bundle testing:
    // 1. Writer A (`actor 0`): single action with `Stmt::Await` splitting turn 1 (`tx_id = 1`:
    //    repeated writes to `shared.count` = 10 then 20) from continuation resumption turn 2
    //    (`tx_id = 2`: `shared.theme` = "dusk" + `shared.count` = 30).
    // 2. Writer B (`actor 1`): independent actor writing `shared.note` = "from-b" (`tx_id = 1` in
    //    actor 1's own tx namespace!) in the same SSR render — MUST NEVER merge with Writer A's `tx_id = 1`!
    // 3. Reader (`actor 2`): reads `shared` and observes strictly separated atomic transactions
    //    with monotonic `relay_seq` and exact `tx_id` + `relay_batch` metadata.
    const A4_SOURCE: &str = r#"
app "Wave2 A4 Explicit TxId" {
  layout workspace {
    <main class="a4-shell">
      <section><actor-slot name="reader_slot" /></section>
    </main>
  }

  record Empty {}
  record AckRes { ok: bool; }

  data shared {
    theme: text = "light";
    count: number = 0;
    note: text = "none";
  }

  capability set_theme writes shared.theme;
  capability set_count writes shared.count;
  capability set_note writes shared.note;
  capability load_a1 query(Empty) -> AckRes;
  capability load_a2 query(Empty) -> AckRes;
  capability load_b query(Empty) -> AckRes;

  headless actor writer_a {
    uses load_a1, load_a2, set_theme, set_count;
    reads shared;
    state last_ok: bool = false;
    resource r1: AckRes = load_a1(Empty {}) ready run_a;
    action run_a(res: AckRes) {
      set last_ok = res.ok;
    }
    action publish_a() {
      invoke set_theme("dusk");
      invoke set_count(10);
    }
  }

  headless actor writer_b {
    uses load_b, set_note;
    reads shared;
    state last_ok: bool = false;
    resource rb: AckRes = load_b(Empty {}) ready run_b;
    action run_b(res: AckRes) {
      set last_ok = res.ok;
    }
    action publish_b() {
      invoke set_note("from-b");
    }
  }

  actor reader {
    reads shared;
    derive saw_ten: bool = shared.count == 10;
    view in reader_slot {
      <div class="a4-reader">
        <span class="a4-theme">{shared.theme}</span>
        <span class="a4-count">{shared.count}</span>
        <span class="a4-note">{shared.note}</span>
        {#if saw_ten}<span class="a4-bad-ten">SAW_INTERMEDIATE_TEN</span>{/if}
      </div>
    }
  }
}
"#;
    const A4_POLICY: &str = r#"{
  "schema_version": 3,
  "data": { "shared": { "fields": { "theme": "text", "count": "number", "note": "text" } } },
  "capabilities": {
    "set_theme": { "store": "shared", "field": "theme" },
    "set_count": { "store": "shared", "field": "count" },
    "set_note": { "store": "shared", "field": "note" }
  },
  "records": { "Empty": {}, "AckRes": { "ok": "bool" } },
  "providers": {
    "a1_api": { "transport": "json", "path": "/api/a1" },
    "a2_api": { "transport": "json", "path": "/api/a2" },
    "b_api": { "transport": "json", "path": "/api/b" }
  },
  "operations": {
    "load_a1": { "kind": "query", "input": { "record": "Empty" }, "output": { "record": "AckRes" }, "binding": "a1_api" },
    "load_a2": { "kind": "query", "input": { "record": "Empty" }, "output": { "record": "AckRes" }, "binding": "a2_api" },
    "load_b": { "kind": "query", "input": { "record": "Empty" }, "output": { "record": "AckRes" }, "binding": "b_api" }
  },
  "actors": {
    "writer_a": { "reads": ["shared"], "uses": ["load_a1", "load_a2", "set_theme", "set_count"] },
    "writer_b": { "reads": ["shared"], "uses": ["load_b", "set_note"] },
    "reader": { "reads": ["shared"], "uses": [] }
  }
}"#;

    let mut bundle = compile_option_b_ssr_bundle(A4_SOURCE, A4_POLICY, "a4");

    // Patch Writer A (`actor-0.wir`) so `run_a` performs:
    //   tx 1: repeated write `set_count(10)` then `set_count(20)`
    //   await load_a2(Empty {})
    //   tx 2 (continuation resumption): `set_theme("dusk")` then `set_count(30)`
    let writer_a_prog = Program {
        operations: vec![
            OperationSpec {
                name: "load_a1".to_owned(),
                kind: OP_QUERY,
                invalidates: vec![],
                output_type: None,
                item_type: None,
            },
            OperationSpec {
                name: "load_a2".to_owned(),
                kind: OP_QUERY,
                invalidates: vec![],
                output_type: None,
                item_type: None,
            },
        ],
        data_stores: vec![DataStore {
            name: "shared".to_owned(),
            fields: vec![
                (
                    "theme".to_owned(),
                    actor_wasm_runtime::value::Value::Text("light".to_owned()),
                ),
                (
                    "count".to_owned(),
                    actor_wasm_runtime::value::Value::Num(0.0),
                ),
                (
                    "note".to_owned(),
                    actor_wasm_runtime::value::Value::Text("none".to_owned()),
                ),
            ],
        }],
        capabilities: vec![
            (
                "set_theme".to_owned(),
                "shared".to_owned(),
                "theme".to_owned(),
            ),
            (
                "set_count".to_owned(),
                "shared".to_owned(),
                "count".to_owned(),
            ),
        ],
        actors: vec![Actor {
            name: "writer_a".to_owned(),
            reads: vec!["shared".to_owned()],
            uses: vec![
                "load_a1".to_owned(),
                "load_a2".to_owned(),
                "set_theme".to_owned(),
                "set_count".to_owned(),
            ],
            state: vec![],
            scope_fields: vec![],
            derived: vec![],
            resources: vec![Resource {
                name: "r1".to_owned(),
                operation: "load_a1".to_owned(),
                op_kind: OP_QUERY,
                query: None,
                argument: Expr::Record(vec![]),
                when: None,
                watch: None,
                ready: Some("run_a".to_owned()),
                family: None,
                cursor: None,
                cache: None,
                data_parents: vec![],
            }],
            resource_order: vec!["r1".to_owned()],
            interactions: vec![],
            actions: vec![Action {
                name: "run_a".to_owned(),
                scope: None,
                concurrency: CONC_DROP,
                lifetime: LIFE_ACTOR,
                params: vec![],
                body: vec![
                    // Turn 1 (`tx_id = 1`): repeated writes to same field `shared.count`.
                    Stmt::Invoke {
                        capability: "set_count".to_owned(),
                        store: "shared".to_owned(),
                        field: "count".to_owned(),
                        argument: Expr::Literal(actor_wasm_runtime::value::Value::Num(10.0)),
                    },
                    Stmt::Invoke {
                        capability: "set_count".to_owned(),
                        store: "shared".to_owned(),
                        field: "count".to_owned(),
                        argument: Expr::Literal(actor_wasm_runtime::value::Value::Num(20.0)),
                    },
                    // Await split!
                    Stmt::Await {
                        settled: false,
                        effect: OP_QUERY,
                        name: None,
                        operation: "load_a2".to_owned(),
                        argument: Expr::Record(vec![]),
                    },
                    // Turn 2 (`tx_id = 2` on continuation resumption):
                    Stmt::Invoke {
                        capability: "set_theme".to_owned(),
                        store: "shared".to_owned(),
                        field: "theme".to_owned(),
                        argument: Expr::Literal(actor_wasm_runtime::value::Value::Text(
                            "dusk".to_owned(),
                        )),
                    },
                    Stmt::Invoke {
                        capability: "set_count".to_owned(),
                        store: "shared".to_owned(),
                        field: "count".to_owned(),
                        argument: Expr::Literal(actor_wasm_runtime::value::Value::Num(30.0)),
                    },
                ],
            }],
            view: vec![],
            headless: true,
            surfaces: vec![],
        }],
        ..Program::default()
    };
    patch_actor_wir_in_bundle(&mut bundle, 0, &writer_a_prog);
    patch_actor_action_body(
        &mut bundle,
        1,
        "run_b",
        vec![Stmt::Invoke {
            capability: "set_note".to_owned(),
            store: "shared".to_owned(),
            field: "note".to_owned(),
            argument: Expr::Literal(actor_wasm_runtime::value::Value::Text("from-b".to_owned())),
        }],
    );

    let transport = Arc::new(ClosureSsrTransport::new(|_req: &SsrQueryRequest| {
        SsrQueryOutcome::OkJson(r#"{"ok":true}"#.to_owned())
    }));

    let mut actor = InProcessActorEngine::new();
    let mut broker = InProcessBrokerEngine::new();
    let mut sync_out = Vec::new();
    stream_page(
        &bundle,
        &SsrRequest::new("/", "")
            .with_dom_prefix("wm-a4-sync")
            .with_deadline_ms(3_000),
        &mut actor,
        &mut broker,
        Arc::clone(&transport),
        &mut sync_out,
    )
    .expect("a4 sync");
    let sync_html = String::from_utf8(sync_out).unwrap();

    let mut async_out = VecAsyncOutput::new();
    block_on_std(stream_page_async(
        &bundle,
        &AsyncSsrRequest::new("/", "")
            .with_dom_prefix("wm-a4-async")
            .with_deadline_ms(3_000),
        Arc::new(SyncTransportAdapter::new(
            transport as Arc<dyn SsrTransport>,
        )),
        &mut async_out,
    ))
    .expect("a4 async");
    let async_html = async_out.into_string().unwrap();

    for (mode, html) in [("sync", &sync_html), ("async", &async_html)] {
        assert!(
            !html.contains("SAW_INTERMEDIATE_TEN"),
            "{mode}: repeated write (10 -> 20) in single tx must NEVER render intermediate 10"
        );
        assert!(html.contains("<span class=\"a4-theme\">dusk</span>"));
        assert!(html.contains("<span class=\"a4-count\">30</span>"));
        assert!(html.contains("<span class=\"a4-note\">from-b</span>"));

        let replays = extract_per_actor_replays(html);
        let r2 = replays["a2"]["entries"].as_array().unwrap();
        assert_eq!(
            r2.len(),
            5,
            "{mode}: reader must record 2 (writer_a tx1) + 1 (writer_b tx1) + 2 (writer_a tx2) = 5 store updates: {r2:?}"
        );

        // Strictly monotonic relay_seq `1..=5` across all entries.
        let seqs: Vec<u64> = r2
            .iter()
            .map(|e| e["relay_seq"].as_u64().unwrap())
            .collect();
        assert_eq!(seqs, vec![1, 2, 3, 4, 5], "{mode}: relay_seq must be 1..=5");

        // Locate writer_a tx1 (repeated count=10, count=20), writer_a tx2 (theme=dusk, count=30),
        // and writer_b tx1 (note=from-b) — verify ZERO cross-actor or cross-tx merging!
        let a_tx1: Vec<&Value> = r2
            .iter()
            .filter(|e| {
                e["field"] == "count" && (e["value_json"] == "10" || e["value_json"] == "20")
            })
            .collect();
        assert_eq!(a_tx1.len(), 2);
        assert_eq!(a_tx1[0]["tx_id"], 1);
        assert_eq!(a_tx1[1]["tx_id"], 1);
        assert!(a_tx1[0]["relay_batch"].is_u64());
        assert_eq!(a_tx1[0]["relay_batch"], a_tx1[1]["relay_batch"]);

        let a_tx2: Vec<&Value> = r2
            .iter()
            .filter(|e| e["field"] == "theme" || e["value_json"] == "30")
            .collect();
        assert_eq!(a_tx2.len(), 2);
        assert_eq!(a_tx2[0]["tx_id"], 2);
        assert_eq!(a_tx2[1]["tx_id"], 2);
        assert!(a_tx2[0]["relay_batch"].is_u64());
        assert_eq!(a_tx2[0]["relay_batch"], a_tx2[1]["relay_batch"]);
        assert_ne!(
            a_tx1[0]["relay_batch"], a_tx2[0]["relay_batch"],
            "{mode}: await split MUST separate tx_id=1 and tx_id=2 into distinct batches"
        );

        let b_tx1: Vec<&Value> = r2.iter().filter(|e| e["field"] == "note").collect();
        assert_eq!(b_tx1.len(), 1);
        assert_eq!(b_tx1[0]["tx_id"], 1);
        assert!(
            b_tx1[0]["relay_batch"].as_u64().is_some_and(|id| id > 0),
            "{mode}: independent actor writer_b single-write tx_id=1 must carry its own unique positive relay_batch: {:?}",
            b_tx1[0]
        );
        assert_ne!(
            b_tx1[0]["relay_batch"], a_tx1[0]["relay_batch"],
            "{mode}: writer_b tx_id=1 must NEVER share relay_batch with writer_a tx_id=1"
        );
        assert_ne!(
            b_tx1[0]["relay_batch"], a_tx2[0]["relay_batch"],
            "{mode}: writer_b tx_id=1 must NEVER share relay_batch with writer_a tx_id=2"
        );
    }
}

#[test]
fn wave2_b1_fanout_scaling_over_budget_rejection_and_concurrent_requests() {
    fn build_b1_fanout_bundle(reader_count: usize) -> SsrBundle {
        let mut layout_slots = String::new();
        let mut actor_defs = String::new();
        let mut policy_actors = serde_json::Map::new();
        policy_actors.insert(
            "writer".to_owned(),
            json!({ "reads": ["shared"], "uses": ["load_payload", "set_payload"] }),
        );
        for i in 0..reader_count {
            layout_slots.push_str(&format!(
                "      <section><actor-slot name=\"slot_{i}\" /></section>\n"
            ));
            actor_defs.push_str(&format!(
                "  actor reader_{i} {{\n    reads shared;\n    view in slot_{i} {{\n      <div class=\"r-{i}\">{{shared.payload}}</div>\n    }}\n  }}\n"
            ));
            policy_actors.insert(
                format!("reader_{i}"),
                json!({ "reads": ["shared"], "uses": [] }),
            );
        }
        let source = format!(
            r#"
app "Wave2 B1 Fanout {reader_count}" {{
  layout workspace {{
    <main class="b1-shell">
{layout_slots}    </main>
  }}

  record Empty {{}}
  record PayloadRes {{ data: text; }}

  data shared {{
    payload: text = "init";
  }}

  capability set_payload writes shared.payload;
  capability load_payload query(Empty) -> PayloadRes;

  headless actor writer {{
    uses load_payload, set_payload;
    reads shared;
    state last_data: text = "";
    resource p: PayloadRes = load_payload(Empty {{}}) ready on_payload;
    action on_payload(res: PayloadRes) {{
      set last_data = res.data;
    }}
    action publish_payload() {{
      invoke set_payload("x");
    }}
  }}

{actor_defs}}}
"#
        );
        let policy_json = json!({
            "schema_version": 3,
            "data": { "shared": { "fields": { "payload": "text" } } },
            "capabilities": { "set_payload": { "store": "shared", "field": "payload" } },
            "records": { "Empty": {}, "PayloadRes": { "data": "text" } },
            "providers": { "payload_api": { "transport": "json", "path": "/api/payload" } },
            "operations": {
                "load_payload": {
                    "kind": "query",
                    "input": { "record": "Empty" },
                    "output": { "record": "PayloadRes" },
                    "binding": "payload_api"
                }
            },
            "actors": Value::Object(policy_actors),
        })
        .to_string();
        let mut ssr =
            compile_option_b_ssr_bundle(&source, &policy_json, &format!("b1-{reader_count}"));
        patch_actor_action_body(
            &mut ssr,
            0,
            "on_payload",
            vec![Stmt::Invoke {
                capability: "set_payload".to_owned(),
                store: "shared".to_owned(),
                field: "payload".to_owned(),
                argument: Expr::Field {
                    base: Box::new(Expr::SrcResource {
                        name: "p".to_owned(),
                        member: "data".to_owned(),
                    }),
                    name: "data".to_owned(),
                },
            }],
        );
        ssr
    }

    // 1. Scaling measurements across `1`, `8`, `32`, and `64` readers with 64 B, 16 KiB, and 256 KiB payloads!
    for &readers in &[1usize, 8, 32, 64] {
        let mut bundle = build_b1_fanout_bundle(readers);
        // Widen `response_bytes` on `/api/payload` so the 256 KiB payload passes broker route budget.
        for route in &mut bundle.manifest.routes {
            route.response_bytes = 512 * 1024;
        }
        let prepared = PreparedBundle::from_bundle(bundle).expect("b1 PreparedBundle");

        for &payload_bytes in &[64usize, 16 * 1024, 256 * 1024] {
            let payload_str = "P".repeat(payload_bytes);
            let body_json = json!({ "data": payload_str }).to_string();
            let body_for_t = body_json.clone();
            let transport = Arc::new(ClosureSsrTransport::new(move |_req: &SsrQueryRequest| {
                SsrQueryOutcome::OkJson(body_for_t.clone())
            }));

            let t0 = Instant::now();
            let mut sync_actor = InProcessActorEngine::new();
            let mut sync_broker = InProcessBrokerEngine::new();
            let mut sync_out = Vec::new();
            let sync_rep = stream_page_prepared(
                &prepared,
                &SsrRequest::new("/", "")
                    .with_dom_prefix(format!("wm-b1-s-{readers}-{payload_bytes}"))
                    .with_deadline_ms(10_000),
                &mut sync_actor,
                &mut sync_broker,
                Arc::clone(&transport),
                &mut sync_out,
            )
            .expect("b1 sync stream_page_prepared");
            let sync_us = t0.elapsed().as_micros();
            let sync_html = String::from_utf8(sync_out).unwrap();
            assert_eq!(sync_rep.queries_completed, 1);
            assert_eq!(
                sync_rep.replay_entries_emitted,
                1 + readers,
                "readers={readers} payload={payload_bytes}: 1 writer query + {readers} reader store updates"
            );

            let t1 = Instant::now();
            let mut async_out = VecAsyncOutput::new();
            let async_rep = block_on_std(stream_page_prepared_async(
                &prepared,
                &AsyncSsrRequest::new("/", "")
                    .with_dom_prefix(format!("wm-b1-a-{readers}-{payload_bytes}"))
                    .with_deadline_ms(10_000),
                Arc::new(SyncTransportAdapter::new(
                    transport as Arc<dyn SsrTransport>,
                )),
                &mut async_out,
            ))
            .expect("b1 async stream_page_prepared_async");
            let async_us = t1.elapsed().as_micros();
            let async_html = async_out.into_string().unwrap();
            assert_eq!(async_rep.queries_completed, 1);
            assert_eq!(async_rep.replay_entries_emitted, 1 + readers);

            // Spot-check first and last reader's HTML and replay metadata.
            let replays = extract_per_actor_replays(&sync_html);
            let first_r = &replays["a1"]["entries"][0];
            let last_r = &replays[&format!("a{readers}")]["entries"][0];
            assert_eq!(first_r["tx_id"], 1);
            assert_eq!(first_r["relay_seq"], 1);
            assert_eq!(last_r["tx_id"], 1);
            assert_eq!(last_r["relay_seq"], 1);
            assert_eq!(
                total_per_actor_replay_script_bytes(&sync_html),
                total_per_actor_replay_script_bytes(&async_html)
            );
            eprintln!(
                "[B1-MEASURE] readers={readers} payload_bytes={payload_bytes} sync_us={sync_us} async_us={async_us} html_bytes={} replay_bytes={}",
                sync_html.len(),
                total_per_actor_replay_script_bytes(&sync_html)
            );
        }

        // 2. Over-budget early-abort test on 64 readers + 256 KiB payload:
        //    Cap `max_ssr_replay_bytes` at `600 KiB` (fits base framing + writer 256 KiB + 1 reader 256 KiB,
        //    forcing early preflight rejection of the other 63 readers BEFORE allocating replay entries or
        //    encoding wire buffers!).
        if readers == 64 {
            let payload_str = "Q".repeat(256 * 1024);
            let body_json = json!({ "data": payload_str }).to_string();
            let transport = Arc::new(ClosureSsrTransport::new(move |_req: &SsrQueryRequest| {
                SsrQueryOutcome::OkJson(body_json.clone())
            }));
            let budget = 600 * 1024usize;
            let t_cap = Instant::now();
            let mut cap_actor = InProcessActorEngine::new();
            let mut cap_broker = InProcessBrokerEngine::new();
            let mut cap_out = Vec::new();
            let cap_rep = stream_page_prepared(
                &prepared,
                &SsrRequest::new("/", "")
                    .with_dom_prefix("wm-b1-over-budget")
                    .with_deadline_ms(5_000)
                    .with_resource_admission(
                        SsrResourceAdmission::new().with_max_ssr_replay_bytes(budget),
                    ),
                &mut cap_actor,
                &mut cap_broker,
                transport,
                &mut cap_out,
            )
            .expect("b1 over-budget sync");
            let cap_us = t_cap.elapsed().as_micros();
            let cap_html = String::from_utf8(cap_out).unwrap();
            let emitted_replay = total_per_actor_replay_script_bytes(&cap_html);
            assert!(
                emitted_replay <= budget,
                "over-budget emitted replay bytes ({emitted_replay}) MUST stay <= budget ({budget})"
            );
            assert!(
                cap_rep.replay_entries_emitted <= 2,
                "only writer + at most 1 reader fits in 600 KiB for 256 KiB payload; got {}",
                cap_rep.replay_entries_emitted
            );
            eprintln!(
                "[B1-OVER-BUDGET] readers=64 payload_bytes=262144 budget={budget} emitted_replay={emitted_replay} entries={} elapsed_us={cap_us}",
                cap_rep.replay_entries_emitted
            );
        }

        // 3. Concurrent SSR requests isolation on `R = 32` readers!
        if readers == 32 {
            let mut handles = Vec::new();
            for req_id in 0..4usize {
                let prep_c = prepared.clone();
                handles.push(thread::spawn(move || {
                    let marker = format!("concurrent-req-{req_id}-{}", "Z".repeat(4096));
                    let body = json!({ "data": marker }).to_string();
                    let transport = Arc::new(ClosureSsrTransport::new(move |_| {
                        SsrQueryOutcome::OkJson(body.clone())
                    }));
                    let mut actor_c = InProcessActorEngine::new();
                    let mut broker_c = InProcessBrokerEngine::new();
                    let mut out = Vec::new();
                    let rep = stream_page_prepared(
                        &prep_c,
                        &SsrRequest::new("/", "")
                            .with_dom_prefix(format!("wm-b1-conc-{req_id}"))
                            .with_deadline_ms(5_000),
                        &mut actor_c,
                        &mut broker_c,
                        transport,
                        &mut out,
                    )
                    .expect("concurrent stream_page_prepared");
                    let html = String::from_utf8(out).unwrap();
                    assert_eq!(rep.replay_entries_emitted, 33);
                    assert!(html.contains(&format!("concurrent-req-{req_id}-")));
                    for other in 0..4usize {
                        if other != req_id {
                            assert!(
                                !html.contains(&format!("concurrent-req-{other}-")),
                                "cross-request leakage detected between {req_id} and {other}"
                            );
                        }
                    }
                }));
            }
            for h in handles {
                h.join().expect("concurrent SSR thread");
            }
        }
    }
}

#[test]
#[ignore = "requires real Chromium and built actor_wasm_runtime.wasm + fetch_broker_wasm.wasm"]
fn real_chromium_option_b_a2_mixed_response_and_store_update_hydration() {
    let chrome = find_chromium().expect("Chromium/Chrome/Edge executable not found");
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let runtime_dir = locate_wasm_runtime_dir(&repo_root);

    const A2_MIXED_SOURCE: &str = r#"
app "Wave2 A2 Mixed Hydration" {
  layout workspace {
    <main class="a2-hydrate-shell">
      <section class="reader-pane"><actor-slot name="reader_slot" /></section>
    </main>
  }

  record Empty {}
  record BootPayload { theme: text; count: number; }
  record SnapReq { theme: text; count: number; }
  record SnapRes { label: text; }

  data shared {
    theme: text = "light";
    count: number = 0;
  }

  capability set_theme writes shared.theme;
  capability set_count writes shared.count;
  capability load_boot query(Empty) -> BootPayload;
  capability load_snap query(SnapReq) -> SnapRes;

  headless actor writer {
    uses load_boot, set_theme, set_count;
    reads shared;
    state last_theme: text = "light";
    resource boot: BootPayload = load_boot(Empty {}) ready apply_boot;
    action apply_boot(res: BootPayload) {
      set last_theme = res.theme;
    }
    action publish_boot() {
      invoke set_theme("dark");
      invoke set_count(1);
    }
  }

  actor reader {
    uses load_snap;
    reads shared;
    resource snap: SnapRes = load_snap(SnapReq { theme: shared.theme, count: shared.count });
    derive bad_half: bool = shared.theme == "dark" && shared.count == 0;
    view in reader_slot {
      <div class="reader-mixed">
        <span class="rm-theme">{shared.theme}</span>
        <span class="rm-count">{shared.count}</span>
        {#if bad_half}<span class="rm-intermediate">INTERMEDIATE</span>{/if}
        <span class="rm-snap">{#if has_value(snap.data)}{value_or(snap.data, SnapRes { label: "none" }).label}{:else}loading{/if}</span>
      </div>
    }
  }
}
"#;
    const A2_MIXED_POLICY: &str = r#"{
  "schema_version": 3,
  "data": { "shared": { "fields": { "theme": "text", "count": "number" } } },
  "capabilities": {
    "set_theme": { "store": "shared", "field": "theme" },
    "set_count": { "store": "shared", "field": "count" }
  },
  "records": {
    "Empty": {},
    "BootPayload": { "theme": "text", "count": "number" },
    "SnapReq": { "theme": "text", "count": "number" },
    "SnapRes": { "label": "text" }
  },
  "providers": {
    "boot_api": { "transport": "json", "path": "/api/boot" },
    "snap_api": { "transport": "json", "path": "/api/snap" }
  },
  "operations": {
    "load_boot": { "kind": "query", "input": { "record": "Empty" }, "output": { "record": "BootPayload" }, "binding": "boot_api" },
    "load_snap": { "kind": "query", "input": { "record": "SnapReq" }, "output": { "record": "SnapRes" }, "binding": "snap_api" }
  },
  "actors": {
    "writer": { "reads": ["shared"], "uses": ["load_boot", "set_theme", "set_count"] },
    "reader": { "reads": ["shared"], "uses": ["load_snap"] }
  }
}"#;

    let policy = WodgetPolicy::from_json(A2_MIXED_POLICY).expect("a2 mixed policy");
    let wasm_bundle = compile_wasm(
        A2_MIXED_SOURCE,
        &policy,
        Profile::Legacy,
        &WasmEmitOptions {
            enable_ssr: true,
            per_actor_isolation: true,
            runtime_dir: Some(runtime_dir.clone()),
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile a2 mixed bundle");
    let mut ssr_bundle = SsrBundle::from_wasm_bundle(&wasm_bundle).expect("a2 mixed SsrBundle");
    patch_actor_action_body(
        &mut ssr_bundle,
        0,
        "apply_boot",
        vec![
            Stmt::Invoke {
                capability: "set_theme".to_owned(),
                store: "shared".to_owned(),
                field: "theme".to_owned(),
                argument: Expr::Field {
                    base: Box::new(Expr::SrcResource {
                        name: "boot".to_owned(),
                        member: "data".to_owned(),
                    }),
                    name: "theme".to_owned(),
                },
            },
            Stmt::Invoke {
                capability: "set_count".to_owned(),
                store: "shared".to_owned(),
                field: "count".to_owned(),
                argument: Expr::Field {
                    base: Box::new(Expr::SrcResource {
                        name: "boot".to_owned(),
                        member: "data".to_owned(),
                    }),
                    name: "count".to_owned(),
                },
            },
        ],
    );

    struct MixedSsrTransport;
    impl SsrTransport for MixedSsrTransport {
        fn execute_query(&self, req: &SsrQueryRequest) -> SsrQueryOutcome {
            match req.path.as_str() {
                "/api/boot" => {
                    // Delay boot slightly so reader's initial `load_snap(light, 0)` completes FIRST,
                    // producing a genuinely interleaved `[ok, store_update(tx=1), store_update(tx=1), ok]`
                    // mixed replay history!
                    thread::sleep(Duration::from_millis(25));
                    SsrQueryOutcome::OkJson(r#"{"theme":"dark","count":1}"#.to_owned())
                }
                "/api/snap" => {
                    let parsed: Value = req
                        .body
                        .as_deref()
                        .and_then(|b| serde_json::from_slice(b).ok())
                        .unwrap_or_else(|| json!({}));
                    let theme = parsed["theme"].as_str().unwrap_or("?");
                    let count = parsed["count"].as_i64().unwrap_or(-1);
                    SsrQueryOutcome::OkJson(
                        json!({ "label": format!("mixed-{theme}-{count}") }).to_string(),
                    )
                }
                other => SsrQueryOutcome::Error {
                    code: "not_found".to_owned(),
                    message: other.to_owned(),
                },
            }
        }
    }

    struct CountingApi {
        boot_calls: Arc<AtomicUsize>,
        snap_calls: Arc<AtomicUsize>,
    }
    impl HttpApiHandler for CountingApi {
        fn handle(
            &self,
            method: &str,
            path: &str,
            _query: &str,
            _body: &[u8],
        ) -> Option<ApiResponse> {
            match (method, path) {
                ("POST" | "GET", "/api/boot") => {
                    self.boot_calls.fetch_add(1, Ordering::SeqCst);
                    Some(ApiResponse::json_ok(r#"{"theme":"dark","count":1}"#))
                }
                ("POST" | "GET", "/api/snap") => {
                    self.snap_calls.fetch_add(1, Ordering::SeqCst);
                    Some(ApiResponse::json_ok(r#"{"label":"browser-dup"}"#))
                }
                _ => None,
            }
        }
    }

    let boot_calls = Arc::new(AtomicUsize::new(0));
    let snap_calls = Arc::new(AtomicUsize::new(0));
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let server = spawn_ssr_server(
        Arc::new(ssr_bundle),
        listener,
        SsrHttpServerConfig::default()
            .with_transport(Arc::new(MixedSsrTransport))
            .with_api_handler(Arc::new(CountingApi {
                boot_calls: Arc::clone(&boot_calls),
                snap_calls: Arc::clone(&snap_calls),
            })),
    )
    .expect("spawn mixed SSR server");
    let base_url = server.origin();

    let profile_dir = env::temp_dir().join(format!(
        "wodget-wave2-a2-mixed-cdp-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&profile_dir).unwrap();

    let mut child = ProcessCommand::new(&chrome)
        .args([
            "--headless=new",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-networking",
            "--disable-sync",
            "--remote-debugging-port=0",
            "--window-size=1280,860",
            &format!("--user-data-dir={}", profile_dir.display()),
            "about:blank",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn Chromium");

    let active_port_file = profile_dir.join("DevToolsActivePort");
    let ws_url = {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if let Ok(raw) = fs::read_to_string(&active_port_file)
                && let Some(port_line) = raw.lines().next()
                && let Ok(cdp_port) = port_line.trim().parse::<u16>()
                && let Ok(targets) = cdp_list_targets(cdp_port)
                && let Some(u) = targets
                    .as_array()
                    .and_then(|arr| arr.iter().find(|t| t["type"] == "page"))
                    .and_then(|t| t["webSocketDebuggerUrl"].as_str())
            {
                break u.to_owned();
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for Chromium CDP"
            );
            thread::sleep(Duration::from_millis(50));
        }
    };

    let mut cdp = CdpClient::connect(&ws_url).expect("connect CDP");
    cdp.call("Page.enable", json!({})).expect("Page.enable");
    cdp.call("Runtime.enable", json!({}))
        .expect("Runtime.enable");
    cdp.call("Page.navigate", json!({ "url": format!("{base_url}/") }))
        .expect("navigate");

    let res = cdp
        .eval_promise(
            r#"(async () => {
                const deadline = Date.now() + 8000;
                while (Date.now() < deadline) {
                    if (document.documentElement.dataset.ready === 'true') {
                        return {
                            ok: true,
                            theme: document.querySelector('.rm-theme')?.textContent,
                            count: document.querySelector('.rm-count')?.textContent,
                            snap: document.querySelector('.rm-snap')?.textContent,
                            intermediate: document.querySelectorAll('.rm-intermediate').length,
                            stats: window.__WODGET_WASM__ ? window.__WODGET_WASM__.getStats() : null,
                        };
                    }
                    await new Promise(r => setTimeout(r, 30));
                }
                return { ok: false };
            })()"#,
        )
        .expect("evaluate mixed hydration");

    assert_eq!(res["ok"], true, "mixed hydration failed: {res}");
    assert_eq!(res["theme"], "dark");
    assert_eq!(res["count"], "1");
    assert_eq!(res["snap"], "mixed-dark-1");
    assert_eq!(res["intermediate"], 0);
    assert_eq!(res["stats"]["hydrated"], true);
    assert_eq!(res["stats"]["hydrationFallback"], false);
    assert_eq!(boot_calls.load(Ordering::SeqCst), 0);
    assert_eq!(snap_calls.load(Ordering::SeqCst), 0);
    assert!(
        cdp.console_errors.is_empty(),
        "console errors: {:?}",
        cdp.console_errors
    );

    let _ = child.kill();
    let _ = child.wait();
    drop(server);
    let _ = fs::remove_dir_all(&profile_dir);
    let _ = fs::remove_dir_all(&runtime_dir);
}

#[test]
#[ignore = "requires real Chromium and built actor_wasm_runtime.wasm + fetch_broker_wasm.wasm"]
fn real_chromium_option_b_a3_fallback_snapshot_sync_failure_fails_closed() {
    let chrome = find_chromium().expect("Chromium/Chrome/Edge executable not found");
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let runtime_dir = locate_wasm_runtime_dir(&repo_root);

    const A3_SOURCE: &str = r#"
app "Wave2 A3 Fallback Snapshot Failure" {
  layout workspace {
    <main class="a3-shell">
      <section class="writer-pane"><actor-slot name="writer_slot" /></section>
      <section class="reader-pane"><actor-slot name="reader_slot" /></section>
      <section class="bystander-pane"><actor-slot name="bystander_slot" /></section>
    </main>
  }

  record Empty {}
  record BootPayload { theme: text; count: number; }
  record SnapReq { theme: text; count: number; }
  record SnapRes { label: text; }

  data shared {
    theme: text = "light";
    count: number = 0;
  }

  capability set_theme writes shared.theme;
  capability set_count writes shared.count;
  capability load_boot query(Empty) -> BootPayload;
  capability load_snap query(SnapReq) -> SnapRes;

  actor writer {
    uses load_boot, set_theme, set_count;
    reads shared;
    state clicks: number = 0;
    state last_theme: text = "light";
    resource boot: BootPayload = load_boot(Empty {}) ready apply_boot;

    action apply_boot(res: BootPayload) {
      set last_theme = res.theme;
    }

    action bump() {
      set clicks = clicks + 1;
      invoke set_theme("dark");
      invoke set_count(shared.count + 1);
    }

    view in writer_slot {
      <div class="a3-writer">
        <span class="w-theme">{shared.theme}</span>
        <span class="w-clicks">{clicks}</span>
        <button class="writer-btn" on:click={bump()}>Bump</button>
      </div>
    }
  }

  actor reader {
    uses load_snap;
    reads shared;
    resource snap: SnapRes = load_snap(SnapReq { theme: shared.theme, count: shared.count });
    view in reader_slot {
      <div class="a3-reader">
        <span class="r-theme">{shared.theme}</span>
        <span class="r-snap">{#if has_value(snap.data)}{value_or(snap.data, SnapRes { label: "none" }).label}{:else}loading{/if}</span>
      </div>
    }
  }

  actor bystander {
    state ticks: number = 0;
    action tick() {
      set ticks = ticks + 1;
    }
    view in bystander_slot {
      <div class="a3-bystander">
        <span class="b-ticks">{ticks}</span>
        <button class="bystander-btn" on:click={tick()}>Tick</button>
      </div>
    }
  }
}
"#;
    const A3_POLICY: &str = r#"{
  "schema_version": 3,
  "data": { "shared": { "fields": { "theme": "text", "count": "number" } } },
  "capabilities": {
    "set_theme": { "store": "shared", "field": "theme" },
    "set_count": { "store": "shared", "field": "count" }
  },
  "records": {
    "Empty": {},
    "BootPayload": { "theme": "text", "count": "number" },
    "SnapReq": { "theme": "text", "count": "number" },
    "SnapRes": { "label": "text" }
  },
  "providers": {
    "boot_api": { "transport": "json", "path": "/api/boot" },
    "snap_api": { "transport": "json", "path": "/api/snap" }
  },
  "operations": {
    "load_boot": { "kind": "query", "input": { "record": "Empty" }, "output": { "record": "BootPayload" }, "binding": "boot_api" },
    "load_snap": { "kind": "query", "input": { "record": "SnapReq" }, "output": { "record": "SnapRes" }, "binding": "snap_api" }
  },
  "actors": {
    "writer": { "reads": ["shared"], "uses": ["load_boot", "set_theme", "set_count"] },
    "reader": { "reads": ["shared"], "uses": ["load_snap"] },
    "bystander": { "reads": [], "uses": [] }
  }
}"#;

    let policy = WodgetPolicy::from_json(A3_POLICY).expect("a3 policy");
    let wasm_bundle = compile_wasm(
        A3_SOURCE,
        &policy,
        Profile::Legacy,
        &WasmEmitOptions {
            enable_ssr: true,
            per_actor_isolation: true,
            runtime_dir: Some(runtime_dir.clone()),
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile a3 bundle");
    let mut ssr_bundle = SsrBundle::from_wasm_bundle(&wasm_bundle).expect("a3 SsrBundle");
    patch_actor_action_body(
        &mut ssr_bundle,
        0,
        "apply_boot",
        vec![
            Stmt::Invoke {
                capability: "set_theme".to_owned(),
                store: "shared".to_owned(),
                field: "theme".to_owned(),
                argument: Expr::Field {
                    base: Box::new(Expr::SrcResource {
                        name: "boot".to_owned(),
                        member: "data".to_owned(),
                    }),
                    name: "theme".to_owned(),
                },
            },
            Stmt::Invoke {
                capability: "set_count".to_owned(),
                store: "shared".to_owned(),
                field: "count".to_owned(),
                argument: Expr::Field {
                    base: Box::new(Expr::SrcResource {
                        name: "boot".to_owned(),
                        member: "data".to_owned(),
                    }),
                    name: "count".to_owned(),
                },
            },
        ],
    );

    struct A3SsrTransport;
    impl SsrTransport for A3SsrTransport {
        fn execute_query(&self, req: &SsrQueryRequest) -> SsrQueryOutcome {
            match req.path.as_str() {
                "/api/boot" => SsrQueryOutcome::OkJson(r#"{"theme":"dark","count":1}"#.to_owned()),
                "/api/snap" => {
                    let parsed: Value = req
                        .body
                        .as_deref()
                        .and_then(|b| serde_json::from_slice(b).ok())
                        .unwrap_or_else(|| json!({}));
                    let theme = parsed["theme"].as_str().unwrap_or("?");
                    let count = parsed["count"].as_i64().unwrap_or(-1);
                    SsrQueryOutcome::OkJson(
                        json!({ "label": format!("ssr-{theme}-{count}") }).to_string(),
                    )
                }
                other => SsrQueryOutcome::Error {
                    code: "not_found".to_owned(),
                    message: other.to_owned(),
                },
            }
        }
    }

    struct A3HttpApi {
        boot_calls: Arc<AtomicUsize>,
        snap_calls: Arc<AtomicUsize>,
    }
    impl HttpApiHandler for A3HttpApi {
        fn handle(
            &self,
            method: &str,
            path: &str,
            _query: &str,
            _body: &[u8],
        ) -> Option<ApiResponse> {
            match (method, path) {
                ("POST" | "GET", "/api/boot") => {
                    self.boot_calls.fetch_add(1, Ordering::SeqCst);
                    Some(ApiResponse::json_ok(r#"{"theme":"dark","count":1}"#))
                }
                ("POST" | "GET", "/api/snap") => {
                    self.snap_calls.fetch_add(1, Ordering::SeqCst);
                    Some(ApiResponse::json_ok(r#"{"label":"stale-fetch-forbidden"}"#))
                }
                _ => None,
            }
        }
    }

    let boot_calls = Arc::new(AtomicUsize::new(0));
    let snap_calls = Arc::new(AtomicUsize::new(0));
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let server = spawn_ssr_server(
        Arc::new(ssr_bundle),
        listener,
        SsrHttpServerConfig::default()
            .with_transport(Arc::new(A3SsrTransport))
            .with_api_handler(Arc::new(A3HttpApi {
                boot_calls: Arc::clone(&boot_calls),
                snap_calls: Arc::clone(&snap_calls),
            })),
    )
    .expect("spawn a3 SSR server");
    let base_url = server.origin();

    let profile_dir = env::temp_dir().join(format!(
        "wodget-wave2-a3-fallback-cdp-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&profile_dir).unwrap();

    let mut child = ProcessCommand::new(&chrome)
        .args([
            "--headless=new",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-networking",
            "--disable-sync",
            "--remote-debugging-port=0",
            "--window-size=1280,860",
            &format!("--user-data-dir={}", profile_dir.display()),
            "about:blank",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn Chromium");

    let active_port_file = profile_dir.join("DevToolsActivePort");
    let ws_url = {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if let Ok(raw) = fs::read_to_string(&active_port_file)
                && let Some(port_line) = raw.lines().next()
                && let Ok(cdp_port) = port_line.trim().parse::<u16>()
                && let Ok(targets) = cdp_list_targets(cdp_port)
                && let Some(u) = targets
                    .as_array()
                    .and_then(|arr| arr.iter().find(|t| t["type"] == "page"))
                    .and_then(|t| t["webSocketDebuggerUrl"].as_str())
            {
                break u.to_owned();
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for Chromium CDP"
            );
            thread::sleep(Duration::from_millis(50));
        }
    };

    let mut cdp = CdpClient::connect(&ws_url).expect("connect CDP");
    cdp.call("Page.enable", json!({})).expect("Page.enable");
    cdp.call("Runtime.enable", json!({}))
        .expect("Runtime.enable");
    // Before `dom-shell.mjs` boots:
    // 1. Corrupt Actor 1 (`reader_slot`) DOM to trigger isolated HydrationMismatchError fallback.
    // 2. Corrupt Actor 1's `shared.theme` snapshot value_json from `"\"dark\""` to `"99999"`
    //    (invalid type for text field `shared.theme`), causing `actor_deliver_store_update_batch`
    //    to fail with `rc < 0` during isolated fallback snapshot synchronization!
    cdp.call(
        "Page.addScriptToEvaluateOnNewDocument",
        json!({
            "source": r#"
                (() => {
                    let domCorrupted = false;
                    let snapCorrupted = false;
                    const tryInject = () => {
                        if (!domCorrupted) {
                            const slot = document.querySelector('[data-wodget-slot="reader_slot"]');
                            if (slot && slot.querySelector('.a3-reader')) {
                                const junk = document.createElement('span');
                                junk.className = 'a3-corrupt';
                                junk.textContent = 'corrupt';
                                slot.appendChild(junk);
                                domCorrupted = true;
                            }
                        }
                        if (!snapCorrupted) {
                            const s = document.querySelector('script[type="application/json"][data-wodget-replay="a1"]');
                            if (s && s.textContent && s.textContent.includes('"theme"')) {
                                try {
                                    const obj = JSON.parse(s.textContent);
                                    for (const e of (obj.entries || [])) {
                                        if (e && e.kind === 'store_update' && e.store === 'shared' && e.field === 'theme') {
                                            e.value_json = '99999';
                                        }
                                    }
                                    s.textContent = JSON.stringify(obj);
                                    snapCorrupted = true;
                                } catch {}
                            }
                        }
                    };
                    const obs = new MutationObserver(() => {
                        tryInject();
                        if (domCorrupted && snapCorrupted) obs.disconnect();
                    });
                    obs.observe(document, { childList: true, subtree: true });
                })();
            "#
        }),
    )
    .expect("install A3 snapshot failure probe");
    cdp.call("Page.navigate", json!({ "url": format!("{base_url}/") }))
        .expect("navigate");

    let res = cdp
        .eval_promise(
            r#"(async () => {
                const deadline = Date.now() + 8000;
                while (Date.now() < deadline) {
                    if (document.documentElement.dataset.ready === 'true') {
                        await new Promise(r => setTimeout(r, 150));
                        const beforeTicks = document.querySelector('.b-ticks')?.textContent;
                        document.querySelector('.bystander-btn')?.click();
                        document.querySelector('.writer-btn')?.click();
                        await new Promise(r => setTimeout(r, 150));
                        return {
                            ok: true,
                            writerTheme: document.querySelector('.w-theme')?.textContent,
                            writerClicks: document.querySelector('.w-clicks')?.textContent,
                            beforeTicks,
                            afterTicks: document.querySelector('.b-ticks')?.textContent,
                            readerHtml: document.querySelector('[data-wodget-slot="reader_slot"]')?.innerHTML ?? '',
                            stats: window.__WODGET_WASM__ ? window.__WODGET_WASM__.getStats() : null,
                        };
                    }
                    await new Promise(r => setTimeout(r, 30));
                }
                return { ok: false };
            })()"#,
        )
        .expect("evaluate A3 fail-closed fallback");

    assert_eq!(res["ok"], true, "A3 page did not settle: {res}");
    assert_eq!(res["stats"]["hydrated"], true);
    assert_eq!(res["stats"]["hydrationFallback"], true);
    assert!(
        res["stats"]["isolatedActorFaults"].as_u64().unwrap_or(0) >= 1,
        "A3 failing snapshot sync MUST retire reader actor via isolateActorFault: {res}"
    );
    assert_eq!(
        snap_calls.load(Ordering::SeqCst),
        0,
        "A3 failed fallback snapshot sync MUST drive ZERO outbound /api/snap requests from stale initial state!"
    );
    assert_eq!(
        boot_calls.load(Ordering::SeqCst),
        0,
        "unaffected writer must stay hydrated with ZERO /api/boot double-fetch"
    );
    assert_eq!(res["writerTheme"], "dark");
    assert_eq!(
        res["writerClicks"], "1",
        "unaffected writer must remain interactive after sibling retirement: {res}"
    );
    assert_eq!(res["beforeTicks"], "0");
    assert_eq!(
        res["afterTicks"], "1",
        "unaffected bystander sibling must remain interactive after reader retirement: {res}"
    );

    let _ = child.kill();
    let _ = child.wait();
    drop(server);
    let _ = fs::remove_dir_all(&profile_dir);
    let _ = fs::remove_dir_all(&runtime_dir);
}

// ============================================================================
// Phase 4.5 — Per-Actor Confinement by Default: SSR Mode/Shape Validation,
// Zero `app.wir` Dependency, Legacy Compatibility, and Default-CLI Chromium E2E
// ============================================================================

#[test]
fn phase45_actor_isolation_mode_shape_validation_and_legacy_compat() {
    let policy = WodgetPolicy::from_json(MULTI_ACTOR_OPTION_B_POLICY).expect("parse policy");

    // 1. Default `WasmEmitOptions` compiles in `per_actor` mode with externally hosted `.wasm`
    //    (no `--runtime-dir`), `app_wir: None`, `runtime.wir: None`, and real catalog SHA-256 pins.
    let default_wasm = compile_wasm(
        MULTI_ACTOR_OPTION_B_SOURCE,
        &policy,
        Profile::Legacy,
        &WasmEmitOptions {
            enable_ssr: true,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile default per_actor bundle without runtime_dir");
    assert_eq!(
        default_wasm.manifest.actor_isolation,
        Some(ActorIsolationMode::PerActor)
    );
    assert!(
        default_wasm.app_wir.is_none(),
        "default per_actor WasmBundle must not carry aggregate app_wir"
    );
    assert!(
        default_wasm.manifest.runtime.wir.is_none(),
        "default per_actor manifest must omit runtime.wir"
    );
    assert_eq!(
        default_wasm
            .manifest
            .runtime
            .actor_modules
            .as_ref()
            .map(Vec::len),
        Some(4)
    );
    assert!(default_wasm.manifest.relays.is_some());

    // Externally hosted `.wasm` runtimes work cleanly in `from_wasm_bundle` and `PreparedBundle`.
    let default_ssr = SsrBundle::from_wasm_bundle(&default_wasm)
        .expect("externally hosted per_actor SsrBundle must load cleanly");
    assert!(default_ssr.wir_bytes.is_none());
    let _ = PreparedBundle::from_bundle(default_ssr.clone())
        .expect("externally hosted per_actor PreparedBundle must succeed");

    // 2. Fail-closed mode/shape mismatch rejections for `actor_isolation: "per_actor"`:
    // 2a. `runtime.wir = Some("./app.wir")` rejected.
    {
        let mut bad = default_ssr.clone();
        bad.manifest.runtime.wir = Some("./app.wir".to_owned());
        let err = PreparedBundle::from_bundle(bad)
            .expect_err("per_actor with runtime.wir=Some must fail closed");
        assert!(
            err.to_string().contains("ACTOR_ISOLATION_MISMATCH"),
            "unexpected error: {err}"
        );
    }
    // 2b. `actor_modules = None` rejected.
    {
        let mut bad = default_ssr.clone();
        bad.manifest.runtime.actor_modules = None;
        let err = PreparedBundle::from_bundle(bad)
            .expect_err("per_actor with actor_modules=None must fail closed");
        assert!(err.to_string().contains("ACTOR_ISOLATION_MISMATCH"));
    }
    // 2c. `actor_modules = Some(vec![])` rejected.
    {
        let mut bad = default_ssr.clone();
        bad.manifest.runtime.actor_modules = Some(Vec::new());
        let err = PreparedBundle::from_bundle(bad)
            .expect_err("per_actor with empty actor_modules must fail closed");
        assert!(err.to_string().contains("ACTOR_ISOLATION_MISMATCH"));
    }
    // 2d. `relays = None` rejected.
    {
        let mut bad = default_ssr.clone();
        bad.manifest.relays = None;
        let err = PreparedBundle::from_bundle(bad)
            .expect_err("per_actor with relays=None must fail closed");
        assert!(err.to_string().contains("ACTOR_ISOLATION_MISMATCH"));
    }
    // 2e. Non-contiguous `actor_idx` ordering rejected.
    {
        let mut bad = default_ssr.clone();
        bad.manifest
            .runtime
            .actor_modules
            .as_mut()
            .unwrap()
            .swap(0, 1);
        let err = PreparedBundle::from_bundle(bad)
            .expect_err("per_actor with out-of-order actor_idx must fail closed");
        assert!(
            err.to_string().contains("contiguous"),
            "unexpected error: {err}"
        );
    }
    // 2f. Missing slice bytes in memory rejected (never falls back to shared).
    {
        let mut bad = default_ssr.clone();
        bad.assets.remove("actor-1.wir");
        let err = PreparedBundle::from_bundle(bad)
            .expect_err("per_actor missing actor-1.wir must fail closed");
        assert!(
            err.to_string().contains("missing per-actor WIR slice"),
            "unexpected error: {err}"
        );
    }
    // 2g. Tampered slice bytes rejected.
    {
        let mut bad = default_ssr.clone();
        bad.assets.get_mut("actor-0.wir").unwrap().bytes.push(0xff);
        let err = PreparedBundle::from_bundle(bad)
            .expect_err("per_actor tampered actor-0.wir must fail closed");
        assert!(
            err.to_string().contains("SHA-256 mismatch"),
            "unexpected error: {err}"
        );
    }
    // 2h. Manually attached aggregate `wir_bytes` rejected in `per_actor`.
    {
        let mut bad = default_ssr.clone();
        bad.wir_bytes = Some(default_ssr.assets["actor-0.wir"].bytes.clone());
        let err = PreparedBundle::from_bundle(bad)
            .expect_err("per_actor with non-None wir_bytes must fail closed");
        assert!(err.to_string().contains("ACTOR_ISOLATION_MISMATCH"));
    }
    // 2i. Missing slice on disk rejected by `SsrBundle::load_from_dir`.
    {
        let tmp_dir = env::temp_dir().join(format!(
            "wodget-p45-missing-slice-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        default_wasm
            .write_to(&tmp_dir)
            .expect("write per_actor dir");
        assert!(
            !tmp_dir.join("app.wir").exists(),
            "per_actor write_to must never write app.wir"
        );
        // Valid on-disk load succeeds without app.wir or local .wasm files!
        let loaded = SsrBundle::load_from_dir(&tmp_dir).expect(
            "load_from_dir must succeed on externally hosted per_actor dir without app.wir",
        );
        assert!(loaded.wir_bytes.is_none());
        // Finding 1: for a managed bundle, removing flat `actor-2.wir` STILL loads
        // consistently from the authoritative committed `.wgen` archive!
        fs::remove_file(tmp_dir.join("actor-2.wir")).unwrap();
        let managed_loaded = SsrBundle::load_from_dir(&tmp_dir)
            .expect("managed bundle must load authoritatively from committed .wgen archive");
        assert!(managed_loaded.assets.contains_key("actor-2.wir"));
        // For a flat-only deployment (without `.wodget-generations`), missing `actor-2.wir`
        // must fail closed with NotFound!
        fs::remove_dir_all(tmp_dir.join(wodget::wasm::GENERATIONS_DIR_NAME)).unwrap();
        let err = SsrBundle::load_from_dir(&tmp_dir)
            .expect_err("flat-only load_from_dir must fail closed when actor-2.wir is missing");
        assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
        let _ = fs::remove_dir_all(&tmp_dir);
    }

    // 3. Fail-closed mode/shape mismatch rejections for `actor_isolation: "shared"`:
    let shared_wasm = compile_wasm(
        MULTI_ACTOR_OPTION_B_SOURCE,
        &policy,
        Profile::Legacy,
        &WasmEmitOptions {
            enable_ssr: true,
            per_actor_isolation: false,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile shared bundle");
    assert_eq!(
        shared_wasm.manifest.actor_isolation,
        Some(ActorIsolationMode::Shared)
    );
    assert!(shared_wasm.app_wir.is_some());
    assert!(shared_wasm.manifest.runtime.wir.is_some());
    assert!(shared_wasm.manifest.runtime.actor_modules.is_none());
    assert!(shared_wasm.manifest.relays.is_none());

    let shared_ssr = SsrBundle::from_wasm_bundle(&shared_wasm).expect("shared SsrBundle");
    assert!(shared_ssr.wir_bytes.is_some());

    // 3a. `shared` with `actor_modules = Some(...)` rejected.
    {
        let mut bad = shared_ssr.clone();
        bad.manifest.runtime.actor_modules = default_ssr.manifest.runtime.actor_modules.clone();
        let err = PreparedBundle::from_bundle(bad)
            .expect_err("shared with actor_modules=Some must fail closed");
        assert!(err.to_string().contains("ACTOR_ISOLATION_MISMATCH"));
    }
    // 3b. `shared` with `relays = Some(...)` rejected.
    {
        let mut bad = shared_ssr.clone();
        bad.manifest.relays = default_ssr.manifest.relays.clone();
        let err =
            PreparedBundle::from_bundle(bad).expect_err("shared with relays=Some must fail closed");
        assert!(err.to_string().contains("ACTOR_ISOLATION_MISMATCH"));
    }
    // 3c. `shared` with `runtime.wir = None` rejected.
    {
        let mut bad = shared_ssr.clone();
        bad.manifest.runtime.wir = None;
        let err = PreparedBundle::from_bundle(bad)
            .expect_err("shared with runtime.wir=None must fail closed");
        assert!(err.to_string().contains("ACTOR_ISOLATION_MISMATCH"));
    }

    // 4. `actor_isolation: "not_applicable"` validation:
    {
        let mut na = shared_ssr.clone();
        na.manifest.actor_isolation = Some(ActorIsolationMode::NotApplicable);
        na.manifest.actor_count = 0;
        na.manifest.actor_names.clear();
        na.manifest.surfaces.clear();
        na.manifest.layout_tree.clear();
        na.manifest.layout_html = None;
        na.manifest.runtime.wir = None;
        na.manifest.runtime.actor_modules = None;
        na.manifest.relays = None;
        na.wir_bytes = None;
        let _ = PreparedBundle::from_bundle(na.clone())
            .expect("valid not_applicable bundle must validate cleanly");

        let mut bad_count = na.clone();
        bad_count.manifest.actor_count = 1;
        assert!(PreparedBundle::from_bundle(bad_count).is_err());

        let mut bad_mods = na.clone();
        bad_mods.manifest.runtime.actor_modules =
            default_ssr.manifest.runtime.actor_modules.clone();
        assert!(PreparedBundle::from_bundle(bad_mods).is_err());

        let mut bad_relays = na;
        bad_relays.manifest.relays = default_ssr.manifest.relays.clone();
        assert!(PreparedBundle::from_bundle(bad_relays).is_err());
    }

    // 5. Backwards-compatible legacy pre-4.5 manifests (`actor_isolation: None`):
    {
        // 5a. Legacy shared manifest (`actor_isolation: None`, `runtime.wir: Some`, `actor_modules: None`).
        let mut legacy_shared = shared_ssr.clone();
        legacy_shared.manifest.actor_isolation = None;
        let mut a = InProcessActorEngine::new();
        let mut b = InProcessBrokerEngine::new();
        let mut out = Vec::new();
        stream_page(
            &legacy_shared,
            &SsrRequest::new("/", "").with_dom_prefix("wm-leg-shared"),
            &mut a,
            &mut b,
            Arc::new(DifferentialTransport {
                notes_version: AtomicUsize::new(0),
            }),
            &mut out,
        )
        .expect("legacy shared manifest must stream cleanly");

        // 5b. Legacy per-actor manifest (`actor_isolation: None`, `actor_modules: Some`).
        let mut legacy_per_actor = default_ssr.clone();
        legacy_per_actor.manifest.actor_isolation = None;
        let mut a2 = InProcessActorEngine::new();
        let mut b2 = InProcessBrokerEngine::new();
        let mut out2 = Vec::new();
        stream_page(
            &legacy_per_actor,
            &SsrRequest::new("/", "").with_dom_prefix("wm-leg-iso"),
            &mut a2,
            &mut b2,
            Arc::new(DifferentialTransport {
                notes_version: AtomicUsize::new(0),
            }),
            &mut out2,
        )
        .expect("legacy per-actor manifest must stream cleanly");

        // 5c. Ambiguous/incomplete legacy manifests fail closed.
        let mut empty_mods = legacy_shared.clone();
        empty_mods.manifest.runtime.actor_modules = Some(Vec::new());
        assert!(PreparedBundle::from_bundle(empty_mods).is_err());

        let mut orphan_relays = legacy_shared;
        orphan_relays.manifest.relays = default_ssr.manifest.relays.clone();
        assert!(PreparedBundle::from_bundle(orphan_relays).is_err());
    }
}

#[test]
fn phase45_per_actor_zero_app_wir_dependency_across_all_ssr_apis_and_http() {
    let policy = WodgetPolicy::from_json(MULTI_ACTOR_OPTION_B_POLICY).expect("parse policy");
    let synth_rt = common::SyntheticRuntimeDir::new("p45-http");
    let out_dir = env::temp_dir().join(format!(
        "wodget-p45-out-dir-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));

    // Compile with default `WasmEmitOptions` (`per_actor_isolation` omitted -> true!)
    // and spec-compliant synthetic WASM runtimes validated by Finding 4 static validator.
    let wasm = compile_wasm(
        MULTI_ACTOR_OPTION_B_SOURCE,
        &policy,
        Profile::Legacy,
        &WasmEmitOptions {
            enable_ssr: true,
            runtime_dir: Some(synth_rt.path().to_path_buf()),
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile default per_actor SSR bundle");
    assert_eq!(
        wasm.manifest.actor_isolation,
        Some(ActorIsolationMode::PerActor)
    );
    assert!(wasm.app_wir.is_none());
    assert!(wasm.manifest.runtime.wir.is_none());

    wasm.write_to(&out_dir).expect("write bundle to disk");
    assert!(
        !out_dir.join("app.wir").exists(),
        "per_actor bundle on disk must NEVER contain app.wir"
    );
    for i in 0..4 {
        assert!(
            out_dir.join(format!("actor-{i}.wir")).is_file(),
            "missing actor-{i}.wir on disk"
        );
    }

    let from_mem = SsrBundle::from_wasm_bundle(&wasm).expect("from_wasm_bundle");
    let from_disk = SsrBundle::load_from_dir(&out_dir).expect("load_from_dir");
    assert!(from_mem.wir_bytes.is_none());
    assert!(from_disk.wir_bytes.is_none());

    for (label, bundle) in [
        ("from_wasm_bundle", &from_mem),
        ("load_from_dir", &from_disk),
    ] {
        let prepared = PreparedBundle::from_bundle(bundle.clone()).expect("PreparedBundle");

        // 1. `stream_page`
        let mut a = InProcessActorEngine::new();
        let mut b = InProcessBrokerEngine::new();
        let mut sync_out = Vec::new();
        let sync_rep = stream_page(
            bundle,
            &SsrRequest::new("/", "").with_dom_prefix("wm-p45-sync"),
            &mut a,
            &mut b,
            Arc::new(DifferentialTransport {
                notes_version: AtomicUsize::new(0),
            }),
            &mut sync_out,
        )
        .unwrap_or_else(|e| panic!("{label} stream_page failed: {e}"));
        assert!(sync_rep.queries_completed >= 2);
        let sync_html = String::from_utf8(sync_out).unwrap();
        assert!(
            !sync_html.contains("app.wir"),
            "{label} stream_page must NEVER preload or reference app.wir"
        );
        for i in 0..4 {
            assert!(
                sync_html.contains(&format!(
                    "<link rel=\"preload\" as=\"fetch\" crossorigin href=\"/actor-{i}.wir\">"
                )),
                "{label} stream_page must preload /actor-{i}.wir"
            );
        }

        // 2. `stream_page_async`
        let mut async_out = VecAsyncOutput::new();
        let async_rep = block_on_std(stream_page_async(
            bundle,
            &AsyncSsrRequest::new("/", "").with_dom_prefix("wm-p45-async"),
            Arc::new(SyncTransportAdapter::new(Arc::new(DifferentialTransport {
                notes_version: AtomicUsize::new(0),
            }))),
            &mut async_out,
        ))
        .unwrap_or_else(|e| panic!("{label} stream_page_async failed: {e}"));
        assert!(async_rep.queries_completed >= 2);
        let async_html = async_out.into_string().unwrap();
        assert!(!async_html.contains("app.wir"));
        assert!(async_html.contains("/actor-0.wir"));

        // 3. `stream_page_prepared_async`
        let mut prep_async_out = VecAsyncOutput::new();
        let prep_async_rep = block_on_std(stream_page_prepared_async(
            &prepared,
            &AsyncSsrRequest::new("/", "").with_dom_prefix("wm-p45-pasync"),
            Arc::new(SyncTransportAdapter::new(Arc::new(DifferentialTransport {
                notes_version: AtomicUsize::new(0),
            }))),
            &mut prep_async_out,
        ))
        .unwrap_or_else(|e| panic!("{label} stream_page_prepared_async failed: {e}"));
        assert!(prep_async_rep.queries_completed >= 2);
        let prep_async_html = prep_async_out.into_string().unwrap();
        assert!(!prep_async_html.contains("app.wir"));
        assert!(prep_async_html.contains("/actor-3.wir"));

        // 4. `prerender_route`
        let prerendered = prerender_route(
            bundle,
            &SsrRequest::new("/", "").with_dom_prefix("wm-p45-pre"),
        )
        .unwrap_or_else(|e| panic!("{label} prerender_route failed: {e}"));
        assert!(prerendered.replay_json.is_none());
        assert!(prerendered.root_html.contains("writer-box"));
        assert!(prerendered.root_html.contains("reader-box"));
        assert!(
            prerendered
                .root_html
                .contains("bystander-private-token-991")
        );
    }

    // 5. HTTP static serving: `GET /app.wir` and undeclared `/actor-99.wir` MUST return 404,
    //    while declared `/actor-0.wir`..`/actor-3.wir` return 200 OK with exact slice bytes.
    let disk_arc = Arc::new(from_disk);
    for (req_path, expect_ok) in [
        ("/app.wir", false),
        ("/actor-99.wir", false),
        ("/actor-0.wir", true),
        ("/actor-1.wir", true),
        ("/actor-2.wir", true),
        ("/actor-3.wir", true),
    ] {
        let raw_req = format!("GET {req_path} HTTP/1.1\r\nHost: 127.0.0.1:4145\r\n\r\n");
        let mut reader = Cursor::new(raw_req.as_bytes());
        let mut resp = Vec::new();
        handle_http_bytes(
            Arc::clone(&disk_arc),
            4145,
            SsrServerOptions::static_only(250),
            &mut reader,
            &mut resp,
        )
        .expect("handle_http_bytes");
        let hdr_end = resp.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let hdr = std::str::from_utf8(&resp[..hdr_end]).unwrap();
        if expect_ok {
            assert!(
                hdr.starts_with("HTTP/1.1 200 OK\r\n"),
                "expected 200 for {req_path}, got:\n{hdr}"
            );
            assert!(hdr.contains("Content-Type: application/octet-stream\r\n"));
            let clean = req_path.trim_start_matches('/');
            assert_eq!(
                &resp[hdr_end + 4..],
                disk_arc.assets[clean].bytes.as_slice()
            );
        } else {
            assert!(
                hdr.starts_with("HTTP/1.1 404 Not Found\r\n"),
                "expected 404 for {req_path}, got:\n{hdr}"
            );
        }
    }

    let _ = fs::remove_dir_all(&out_dir);
    drop(synth_rt);
}

#[test]
#[ignore = "requires real Chromium and built actor_wasm_runtime.wasm + fetch_broker_wasm.wasm"]
fn real_chromium_phase45_default_cli_per_actor_confinement_e2e() {
    let chrome = find_chromium().expect("Chromium/Chrome/Edge executable not found");
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let runtime_dir = locate_wasm_runtime_dir(&repo_root);

    let stamp = format!(
        "{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let work_dir = env::temp_dir().join(format!("wodget-p45-cli-e2e-{stamp}"));
    let out_dir = work_dir.join("out");
    fs::create_dir_all(&work_dir).unwrap();
    let app_path = work_dir.join("app.wodget");
    let policy_path = work_dir.join("policy.json");
    fs::write(&app_path, MULTI_ACTOR_OPTION_B_SOURCE).unwrap();
    fs::write(&policy_path, MULTI_ACTOR_OPTION_B_POLICY).unwrap();

    // 1. Compile through the ORDINARY CLI WITHOUT any isolation flag!
    let cli_target_dir = repo_root.join("crates").join("wodget-ssr").join("target");
    let cli_out = ProcessCommand::new("cargo")
        .current_dir(&repo_root)
        .args([
            "run",
            "--locked",
            "--quiet",
            "--target-dir",
            &cli_target_dir.display().to_string(),
            "--bin",
            "wodget",
            "--",
            &format!("--runtime-dir={}", runtime_dir.display()),
            "--enable-ssr",
            "compile-wasm",
        ])
        .arg(&app_path)
        .arg(&policy_path)
        .arg(&out_dir)
        .output()
        .expect("invoke ordinary wodget CLI");
    assert!(
        cli_out.status.success(),
        "ordinary CLI compile-wasm failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&cli_out.stdout),
        String::from_utf8_lossy(&cli_out.stderr)
    );

    // 2. Verify real on-disk CLI output: default `per_actor`, NO `app.wir`, ONLY `actor-0..3.wir`.
    assert!(
        !out_dir.join("app.wir").exists(),
        "default CLI compile-wasm must NOT emit app.wir"
    );
    for i in 0..4 {
        assert!(
            out_dir.join(format!("actor-{i}.wir")).is_file(),
            "default CLI compile-wasm must emit actor-{i}.wir"
        );
    }
    let manifest_raw: Value = serde_json::from_str(
        &fs::read_to_string(out_dir.join("manifest.json")).expect("read manifest.json"),
    )
    .expect("parse manifest.json");
    assert_eq!(manifest_raw["actor_isolation"], "per_actor");
    assert!(manifest_raw["runtime"]["wir"].is_null());
    assert_eq!(
        manifest_raw["runtime"]["actor_modules"]
            .as_array()
            .map(Vec::len),
        Some(4)
    );
    assert_eq!(
        manifest_raw["dom_shell_features"]["has_per_actor_isolation"],
        true
    );

    // 3. Load real on-disk output via `SsrBundle::load_from_dir` and serve via `spawn_ssr_server`.
    let ssr_bundle = SsrBundle::load_from_dir(&out_dir).expect("load_from_dir on CLI output");
    assert!(ssr_bundle.wir_bytes.is_none());
    assert_eq!(
        ssr_bundle.manifest.actor_isolation,
        Some(ActorIsolationMode::PerActor)
    );

    let boot_calls = Arc::new(AtomicUsize::new(0));
    let notes_calls = Arc::new(AtomicUsize::new(0));
    let save_calls = Arc::new(AtomicUsize::new(0));

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback SSR port");
    let server = spawn_ssr_server(
        Arc::new(ssr_bundle),
        listener,
        SsrHttpServerConfig::default()
            .with_transport(Arc::new(DifferentialTransport {
                notes_version: AtomicUsize::new(0),
            }))
            .with_api_handler(Arc::new(LiveApiHandler {
                boot_calls: Arc::clone(&boot_calls),
                notes_calls: Arc::clone(&notes_calls),
                save_calls: Arc::clone(&save_calls),
            })),
    )
    .expect("spawn SSR server for CLI output");
    let base_url = server.origin();

    let profile_dir = env::temp_dir().join(format!("wodget-p45-cli-cdp-{stamp}"));
    fs::create_dir_all(&profile_dir).unwrap();

    let mut child = ProcessCommand::new(&chrome)
        .args([
            "--headless=new",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-networking",
            "--disable-sync",
            "--remote-debugging-port=0",
            "--window-size=1280,860",
            &format!("--user-data-dir={}", profile_dir.display()),
            "about:blank",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn Chromium");

    let active_port_file = profile_dir.join("DevToolsActivePort");
    let ws_url = {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if let Ok(raw) = fs::read_to_string(&active_port_file)
                && let Some(port_line) = raw.lines().next()
                && let Ok(cdp_port) = port_line.trim().parse::<u16>()
                && let Ok(targets) = cdp_list_targets(cdp_port)
                && let Some(u) = targets
                    .as_array()
                    .and_then(|arr| arr.iter().find(|t| t["type"] == "page"))
                    .and_then(|t| t["webSocketDebuggerUrl"].as_str())
            {
                break u.to_owned();
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for Chromium CDP endpoint"
            );
            thread::sleep(Duration::from_millis(50));
        }
    };

    let mut cdp = CdpClient::connect(&ws_url).expect("connect CDP");
    cdp.call("Page.enable", json!({})).expect("Page.enable");
    cdp.call("Runtime.enable", json!({}))
        .expect("Runtime.enable");

    // Pre-load probe: record every distinct WebAssembly actor Instance & Memory, and provide
    // a clean fault injection switch (`window.__P45_FAULT_READER__`) for actor 1 (`reader`)
    // to prove isolated retirement & sibling continuity on the live page.
    cdp.call(
        "Page.addScriptToEvaluateOnNewDocument",
        json!({
            "source": r#"
                (() => {
                    const actorInstances = new Set();
                    const actorMemories = new Set();
                    const brokerInstances = new Set();
                    window.__P45_FAULT_READER__ = false;
                    const origFetch = window.fetch.bind(window);
                    window.__P45_PROBE_FETCH__ = origFetch;
                    const origInstantiate = WebAssembly.instantiate.bind(WebAssembly);
                    WebAssembly.instantiate = async function(modOrBytes, imports) {
                        const res = await origInstantiate(modOrBytes, imports);
                        const inst = res && res.instance ? res.instance : res;
                        const ex = inst && inst.exports;
                        if (ex && typeof ex.broker_init === 'function') {
                            brokerInstances.add(inst);
                            return res;
                        }
                        if (ex && typeof ex.actor_mount === 'function') {
                            actorInstances.add(inst);
                            if (ex.memory) actorMemories.add(ex.memory);
                            let boundActorIdx = -1;
                            const wrappedExports = Object.assign({}, ex);
                            wrappedExports.actor_set_isolated_actor = (idx) => {
                                boundActorIdx = Number(idx);
                                return ex.actor_set_isolated_actor(idx);
                            };
                            if (typeof ex.actor_bind_isolated_actor === 'function') {
                                wrappedExports.actor_bind_isolated_actor = (idx, nameLen) => {
                                    boundActorIdx = Number(idx);
                                    return ex.actor_bind_isolated_actor(idx, nameLen);
                                };
                            }
                            wrappedExports.actor_deliver_store_update_batch = (...args) => {
                                if (boundActorIdx === 1 && window.__P45_FAULT_READER__) {
                                    throw new WebAssembly.RuntimeError('simulated actor-1 trap');
                                }
                                return ex.actor_deliver_store_update_batch(...args);
                            };
                            const wrappedInst = { exports: wrappedExports };
                            return res && res.instance ? { instance: wrappedInst, module: res.module } : wrappedInst;
                        }
                        return res;
                    };
                    window.__P45_WASM_AUDIT__ = () => ({
                        distinctActorInstances: actorInstances.size,
                        distinctActorMemories: actorMemories.size,
                        distinctBrokerInstances: brokerInstances.size,
                    });
                })();
            "#
        }),
    )
    .expect("install Phase 4.5 WASM confinement probe");

    cdp.call("Page.navigate", json!({ "url": format!("{base_url}/") }))
        .expect("navigate to default-CLI SSR page");

    // 4. Verify initial hydration, distinct instances & memories, and slice-only HTTP requests.
    let initial = cdp
        .eval_promise(
            r#"(async () => {
                const deadline = Date.now() + 8000;
                while (Date.now() < deadline) {
                    if (document.documentElement.dataset.ready === 'true') {
                        const resources = performance.getEntriesByType('resource').map(e => new URL(e.name).pathname);
                        const appWirStatus = (await window.__P45_PROBE_FETCH__('/app.wir')).status;
                        return {
                            ready: true,
                            writerTheme: document.querySelector('.writer-theme')?.textContent,
                            readerTheme: document.querySelector('.reader-theme')?.textContent,
                            readerVersion: document.querySelector('.reader-version')?.textContent,
                            bystander: document.querySelector('.bystander-label')?.textContent,
                            stats: window.__WODGET_WASM__ ? window.__WODGET_WASM__.getStats() : null,
                            wasmAudit: window.__P45_WASM_AUDIT__ ? window.__P45_WASM_AUDIT__() : null,
                            resources,
                            appWirStatus,
                        };
                    }
                    await new Promise(r => setTimeout(r, 40));
                }
                return {
                    ready: false,
                    docReady: document.documentElement.dataset.ready || null,
                    bodyText: document.body ? document.body.innerText.slice(0, 600) : null,
                    stats: window.__WODGET_WASM__ ? window.__WODGET_WASM__.getStats() : null,
                    wasmAudit: window.__P45_WASM_AUDIT__ ? window.__P45_WASM_AUDIT__() : null,
                };
            })()"#,
        )
        .expect("evaluate Phase 4.5 initial load");

    assert_eq!(
        initial["ready"], true,
        "default-CLI SSR page failed to settle: {initial}; console_errors={:?}",
        cdp.console_errors
    );
    assert_eq!(initial["stats"]["perActorIsolation"], true);
    assert_eq!(initial["stats"]["actorInstanceCount"], 4);
    assert_eq!(initial["stats"]["hydrated"], true);
    assert_eq!(initial["stats"]["hydrationFallback"], false);
    assert_eq!(
        initial["wasmAudit"]["distinctActorInstances"], 4,
        "must instantiate 4 distinct actor WebAssembly.Instances: {initial}"
    );
    assert_eq!(
        initial["wasmAudit"]["distinctActorMemories"], 4,
        "must allocate 4 distinct WebAssembly.Memory linear memories: {initial}"
    );
    assert_eq!(initial["wasmAudit"]["distinctBrokerInstances"], 1);
    assert_eq!(
        initial["appWirStatus"], 404,
        "GET /app.wir must return 404 in default per_actor mode"
    );
    assert_eq!(boot_calls.load(Ordering::SeqCst), 0);
    assert_eq!(notes_calls.load(Ordering::SeqCst), 0);

    // Check server-side requested paths BEFORE our explicit `fetch('/app.wir')` probe:
    // Slice-only requests (`actor-0.wir`..`actor-3.wir`), ZERO `/app.wir` requested by shell!
    let browser_resources: Vec<String> = initial["resources"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect();
    for i in 0..4 {
        let slice_path = format!("/actor-{i}.wir");
        assert!(
            browser_resources.iter().any(|p| p == &slice_path),
            "browser must fetch {slice_path}: {browser_resources:?}"
        );
    }
    assert!(
        !browser_resources.iter().any(|p| p.contains("app.wir")),
        "browser shell must NEVER request app.wir: {browser_resources:?}"
    );
    let server_paths = server.requested_paths();
    for i in 0..4 {
        let slice_path = format!("/actor-{i}.wir");
        assert!(
            server_paths.iter().any(|p| p == &slice_path),
            "SSR server must serve {slice_path}: {server_paths:?}"
        );
    }
    // Exactly one `/app.wir` hit from our explicit 404 probe above, zero prior shell hits.
    assert_eq!(
        server_paths
            .iter()
            .filter(|p| p.as_str() == "/app.wir")
            .count(),
        1,
        "only the explicit 404 test probe may hit /app.wir; shell must make zero /app.wir requests: {server_paths:?}"
    );

    // 5. Verify working broker grants, atomic B06 relay delivery, and B07 cross-actor invalidation.
    let after_relays = cdp
        .eval_promise(
            r#"(async () => {
                document.querySelector('.bump-btn').click();
                const d1 = Date.now() + 4000;
                while (Date.now() < d1) {
                    if (document.querySelector('.reader-theme')?.textContent === 'dark'
                        && document.querySelector('.reader-count')?.textContent === '1') {
                        break;
                    }
                    await new Promise(r => setTimeout(r, 25));
                }
                document.querySelector('.save-btn').click();
                const d2 = Date.now() + 4000;
                while (Date.now() < d2) {
                    if (document.querySelector('.writer-saves')?.textContent === '1'
                        && document.querySelector('.reader-version')?.textContent === '101') {
                        return {
                            ok: true,
                            writerTheme: document.querySelector('.writer-theme')?.textContent,
                            writerCount: document.querySelector('.writer-count')?.textContent,
                            readerTheme: document.querySelector('.reader-theme')?.textContent,
                            readerCount: document.querySelector('.reader-count')?.textContent,
                            readerVersion: document.querySelector('.reader-version')?.textContent,
                            stats: window.__WODGET_WASM__ ? window.__WODGET_WASM__.getStats() : null,
                        };
                    }
                    await new Promise(r => setTimeout(r, 25));
                }
                return { ok: false };
            })()"#,
        )
        .expect("evaluate B06/B07 relays");
    assert_eq!(
        after_relays["ok"], true,
        "B06/B07 relay failed: {after_relays}"
    );
    assert_eq!(after_relays["writerTheme"], "dark");
    assert_eq!(after_relays["writerCount"], "1");
    assert_eq!(after_relays["readerTheme"], "dark");
    assert_eq!(after_relays["readerCount"], "1");
    assert_eq!(after_relays["readerVersion"], "101");
    assert_eq!(save_calls.load(Ordering::SeqCst), 1);
    assert_eq!(notes_calls.load(Ordering::SeqCst), 1);

    // 6. Trigger an isolated fault in actor 1 (`reader`) during a B06 relay and confirm:
    //    - `reader` is retired in the broker (`isolatedActorFaults == 1`),
    //    - sibling `writer` continues updating state & executing broker-mediated `save_note`,
    //    - sibling `bystander` stays intact,
    //    - retired `reader` receives ZERO further B06 relays or B07 invalidations!
    let after_fault = cdp
        .eval_promise(
            r#"(async () => {
                window.__P45_FAULT_READER__ = true;
                // Click 1: triggers actor-1 trap on B06 relay -> actor-1 retired (`writerCount` -> 2).
                document.querySelector('.bump-btn').click();
                const d1 = Date.now() + 4000;
                while (Date.now() < d1) {
                    const st = window.__WODGET_WASM__ ? window.__WODGET_WASM__.getStats() : null;
                    if (document.querySelector('.writer-count')?.textContent === '2'
                        && st && st.isolatedActorFaults >= 1) {
                        break;
                    }
                    await new Promise(r => setTimeout(r, 25));
                }
                // Click 2: sibling `writer` keeps working (`writerCount` -> 3) AND `save_note` -> 2.
                document.querySelector('.bump-btn').click();
                document.querySelector('.save-btn').click();
                const d2 = Date.now() + 4000;
                while (Date.now() < d2) {
                    if (document.querySelector('.writer-count')?.textContent === '3'
                        && document.querySelector('.writer-saves')?.textContent === '2') {
                        await new Promise(r => setTimeout(r, 120));
                        return {
                            ok: true,
                            writerCount: document.querySelector('.writer-count')?.textContent,
                            writerSaves: document.querySelector('.writer-saves')?.textContent,
                            bystander: document.querySelector('.bystander-label')?.textContent,
                            readerCount: document.querySelector('.reader-count')?.textContent ?? null,
                            stats: window.__WODGET_WASM__ ? window.__WODGET_WASM__.getStats() : null,
                        };
                    }
                    await new Promise(r => setTimeout(r, 25));
                }
                return { ok: false };
            })()"#,
        )
        .expect("evaluate sibling continuity after reader fault");

    assert_eq!(
        after_fault["ok"], true,
        "sibling continuity check failed after actor-1 fault: {after_fault}"
    );
    assert_eq!(after_fault["stats"]["isolatedActorFaults"], 1);
    assert_eq!(after_fault["writerCount"], "3");
    assert_eq!(after_fault["writerSaves"], "2");
    assert_eq!(after_fault["bystander"], "bystander-private-token-991");
    assert_eq!(
        save_calls.load(Ordering::SeqCst),
        2,
        "sibling writer must continue executing broker-mediated mutations after reader retirement"
    );
    assert_eq!(
        notes_calls.load(Ordering::SeqCst),
        1,
        "retired reader must NOT receive B07 invalidation or re-fetch list_notes"
    );

    let _ = child.kill();
    let _ = child.wait();
    drop(server);
    let _ = fs::remove_dir_all(&profile_dir);
    let _ = fs::remove_dir_all(&work_dir);
    let _ = fs::remove_dir_all(&runtime_dir);
}

// ===========================================================================
// Phase 4.5 Remediation Regression Suite (Findings 1, 2, 4, 5, 7)
// ===========================================================================

fn sha256_hex_bytes(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn write_ssr_bundle_to_dir(bundle: &SsrBundle, dir: &Path) {
    fs::create_dir_all(dir).expect("create bundle dir");
    fs::write(dir.join("manifest.json"), &bundle.manifest_json).expect("write manifest.json");
    fs::write(dir.join("app.css"), &bundle.app_css).expect("write app.css");
    fs::write(dir.join("dom-shell.mjs"), &bundle.dom_shell_mjs).expect("write dom-shell.mjs");
    if let Some(swap) = &bundle.stream_swap_mjs {
        fs::write(dir.join("stream-swap.mjs"), swap).expect("write stream-swap.mjs");
    }
    if let Some(wir) = &bundle.wir_bytes {
        fs::write(dir.join("app.wir"), wir).expect("write app.wir");
    }
    for (name, bytes) in &bundle.wasm_files {
        let p = dir.join(name);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(p, bytes).unwrap();
    }
    for (name, asset) in &bundle.assets {
        let p = dir.join(name);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(p, &asset.bytes).unwrap();
    }
}

#[test]
fn remediation_f1_ssr_disk_and_in_memory_slice_binding_rejects_swapped_and_malformed_slices() {
    let base_bundle = compile_option_b_ssr_bundle(
        MULTI_ACTOR_OPTION_B_SOURCE,
        MULTI_ACTOR_OPTION_B_POLICY,
        "f1-ssr-bind",
    );

    // 1. Direct ActorEngine::bind_isolated_actor verification.
    let mut eng = InProcessActorEngine::new();
    assert_ne!(
        eng.capabilities_flags() & actor_wasm_runtime::ir_bin::CAP_ISOLATED_BIND,
        0,
        "InProcessActorEngine must advertise CAP_ISOLATED_BIND"
    );
    let writer_wir = base_bundle.assets["actor-0.wir"].bytes.clone();
    let reader_wir = base_bundle.assets["actor-1.wir"].bytes.clone();
    assert_eq!(eng.load_program(&writer_wir), 1);
    assert_eq!(eng.bind_isolated_actor(0, "writer"), 0);

    let mut bad_eng = InProcessActorEngine::new();
    assert_eq!(bad_eng.load_program(&writer_wir), 1);
    assert!(
        bad_eng.bind_isolated_actor(0, "reader") < 0,
        "bind_isolated_actor must reject mismatched actor name"
    );
    assert!(
        bad_eng.mount_ssr().0 < 0,
        "failed bind_isolated_actor must clear session so mount_ssr fails closed"
    );

    struct CountingTransport {
        calls: Arc<AtomicUsize>,
    }
    impl SsrTransport for CountingTransport {
        fn execute_query(&self, _req: &SsrQueryRequest) -> SsrQueryOutcome {
            self.calls.fetch_add(1, Ordering::SeqCst);
            SsrQueryOutcome::OkJson(r#"{"theme":"solar","count":7}"#.to_owned())
        }
    }

    let assert_all_ssr_paths_reject = |label: &str, tampered: &SsrBundle, expected_substr: &str| {
        // Test BOTH in-memory (`tampered`) AND disk-loaded (`SsrBundle::load_from_dir`)!
        let tmp_dir = env::temp_dir().join(format!(
            "wodget-f1-{label}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        write_ssr_bundle_to_dir(tampered, &tmp_dir);
        let disk_loaded = SsrBundle::load_from_dir(&tmp_dir);
        let _ = fs::remove_dir_all(&tmp_dir);

        let variants: Vec<(&str, SsrBundle)> = match disk_loaded {
            Ok(disk_b) => vec![("in_memory", tampered.clone()), ("disk", disk_b)],
            Err(err) => {
                assert!(
                    err.to_string().contains(expected_substr),
                    "{label} disk load error `{err}` missing `{expected_substr}`"
                );
                vec![("in_memory", tampered.clone())]
            }
        };

        for (source_kind, bundle) in variants {
            let calls = Arc::new(AtomicUsize::new(0));
            let transport = Arc::new(CountingTransport {
                calls: Arc::clone(&calls),
            });

            // Sync stream_page
            let mut sync_out = Vec::new();
            let sync_err = stream_page(
                &bundle,
                &SsrRequest::new("/", "").with_dom_prefix("wm-f1-sync"),
                &mut InProcessActorEngine::new(),
                &mut InProcessBrokerEngine::new(),
                Arc::clone(&transport),
                &mut sync_out,
            )
            .expect_err(&format!(
                "{label} ({source_kind}) sync stream_page must reject"
            ));
            assert!(
                sync_err.to_string().contains(expected_substr),
                "{label} ({source_kind}) sync err `{sync_err}` missing `{expected_substr}`"
            );
            assert!(
                sync_out.is_empty(),
                "{label} ({source_kind}) sync must write 0 bytes before rejection"
            );

            // Async stream_page_async
            let mut async_out = VecAsyncOutput::new();
            let async_err = block_on_std(stream_page_async(
                &bundle,
                &AsyncSsrRequest::new("/", "").with_dom_prefix("wm-f1-async"),
                Arc::new(SyncTransportAdapter::new(
                    Arc::clone(&transport) as Arc<dyn SsrTransport>
                )),
                &mut async_out,
            ))
            .expect_err(&format!(
                "{label} ({source_kind}) async stream_page_async must reject"
            ));
            assert!(
                async_err.to_string().contains(expected_substr),
                "{label} ({source_kind}) async err `{async_err}` missing `{expected_substr}`"
            );
            assert!(
                async_out.bytes().is_empty(),
                "{label} ({source_kind}) async must write 0 bytes before rejection"
            );

            // Prerender route
            let pre_err = prerender_route(
                &bundle,
                &SsrRequest::new("/", "").with_dom_prefix("wm-f1-pre"),
            )
            .expect_err(&format!(
                "{label} ({source_kind}) prerender_route must reject"
            ));
            assert!(
                pre_err.to_string().contains(expected_substr),
                "{label} ({source_kind}) prerender err `{pre_err}` missing `{expected_substr}`"
            );

            assert_eq!(
                calls.load(Ordering::SeqCst),
                0,
                "{label} ({source_kind}) must dispatch ZERO work before slice-identity rejection"
            );
        }
    };

    // (a) Swapped slices (`actor-0.wir` <-> `actor-1.wir`) WITH updated matching SHA-256 & byte pins!
    {
        let mut swapped = base_bundle.clone();
        swapped.assets.insert(
            "actor-0.wir".to_owned(),
            ServedAsset {
                bytes: reader_wir.clone(),
                mime: "application/octet-stream".to_owned(),
            },
        );
        swapped.assets.insert(
            "actor-1.wir".to_owned(),
            ServedAsset {
                bytes: writer_wir.clone(),
                mime: "application/octet-stream".to_owned(),
            },
        );
        swapped.manifest.artifacts.insert(
            "actor-0.wir".to_owned(),
            ArtifactDigest {
                bytes: reader_wir.len(),
                sha256: sha256_hex_bytes(&reader_wir),
            },
        );
        swapped.manifest.artifacts.insert(
            "actor-1.wir".to_owned(),
            ArtifactDigest {
                bytes: writer_wir.len(),
                sha256: sha256_hex_bytes(&writer_wir),
            },
        );
        swapped.manifest_json = serde_json::to_string_pretty(&swapped.manifest).unwrap();
        assert_all_ssr_paths_reject("swapped", &swapped, "ISOLATED_ACTOR_BIND_MISMATCH");
    }

    // (b) Wrong actor identity ("impostor") with matching file SHA-256!
    {
        let mut wrong_id = base_bundle.clone();
        let impostor_prog = Program {
            actors: vec![Actor {
                name: "impostor".to_owned(),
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
            }],
            ..Program::default()
        };
        let impostor_wir = encode_program(&impostor_prog);
        wrong_id.assets.insert(
            "actor-3.wir".to_owned(),
            ServedAsset {
                bytes: impostor_wir.clone(),
                mime: "application/octet-stream".to_owned(),
            },
        );
        wrong_id.manifest.artifacts.insert(
            "actor-3.wir".to_owned(),
            ArtifactDigest {
                bytes: impostor_wir.len(),
                sha256: sha256_hex_bytes(&impostor_wir),
            },
        );
        wrong_id.manifest_json = serde_json::to_string_pretty(&wrong_id.manifest).unwrap();
        assert_all_ssr_paths_reject("wrong-id", &wrong_id, "ISOLATED_ACTOR_BIND_MISMATCH");
    }

    // (c) Multi-actor WIR slice in `actor-0.wir` with matching file SHA-256!
    {
        let mut multi = base_bundle.clone();
        let multi_prog = Program {
            actors: vec![
                decode_program(&writer_wir).unwrap().actors.remove(0),
                decode_program(&reader_wir).unwrap().actors.remove(0),
            ],
            ..Program::default()
        };
        let multi_wir = encode_program(&multi_prog);
        multi.assets.insert(
            "actor-0.wir".to_owned(),
            ServedAsset {
                bytes: multi_wir.clone(),
                mime: "application/octet-stream".to_owned(),
            },
        );
        multi.manifest.artifacts.insert(
            "actor-0.wir".to_owned(),
            ArtifactDigest {
                bytes: multi_wir.len(),
                sha256: sha256_hex_bytes(&multi_wir),
            },
        );
        multi.manifest_json = serde_json::to_string_pretty(&multi.manifest).unwrap();
        assert_all_ssr_paths_reject("multi-actor", &multi, "ISOLATED_ACTOR_BIND_MISMATCH");
    }

    // (d) Malformed WIR slice (valid header + profile byte, truncated/corrupt body) with matching SHA-256!
    {
        let mut malformed = base_bundle.clone();
        let mut bad_wir = writer_wir[..9].to_vec();
        bad_wir.extend_from_slice(&[0xFF, 0xFF, 0xFF, 0xFF]);
        malformed.assets.insert(
            "actor-0.wir".to_owned(),
            ServedAsset {
                bytes: bad_wir.clone(),
                mime: "application/octet-stream".to_owned(),
            },
        );
        malformed.manifest.artifacts.insert(
            "actor-0.wir".to_owned(),
            ArtifactDigest {
                bytes: bad_wir.len(),
                sha256: sha256_hex_bytes(&bad_wir),
            },
        );
        malformed.manifest_json = serde_json::to_string_pretty(&malformed.manifest).unwrap();
        assert_all_ssr_paths_reject("malformed", &malformed, "load_program");
    }

    // (e) Duplicate per-actor WIR slice path shared by two actors is rejected immediately!
    {
        let mut dup = base_bundle.clone();
        dup.manifest.runtime.actor_modules.as_mut().unwrap()[1].wir =
            Some("./actor-0.wir".to_owned());
        dup.manifest_json = serde_json::to_string_pretty(&dup.manifest).unwrap();
        let err = PreparedBundle::from_bundle(dup.clone())
            .expect_err("duplicate WIR slice path across actors must fail closed");
        assert!(
            err.to_string()
                .contains("duplicate per-actor WIR slice path"),
            "unexpected error: {err}"
        );
        assert_all_ssr_paths_reject("dup-wir-path", &dup, "duplicate per-actor WIR slice path");
    }
}

const F2_TWO_WRITERS_SOURCE: &str = r#"
app "Finding 2 Two Writers TxId 1 App" {
  layout workspace {
    <main class="f2-shell">
      <section class="reader-pane"><actor-slot name="reader_slot" /></section>
    </main>
  }

  record Empty {}
  record ValRes { val: text; }
  record ObsReq { a: text; b: text; }
  record ObsRes { tag: text; }

  data shared {
    a: text = "init-a";
    b: text = "init-b";
  }

  capability set_a writes shared.a;
  capability set_b writes shared.b;
  capability load_w1 query(Empty) -> ValRes;
  capability load_w2 query(Empty) -> ValRes;
  capability load_obs query(ObsReq) -> ObsRes;

  headless actor writer_a {
    uses load_w1, set_a;
    reads shared;
    state done_a: bool = false;
    resource r1: ValRes = load_w1(Empty {}) ready apply_a;

    action apply_a(res: ValRes) {
      set done_a = true;
    }

    action publish_a() {
      invoke set_a("a1");
    }
  }

  headless actor writer_b {
    uses load_w2, set_b;
    reads shared;
    state done_b: bool = false;
    resource r2: ValRes = load_w2(Empty {}) ready apply_b;

    action apply_b(res: ValRes) {
      set done_b = true;
    }

    action publish_b() {
      invoke set_b("b1");
    }
  }

  actor reader {
    uses load_obs;
    reads shared;
    resource obs: ObsRes = load_obs(ObsReq { a: shared.a, b: shared.b });

    view in reader_slot {
      <div class="f2-reader">
        <span class="f2-a">{shared.a}</span>
        <span class="f2-b">{shared.b}</span>
        <span class="f2-obs">{#if has_value(obs.data)}{value_or(obs.data, ObsRes { tag: "none" }).tag}{:else}loading{/if}</span>
      </div>
    }
  }
}
"#;

const F2_TWO_WRITERS_POLICY: &str = r#"{
  "schema_version": 3,
  "data": { "shared": { "fields": { "a": "text", "b": "text" } } },
  "capabilities": {
    "set_a": { "store": "shared", "field": "a" },
    "set_b": { "store": "shared", "field": "b" }
  },
  "records": {
    "Empty": {},
    "ValRes": { "val": "text" },
    "ObsReq": { "a": "text", "b": "text" },
    "ObsRes": { "tag": "text" }
  },
  "providers": {
    "w1_api": { "transport": "json", "path": "/api/w1" },
    "w2_api": { "transport": "json", "path": "/api/w2" },
    "obs_api": { "transport": "json", "path": "/api/obs" }
  },
  "operations": {
    "load_w1": {
      "kind": "query",
      "input": { "record": "Empty" },
      "output": { "record": "ValRes" },
      "binding": "w1_api"
    },
    "load_w2": {
      "kind": "query",
      "input": { "record": "Empty" },
      "output": { "record": "ValRes" },
      "binding": "w2_api"
    },
    "load_obs": {
      "kind": "query",
      "input": { "record": "ObsReq" },
      "output": { "record": "ObsRes" },
      "binding": "obs_api"
    }
  },
  "actors": {
    "writer_a": { "reads": ["shared"], "uses": ["load_w1", "set_a"] },
    "writer_b": { "reads": ["shared"], "uses": ["load_w2", "set_b"] },
    "reader": { "reads": ["shared"], "uses": ["load_obs"] }
  }
}"#;

fn build_f2_two_writers_bundle(runtime_dir: Option<&Path>) -> SsrBundle {
    let policy = WodgetPolicy::from_json(F2_TWO_WRITERS_POLICY).expect("f2 policy");
    let wasm = compile_wasm(
        F2_TWO_WRITERS_SOURCE,
        &policy,
        Profile::Legacy,
        &WasmEmitOptions {
            enable_ssr: true,
            per_actor_isolation: true,
            runtime_dir: runtime_dir.map(Path::to_path_buf),
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile f2 bundle");
    let mut bundle = SsrBundle::from_wasm_bundle(&wasm).expect("f2 SsrBundle");

    // Patch writer_a (`actor-0.wir`) and writer_b (`actor-1.wir`) so each invokes ONE store write
    // (`set_a` / `set_b`, each with writer-local `tx_id = 1`) upon query completion.
    let make_writer_prog =
        |name: &str, op: &str, cap: &str, field: &str, res_name: &str, action_name: &str| Program {
            operations: vec![OperationSpec {
                name: op.to_owned(),
                kind: OP_QUERY,
                invalidates: vec![],
                output_type: None,
                item_type: None,
            }],
            data_stores: vec![DataStore {
                name: "shared".to_owned(),
                fields: vec![
                    (
                        "a".to_owned(),
                        actor_wasm_runtime::value::Value::Text("init-a".to_owned()),
                    ),
                    (
                        "b".to_owned(),
                        actor_wasm_runtime::value::Value::Text("init-b".to_owned()),
                    ),
                ],
            }],
            capabilities: vec![(cap.to_owned(), "shared".to_owned(), field.to_owned())],
            actors: vec![Actor {
                name: name.to_owned(),
                reads: vec!["shared".to_owned()],
                uses: vec![op.to_owned(), cap.to_owned()],
                state: vec![],
                scope_fields: vec![],
                derived: vec![],
                resources: vec![Resource {
                    name: res_name.to_owned(),
                    operation: op.to_owned(),
                    op_kind: OP_QUERY,
                    query: None,
                    argument: Expr::Record(vec![]),
                    when: None,
                    watch: None,
                    ready: Some(action_name.to_owned()),
                    family: None,
                    cursor: None,
                    cache: None,
                    data_parents: vec![],
                }],
                resource_order: vec![res_name.to_owned()],
                interactions: vec![],
                actions: vec![Action {
                    name: action_name.to_owned(),
                    scope: None,
                    concurrency: CONC_DROP,
                    lifetime: LIFE_ACTOR,
                    params: vec![],
                    body: vec![Stmt::Invoke {
                        capability: cap.to_owned(),
                        store: "shared".to_owned(),
                        field: field.to_owned(),
                        argument: Expr::Field {
                            base: Box::new(Expr::SrcResource {
                                name: res_name.to_owned(),
                                member: "data".to_owned(),
                            }),
                            name: "val".to_owned(),
                        },
                    }],
                }],
                view: vec![],
                headless: true,
                surfaces: vec![],
            }],
            ..Program::default()
        };

    let w0_wir = encode_program(&make_writer_prog(
        "writer_a", "load_w1", "set_a", "a", "r1", "apply_a",
    ));
    let w1_wir = encode_program(&make_writer_prog(
        "writer_b", "load_w2", "set_b", "b", "r2", "apply_b",
    ));
    for (file, bytes) in [("actor-0.wir", w0_wir), ("actor-1.wir", w1_wir)] {
        bundle.manifest.artifacts.insert(
            file.to_owned(),
            ArtifactDigest {
                bytes: bytes.len(),
                sha256: sha256_hex_bytes(&bytes),
            },
        );
        bundle.assets.insert(
            file.to_owned(),
            ServedAsset {
                bytes,
                mime: "application/octet-stream".to_owned(),
            },
        );
    }
    bundle.manifest_json = serde_json::to_string_pretty(&bundle.manifest).unwrap();
    bundle
}

#[test]
fn remediation_f2_two_writers_tx_id_1_parity_uninterrupted_sync_async_and_prerender() {
    let bundle = build_f2_two_writers_bundle(None);
    let relays = bundle.manifest.relays.as_ref().unwrap();

    // 1. Uninterrupted in-process execution oracle:
    //    Mount writer_a(0), writer_b(1), reader(2).
    //    Deliver load_w1 -> writer_a emits (shared.a="a1", tx_id=1) -> route & deliver to reader (reconciliation #1!).
    //    Deliver load_w2 -> writer_b emits (shared.b="b1", tx_id=1) -> route & deliver to reader (reconciliation #2!).
    //    Verify exact delivery order, 2 reconciliations, cancellations [1, 2], effect_ids [1, 2, 3],
    //    and observable intermediate request (a1, init-b) before final (a1, b1)!
    let mut rts: Vec<Runtime> = (0..3)
        .map(|i| {
            let mut rt = Runtime::new();
            let slice = &bundle.assets[&format!("actor-{i}.wir")].bytes;
            let len = rt.set_input_bytes(slice).unwrap();
            assert_eq!(rt.load_program_from_input(len), 1);
            let expected_name = &bundle.manifest.actor_names[i];
            assert_eq!(rt.bind_isolated_actor(i as u32, expected_name), 0);
            assert_eq!(rt.mount(), 0);
            rt
        })
        .collect();

    let reader_mount = decode_response_frame(rts[2].output()).unwrap();
    let mut reader_effect_ids: Vec<u32> = Vec::new();
    let mut reader_obs_bodies: Vec<String> = Vec::new();
    let mut reader_cancels: Vec<u32> = Vec::new();
    for ef in &reader_mount.effects {
        if let EffectIntent::Fetch {
            effect_id,
            operation,
            body_json,
            ..
        } = ef
            && operation == "load_obs"
        {
            reader_effect_ids.push(*effect_id);
            reader_obs_bodies.push(body_json.clone());
        }
    }
    assert_eq!(reader_effect_ids, vec![1]);

    let mut broker = Broker::new();
    assert_eq!(
        broker.init_relays_bytes(&encode_init_relays(&build_init_relays_input(3, relays))),
        1
    );
    assert_eq!(broker.begin_relay_drain(), 1);

    let mut reader_reconciliations = 0usize;
    let mut observed_tx_ids: Vec<(usize, u32)> = Vec::new();
    for (writer_idx, payload) in [(0usize, r#"{"val":"a1"}"#), (1usize, r#"{"val":"b1"}"#)] {
        let wframe_init = decode_response_frame(rts[writer_idx].output()).unwrap();
        let w_ef_id = wframe_init
            .effects
            .iter()
            .find_map(|e| match e {
                EffectIntent::Fetch { effect_id, .. } => Some(*effect_id),
                _ => None,
            })
            .unwrap();
        let del = encode_deliver_response(w_ef_id, payload);
        let dl = rts[writer_idx].set_input_bytes(&del).unwrap();
        assert_eq!(rts[writer_idx].deliver_response_from_input(dl), 0);
        let wframe = decode_response_frame(rts[writer_idx].output()).unwrap();
        let (tx_id, cap, store, field, value_json) = wframe
            .effects
            .iter()
            .find_map(|e| match e {
                EffectIntent::RelayStoreWrite {
                    tx_id,
                    capability,
                    store,
                    field,
                    value_json,
                    ..
                } => Some((
                    *tx_id,
                    capability.clone(),
                    store.clone(),
                    field.clone(),
                    value_json.clone(),
                )),
                _ => None,
            })
            .expect("writer must emit RelayStoreWrite");
        assert_eq!(tx_id, 1, "each writer has writer-local tx_id == 1");
        observed_tx_ids.push((writer_idx, tx_id));

        let cap_id = relays.cap_ids[&cap];
        let store_id = relays.store_ids[&store];
        let field_id = relays.field_ids[&store][&field];
        let grant = StoreWriteGrant {
            writer_actor: writer_idx,
            cap_id,
            store_id,
            field_id,
        };
        let declared_slot = relays
            .declared_writes
            .iter()
            .position(|g| {
                g.writer_actor == grant.writer_actor
                    && g.cap_id == grant.cap_id
                    && g.store_id == grant.store_id
                    && g.field_id == grant.field_id
            })
            .unwrap();
        let approved_slot = relays
            .approved_writes
            .iter()
            .position(|g| {
                g.writer_actor == grant.writer_actor
                    && g.cap_id == grant.cap_id
                    && g.store_id == grant.store_id
                    && g.field_id == grant.field_id
            })
            .unwrap();
        let wire = encode_route_store_write_batch(&RouteStoreWriteBatchInput {
            tx_id,
            writes: vec![RouteStoreWriteBatchItem {
                write: grant,
                declared_slot,
                approved_slot,
            }],
        });
        assert_eq!(broker.route_store_write_batch_bytes(&wire), 1);
        let routed = decode_route_store_write_batch_output(broker.output()).unwrap();
        let seq = routed.entries[0].relay_seq;

        let upd = encode_deliver_store_update(&StoreUpdateInput {
            store,
            field,
            relay_seq: seq,
            value_json,
        });
        let ul = rts[2].set_input_bytes(&upd).unwrap();
        assert_eq!(rts[2].deliver_store_update_from_input(ul), 0);
        reader_reconciliations += 1;
        let rframe = decode_response_frame(rts[2].output()).unwrap();
        for ef in &rframe.effects {
            match ef {
                EffectIntent::Cancel { effect_id } => reader_cancels.push(*effect_id),
                EffectIntent::Fetch {
                    effect_id,
                    operation,
                    body_json,
                    ..
                } if operation == "load_obs" => {
                    reader_effect_ids.push(*effect_id);
                    reader_obs_bodies.push(body_json.clone());
                }
                _ => {}
            }
        }
    }
    assert_eq!(observed_tx_ids, vec![(0, 1), (1, 1)]);
    assert_eq!(
        reader_reconciliations, 2,
        "two writers with tx_id=1 must trigger 2 distinct reconciliations"
    );
    assert_eq!(reader_cancels, vec![1, 2]);
    assert_eq!(reader_effect_ids, vec![1, 2, 3]);
    assert!(
        reader_obs_bodies[1].contains("\"a\":\"a1\"")
            && reader_obs_bodies[1].contains("\"b\":\"init-b\""),
        "intermediate state (a1, init-b) must be observable on reconciliation #1: {:?}",
        reader_obs_bodies
    );
    assert!(
        reader_obs_bodies[2].contains("\"a\":\"a1\"")
            && reader_obs_bodies[2].contains("\"b\":\"b1\""),
        "final state (a1, b1) must appear on reconciliation #2: {:?}",
        reader_obs_bodies
    );

    // 2. Sync SSR (`stream_page`) AND Async SSR (`stream_page_async`) with deterministic
    //    Condvar-ordered completion: w1 resolves first -> intermediate obs(a1, init-b) starts
    //    -> w2 resolves second -> intermediate obs cancels and final obs(a1, b1) completes!
    struct OrderedF2State {
        mid_seen: bool,
        final_seen: bool,
        obs_requests: Vec<Value>,
    }
    struct OrderedF2Transport {
        state: Mutex<OrderedF2State>,
        cv: std::sync::Condvar,
    }
    impl OrderedF2Transport {
        fn new() -> Self {
            Self {
                state: Mutex::new(OrderedF2State {
                    mid_seen: false,
                    final_seen: false,
                    obs_requests: Vec::new(),
                }),
                cv: std::sync::Condvar::new(),
            }
        }
    }
    impl SsrTransport for OrderedF2Transport {
        fn execute_query(&self, req: &SsrQueryRequest) -> SsrQueryOutcome {
            match req.path.as_str() {
                "/api/w1" => SsrQueryOutcome::OkJson(r#"{"val":"a1"}"#.to_owned()),
                "/api/w2" => {
                    let mut st = self.state.lock().unwrap();
                    let deadline = Instant::now() + Duration::from_millis(500);
                    while !st.mid_seen {
                        let rem = deadline.saturating_duration_since(Instant::now());
                        if rem.is_zero() {
                            break;
                        }
                        let (guard, _) = self.cv.wait_timeout(st, rem).unwrap();
                        st = guard;
                    }
                    SsrQueryOutcome::OkJson(r#"{"val":"b1"}"#.to_owned())
                }
                "/api/obs" => {
                    let parsed: Value = req
                        .body
                        .as_deref()
                        .and_then(|b| serde_json::from_slice(b).ok())
                        .unwrap_or_else(|| json!({}));
                    let a = parsed["a"].as_str().unwrap_or("?").to_owned();
                    let b = parsed["b"].as_str().unwrap_or("?").to_owned();
                    let mut st = self.state.lock().unwrap();
                    st.obs_requests.push(parsed);
                    if a == "a1" && b == "init-b" {
                        st.mid_seen = true;
                        self.cv.notify_all();
                    }
                    if a == "a1" && b == "b1" {
                        st.final_seen = true;
                        self.cv.notify_all();
                        drop(st);
                        return SsrQueryOutcome::OkJson(
                            json!({ "tag": format!("obs-{a}-{b}") }).to_string(),
                        );
                    }
                    let deadline = Instant::now() + Duration::from_millis(500);
                    while !st.final_seen {
                        let rem = deadline.saturating_duration_since(Instant::now());
                        if rem.is_zero() {
                            break;
                        }
                        let (guard, _) = self.cv.wait_timeout(st, rem).unwrap();
                        st = guard;
                    }
                    SsrQueryOutcome::OkJson(json!({ "tag": format!("obs-{a}-{b}") }).to_string())
                }
                other => SsrQueryOutcome::Error {
                    code: "not_found".to_owned(),
                    message: format!("unexpected {other}"),
                },
            }
        }
    }

    let sync_tr = Arc::new(OrderedF2Transport::new());
    let mut sync_out = Vec::new();
    let sync_rep = stream_page(
        &bundle,
        &SsrRequest::new("/", "")
            .with_dom_prefix("wm-f2-sync")
            .with_deadline_ms(3_000),
        &mut InProcessActorEngine::new(),
        &mut InProcessBrokerEngine::new(),
        Arc::clone(&sync_tr),
        &mut sync_out,
    )
    .expect("f2 sync stream_page");
    let sync_html = String::from_utf8(sync_out).unwrap();
    let sync_obs = sync_tr.state.lock().unwrap().obs_requests.clone();

    struct OrderedF2AsyncState {
        mid_seen: bool,
        final_seen: bool,
        obs_requests: Vec<Value>,
        w2_waker: Option<Waker>,
        obs_wakers: Vec<Waker>,
    }
    struct OrderedF2AsyncTransport {
        state: Arc<Mutex<OrderedF2AsyncState>>,
    }
    impl OrderedF2AsyncTransport {
        fn new() -> Self {
            Self {
                state: Arc::new(Mutex::new(OrderedF2AsyncState {
                    mid_seen: false,
                    final_seen: false,
                    obs_requests: Vec::new(),
                    w2_waker: None,
                    obs_wakers: Vec::new(),
                })),
            }
        }
    }
    struct OrderedF2QueryFuture {
        state: Arc<Mutex<OrderedF2AsyncState>>,
        path: String,
        body: Option<Vec<u8>>,
        cancel: wodget_ssr::SsrCancellationToken,
        recorded: bool,
    }
    impl Future for OrderedF2QueryFuture {
        type Output = SsrQueryOutcome;
        fn poll(self: std::pin::Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
            if self.cancel.is_cancelled() {
                return Poll::Ready(SsrQueryOutcome::Error {
                    code: "cancelled".to_owned(),
                    message: "cancelled".to_owned(),
                });
            }
            match self.path.as_str() {
                "/api/w1" => Poll::Ready(SsrQueryOutcome::OkJson(r#"{"val":"a1"}"#.to_owned())),
                "/api/w2" => {
                    let mut st = self.state.lock().unwrap();
                    if st.mid_seen {
                        Poll::Ready(SsrQueryOutcome::OkJson(r#"{"val":"b1"}"#.to_owned()))
                    } else {
                        st.w2_waker = Some(cx.waker().clone());
                        Poll::Pending
                    }
                }
                "/api/obs" => {
                    let parsed: Value = self
                        .body
                        .as_deref()
                        .and_then(|b| serde_json::from_slice(b).ok())
                        .unwrap_or_else(|| json!({}));
                    let a = parsed["a"].as_str().unwrap_or("?").to_owned();
                    let b = parsed["b"].as_str().unwrap_or("?").to_owned();
                    let this = self.get_mut();
                    let mut st = this.state.lock().unwrap();
                    if !this.recorded {
                        this.recorded = true;
                        st.obs_requests.push(parsed);
                    }
                    if a == "a1" && b == "init-b" {
                        st.mid_seen = true;
                        if let Some(w) = st.w2_waker.take() {
                            w.wake();
                        }
                    }
                    if a == "a1" && b == "b1" {
                        st.final_seen = true;
                        for w in st.obs_wakers.drain(..) {
                            w.wake();
                        }
                        return Poll::Ready(SsrQueryOutcome::OkJson(
                            json!({ "tag": format!("obs-{a}-{b}") }).to_string(),
                        ));
                    }
                    if st.final_seen {
                        Poll::Ready(SsrQueryOutcome::OkJson(
                            json!({ "tag": format!("obs-{a}-{b}") }).to_string(),
                        ))
                    } else {
                        st.obs_wakers.push(cx.waker().clone());
                        Poll::Pending
                    }
                }
                other => Poll::Ready(SsrQueryOutcome::Error {
                    code: "not_found".to_owned(),
                    message: format!("unexpected {other}"),
                }),
            }
        }
    }
    impl wodget_ssr::AsyncSsrTransport for OrderedF2AsyncTransport {
        fn execute_http_async<'a>(
            &'a self,
            _req: wodget_ssr::SsrHttpRequest,
            _cancel: wodget_ssr::SsrCancellationToken,
        ) -> std::pin::Pin<Box<dyn Future<Output = wodget_ssr::SsrHttpOutcome> + Send + 'a>>
        {
            Box::pin(async { wodget_ssr::SsrHttpOutcome::Defer })
        }

        fn execute_query_async<'a>(
            &'a self,
            req: SsrQueryRequest,
            cancel: wodget_ssr::SsrCancellationToken,
        ) -> std::pin::Pin<Box<dyn Future<Output = SsrQueryOutcome> + Send + 'a>> {
            Box::pin(OrderedF2QueryFuture {
                state: Arc::clone(&self.state),
                path: req.path,
                body: req.body,
                cancel,
                recorded: false,
            })
        }
    }

    let async_tr = Arc::new(OrderedF2AsyncTransport::new());
    let mut async_out = VecAsyncOutput::new();
    let async_rep = block_on_std(stream_page_async(
        &bundle,
        &AsyncSsrRequest::new("/", "")
            .with_dom_prefix("wm-f2-async")
            .with_deadline_ms(3_000),
        Arc::clone(&async_tr) as Arc<dyn wodget_ssr::AsyncSsrTransport>,
        &mut async_out,
    ))
    .expect("f2 async stream_page_async");
    let async_html = async_out.into_string().unwrap();
    let async_obs = async_tr.state.lock().unwrap().obs_requests.clone();

    for (mode, rep, html, obs_reqs) in [
        ("sync", sync_rep, sync_html, sync_obs),
        ("async", async_rep, async_html, async_obs),
    ] {
        assert!(
            html.contains("<span class=\"f2-a\">a1</span>"),
            "{mode}: final DOM must have a1"
        );
        assert!(
            html.contains("<span class=\"f2-b\">b1</span>"),
            "{mode}: final DOM must have b1"
        );
        assert!(
            html.contains("<span class=\"f2-obs\">obs-a1-b1</span>"),
            "{mode}: final DOM must have obs-a1-b1"
        );
        assert!(
            obs_reqs
                .iter()
                .any(|v| v["a"] == "a1" && v["b"] == "init-b"),
            "{mode}: intermediate (a1, init-b) must be observed as an outbound request: {obs_reqs:?}"
        );
        assert!(
            obs_reqs.iter().any(|v| v["a"] == "a1" && v["b"] == "b1"),
            "{mode}: final (a1, b1) must be observed as an outbound request: {obs_reqs:?}"
        );
        assert!(
            rep.queries_cancelled >= 2,
            "{mode}: intermediate obs queries must be cancelled on each distinct writer update (got {})",
            rep.queries_cancelled
        );

        let replays = extract_per_actor_replays(&html);
        let r2 = replays["a2"]["entries"].as_array().unwrap();
        let store_updates: Vec<&Value> =
            r2.iter().filter(|e| e["kind"] == "store_update").collect();
        assert_eq!(
            store_updates.len(),
            2,
            "{mode}: reader must receive exactly 2 store updates: {r2:?}"
        );
        assert_eq!(store_updates[0]["field"], "a");
        assert_eq!(store_updates[0]["tx_id"], 1);
        assert_eq!(store_updates[1]["field"], "b");
        assert_eq!(store_updates[1]["tx_id"], 1);
        let b0 = store_updates[0]["relay_batch"]
            .as_u64()
            .expect("first update must have positive relay_batch");
        let b1 = store_updates[1]["relay_batch"]
            .as_u64()
            .expect("second update must have positive relay_batch");
        assert!(
            b0 > 0 && b1 > 0 && b0 != b1,
            "{mode}: distinct positive relay_batch required (got {b0}, {b1})"
        );

        let final_obs = r2
            .iter()
            .find(|e| e["op"] == "load_obs" && e["kind"] == "ok")
            .expect("final load_obs replay entry");
        assert_eq!(
            final_obs["effect_id"], 3,
            "{mode}: final load_obs effect_id must be 3 (proving 2 distinct reconciliations): {r2:?}"
        );
    }

    // 3. Static prerender (`prerender_route`) with two `history_watch` writers each emitting `tx_id = 1`:
    let mut pre_bundle = bundle.clone();
    pre_bundle.manifest.host_ops.insert(
        "watch_route".to_owned(),
        wodget::wasm::HostOpConfig {
            adapter: "history_watch".to_owned(),
            kind: "stream".to_owned(),
            configuration: Some(json!({ "routes": [{ "pattern": "/go/:slug" }] })),
        },
    );
    pre_bundle.manifest.actor_host_ops = vec![
        vec!["watch_route".to_owned()],
        vec!["watch_route".to_owned()],
        vec![],
    ];
    let make_hw_writer = |name: &str, cap: &str, field: &str, val: &str| Program {
        operations: vec![OperationSpec {
            name: "watch_route".to_owned(),
            kind: actor_wasm_runtime::ir_bin::OP_STREAM,
            invalidates: vec![],
            output_type: None,
            item_type: None,
        }],
        data_stores: vec![DataStore {
            name: "shared".to_owned(),
            fields: vec![
                (
                    "a".to_owned(),
                    actor_wasm_runtime::value::Value::Text("init-a".to_owned()),
                ),
                (
                    "b".to_owned(),
                    actor_wasm_runtime::value::Value::Text("init-b".to_owned()),
                ),
            ],
        }],
        capabilities: vec![(cap.to_owned(), "shared".to_owned(), field.to_owned())],
        actors: vec![Actor {
            name: name.to_owned(),
            reads: vec!["shared".to_owned()],
            uses: vec!["watch_route".to_owned(), cap.to_owned()],
            state: vec![],
            scope_fields: vec![],
            derived: vec![],
            resources: vec![Resource {
                name: "route".to_owned(),
                operation: "watch_route".to_owned(),
                op_kind: actor_wasm_runtime::ir_bin::OP_STREAM,
                query: None,
                argument: Expr::Record(vec![]),
                when: None,
                watch: None,
                ready: Some("on_route".to_owned()),
                family: None,
                cursor: None,
                cache: None,
                data_parents: vec![],
            }],
            resource_order: vec!["route".to_owned()],
            interactions: vec![],
            actions: vec![Action {
                name: "on_route".to_owned(),
                scope: None,
                concurrency: CONC_DROP,
                lifetime: LIFE_ACTOR,
                params: vec![],
                body: vec![Stmt::Invoke {
                    capability: cap.to_owned(),
                    store: "shared".to_owned(),
                    field: field.to_owned(),
                    argument: Expr::Literal(actor_wasm_runtime::value::Value::Text(val.to_owned())),
                }],
            }],
            view: vec![],
            headless: true,
            surfaces: vec![],
        }],
        ..Program::default()
    };
    for (file, prog) in [
        (
            "actor-0.wir",
            make_hw_writer("writer_a", "set_a", "a", "a1"),
        ),
        (
            "actor-1.wir",
            make_hw_writer("writer_b", "set_b", "b", "b1"),
        ),
    ] {
        let bytes = encode_program(&prog);
        pre_bundle.manifest.artifacts.insert(
            file.to_owned(),
            ArtifactDigest {
                bytes: bytes.len(),
                sha256: sha256_hex_bytes(&bytes),
            },
        );
        pre_bundle.assets.insert(
            file.to_owned(),
            ServedAsset {
                bytes,
                mime: "application/octet-stream".to_owned(),
            },
        );
    }
    let pre = prerender_route(
        &pre_bundle,
        &SsrRequest::new("/go/ok", "").with_dom_prefix("wm-f2-pre"),
    )
    .expect("f2 prerender_route");
    let pre_r2: Value = serde_json::from_str(&pre.per_actor_replay_json[&2]).unwrap();
    let pre_entries = pre_r2["entries"].as_array().unwrap();
    assert_eq!(pre_entries.len(), 2);
    assert_eq!(pre_entries[0]["tx_id"], 1);
    assert_eq!(pre_entries[1]["tx_id"], 1);
    let pb0 = pre_entries[0]["relay_batch"].as_u64().unwrap();
    let pb1 = pre_entries[1]["relay_batch"].as_u64().unwrap();
    assert!(
        pb0 > 0 && pb1 > 0 && pb0 != pb1,
        "prerender static replay must assign distinct positive relay_batch IDs ({pb0}, {pb1})"
    );
}

#[test]
fn remediation_f5_exact_first_byte_replay_limits_sync_async_and_prerender() {
    let bundle = compile_option_b_ssr_bundle(
        MULTI_ACTOR_OPTION_B_SOURCE,
        MULTI_ACTOR_OPTION_B_POLICY,
        "f5-exact-limits",
    );
    let dom_prefix = "wm-f5-exact";

    // Measure exact empty framing bytes (`min`) by rendering with DeferringSsrTransport (0 entries).
    let defer_transport = Arc::new(wodget_ssr::DeferringSsrTransport);
    let mut empty_out = Vec::new();
    stream_page(
        &bundle,
        &SsrRequest::new("/", "").with_dom_prefix(dom_prefix),
        &mut InProcessActorEngine::new(),
        &mut InProcessBrokerEngine::new(),
        Arc::clone(&defer_transport),
        &mut empty_out,
    )
    .expect("reference empty framing run");
    let min_bytes = total_per_actor_replay_script_bytes(&String::from_utf8(empty_out).unwrap());
    assert!(min_bytes > 200, "4 actors must have non-zero base framing");

    struct CountTransport(Arc<AtomicUsize>);
    impl SsrTransport for CountTransport {
        fn execute_query(&self, req: &SsrQueryRequest) -> SsrQueryOutcome {
            self.0.fetch_add(1, Ordering::SeqCst);
            match req.path.as_str() {
                "/api/boot" => SsrQueryOutcome::OkJson(r#"{"theme":"solar","count":7}"#.to_owned()),
                "/api/notes/list" => {
                    SsrQueryOutcome::OkJson(r#"{"items":["x"],"version":1}"#.to_owned())
                }
                _ => SsrQueryOutcome::Defer,
            }
        }
    }

    // 1. `max_ssr_replay_bytes` = `0` and `min - 1`:
    //    BOTH sync AND async MUST reject cleanly BEFORE writing any shell bytes or dispatching queries!
    for limit in [0usize, min_bytes - 1] {
        let sync_calls = Arc::new(AtomicUsize::new(0));
        let mut sync_out = Vec::new();
        let sync_err = stream_page(
            &bundle,
            &SsrRequest::new("/", "")
                .with_dom_prefix(dom_prefix)
                .with_resource_admission(
                    SsrResourceAdmission::new().with_max_ssr_replay_bytes(limit),
                ),
            &mut InProcessActorEngine::new(),
            &mut InProcessBrokerEngine::new(),
            Arc::new(CountTransport(Arc::clone(&sync_calls))),
            &mut sync_out,
        )
        .expect_err(&format!(
            "sync must reject limit={limit} < min_bytes={min_bytes}"
        ));
        assert_eq!(sync_err.kind(), std::io::ErrorKind::InvalidInput);
        assert!(sync_err.to_string().contains("SSR_REPLAY_BUDGET_EXCEEDED"));
        assert!(
            sync_out.is_empty(),
            "sync must write ZERO bytes before rejecting limit={limit}"
        );
        assert_eq!(sync_calls.load(Ordering::SeqCst), 0);

        let async_calls = Arc::new(AtomicUsize::new(0));
        let mut async_out = VecAsyncOutput::new();
        let async_err = block_on_std(stream_page_async(
            &bundle,
            &AsyncSsrRequest::new("/", "")
                .with_dom_prefix(dom_prefix)
                .with_resource_admission(
                    SsrResourceAdmission::new().with_max_ssr_replay_bytes(limit),
                ),
            Arc::new(SyncTransportAdapter::new(Arc::new(CountTransport(
                Arc::clone(&async_calls),
            )))),
            &mut async_out,
        ))
        .expect_err(&format!(
            "async must reject limit={limit} < min_bytes={min_bytes}"
        ));
        assert_eq!(async_err.kind(), std::io::ErrorKind::InvalidInput);
        assert!(async_err.to_string().contains("SSR_REPLAY_BUDGET_EXCEEDED"));
        assert!(
            async_out.bytes().is_empty(),
            "async must write ZERO bytes before rejecting limit={limit}"
        );
        assert_eq!(async_calls.load(Ordering::SeqCst), 0);
    }

    // 2. `max_ssr_replay_bytes` = `min` and `min + 1`:
    //    BOTH sync and async succeed, deferring queries cleanly and emitting exact `min` bytes!
    for limit in [min_bytes, min_bytes + 1] {
        let mut sync_out = Vec::new();
        let sync_rep = stream_page(
            &bundle,
            &SsrRequest::new("/", "")
                .with_dom_prefix(dom_prefix)
                .with_deadline_ms(1_500)
                .with_resource_admission(
                    SsrResourceAdmission::new().with_max_ssr_replay_bytes(limit),
                ),
            &mut InProcessActorEngine::new(),
            &mut InProcessBrokerEngine::new(),
            Arc::new(DifferentialTransport {
                notes_version: AtomicUsize::new(0),
            }),
            &mut sync_out,
        )
        .expect("sync at min/min+1 must succeed");
        let sync_bytes = total_per_actor_replay_script_bytes(&String::from_utf8(sync_out).unwrap());
        assert_eq!(sync_bytes, min_bytes);
        assert!(sync_bytes <= limit);
        assert_eq!(sync_rep.replay_entries_emitted, 0);

        let mut async_out = VecAsyncOutput::new();
        let async_rep = block_on_std(stream_page_async(
            &bundle,
            &AsyncSsrRequest::new("/", "")
                .with_dom_prefix(dom_prefix)
                .with_deadline_ms(1_500)
                .with_resource_admission(
                    SsrResourceAdmission::new().with_max_ssr_replay_bytes(limit),
                ),
            Arc::new(SyncTransportAdapter::new(Arc::new(DifferentialTransport {
                notes_version: AtomicUsize::new(0),
            }))),
            &mut async_out,
        ))
        .expect("async at min/min+1 must succeed");
        let async_bytes = total_per_actor_replay_script_bytes(&async_out.into_string().unwrap());
        assert_eq!(async_bytes, min_bytes);
        assert!(async_bytes <= limit);
        assert_eq!(async_rep.replay_entries_emitted, 0);
    }

    // 3. Exact populated limits (`exact - 1`, `exact`, `exact + 1`):
    let mut full_out = Vec::new();
    stream_page(
        &bundle,
        &SsrRequest::new("/", "")
            .with_dom_prefix(dom_prefix)
            .with_deadline_ms(1_500),
        &mut InProcessActorEngine::new(),
        &mut InProcessBrokerEngine::new(),
        Arc::new(DifferentialTransport {
            notes_version: AtomicUsize::new(0),
        }),
        &mut full_out,
    )
    .expect("full populated ref run");
    let exact_bytes = total_per_actor_replay_script_bytes(&String::from_utf8(full_out).unwrap());
    assert!(exact_bytes > min_bytes);

    for limit in [exact_bytes - 1, exact_bytes, exact_bytes + 1] {
        let mut sync_out = Vec::new();
        let sync_rep = stream_page(
            &bundle,
            &SsrRequest::new("/", "")
                .with_dom_prefix(dom_prefix)
                .with_deadline_ms(1_500)
                .with_resource_admission(
                    SsrResourceAdmission::new().with_max_ssr_replay_bytes(limit),
                ),
            &mut InProcessActorEngine::new(),
            &mut InProcessBrokerEngine::new(),
            Arc::new(DifferentialTransport {
                notes_version: AtomicUsize::new(0),
            }),
            &mut sync_out,
        )
        .expect("sync exact populated boundary");
        let sync_bytes = total_per_actor_replay_script_bytes(&String::from_utf8(sync_out).unwrap());

        let mut async_out = VecAsyncOutput::new();
        let async_rep = block_on_std(stream_page_async(
            &bundle,
            &AsyncSsrRequest::new("/", "")
                .with_dom_prefix(dom_prefix)
                .with_deadline_ms(1_500)
                .with_resource_admission(
                    SsrResourceAdmission::new().with_max_ssr_replay_bytes(limit),
                ),
            Arc::new(SyncTransportAdapter::new(Arc::new(DifferentialTransport {
                notes_version: AtomicUsize::new(0),
            }))),
            &mut async_out,
        ))
        .expect("async exact populated boundary");
        let async_bytes = total_per_actor_replay_script_bytes(&async_out.into_string().unwrap());

        assert!(sync_bytes <= limit, "sync {sync_bytes} > {limit}");
        assert!(async_bytes <= limit, "async {async_bytes} > {limit}");
        if limit >= exact_bytes {
            assert_eq!(sync_bytes, exact_bytes);
            assert_eq!(async_bytes, exact_bytes);
            assert_eq!(sync_rep.replay_entries_emitted, 2);
            assert_eq!(async_rep.replay_entries_emitted, 2);
        } else {
            assert_eq!(sync_rep.replay_entries_emitted, 1);
            assert_eq!(async_rep.replay_entries_emitted, 1);
        }
    }

    // 4. `prerender_route` MUST NOT charge for omitted empty envelopes!
    let pre_zero = prerender_route(
        &bundle,
        &SsrRequest::new("/", "")
            .with_dom_prefix(dom_prefix)
            .with_resource_admission(SsrResourceAdmission::new().with_max_ssr_replay_bytes(0)),
    )
    .expect("prerender_route with empty replay must succeed at max_ssr_replay_bytes=0");
    assert!(pre_zero.per_actor_replay_json.is_empty());

    let mut pre_bundle = bundle.clone();
    pre_bundle.manifest.host_ops.insert(
        "watch_route".to_owned(),
        wodget::wasm::HostOpConfig {
            adapter: "history_watch".to_owned(),
            kind: "stream".to_owned(),
            configuration: Some(json!({ "routes": [{ "pattern": "/p/:slug" }] })),
        },
    );
    pre_bundle.manifest.actor_host_ops =
        vec![vec!["watch_route".to_owned()], vec![], vec![], vec![]];
    let hw_writer = Program {
        operations: vec![OperationSpec {
            name: "watch_route".to_owned(),
            kind: actor_wasm_runtime::ir_bin::OP_STREAM,
            invalidates: vec![],
            output_type: None,
            item_type: None,
        }],
        data_stores: vec![DataStore {
            name: "shared".to_owned(),
            fields: vec![
                (
                    "theme".to_owned(),
                    actor_wasm_runtime::value::Value::Text("light".to_owned()),
                ),
                (
                    "count".to_owned(),
                    actor_wasm_runtime::value::Value::Num(0.0),
                ),
            ],
        }],
        capabilities: vec![(
            "set_theme".to_owned(),
            "shared".to_owned(),
            "theme".to_owned(),
        )],
        actors: vec![Actor {
            name: "writer".to_owned(),
            reads: vec!["shared".to_owned()],
            uses: vec!["watch_route".to_owned(), "set_theme".to_owned()],
            state: vec![],
            scope_fields: vec![],
            derived: vec![],
            resources: vec![Resource {
                name: "route".to_owned(),
                operation: "watch_route".to_owned(),
                op_kind: actor_wasm_runtime::ir_bin::OP_STREAM,
                query: None,
                argument: Expr::Record(vec![]),
                when: None,
                watch: None,
                ready: Some("on_route".to_owned()),
                family: None,
                cursor: None,
                cache: None,
                data_parents: vec![],
            }],
            resource_order: vec!["route".to_owned()],
            interactions: vec![],
            actions: vec![Action {
                name: "on_route".to_owned(),
                scope: None,
                concurrency: CONC_DROP,
                lifetime: LIFE_ACTOR,
                params: vec![],
                body: vec![Stmt::Invoke {
                    capability: "set_theme".to_owned(),
                    store: "shared".to_owned(),
                    field: "theme".to_owned(),
                    argument: Expr::Literal(actor_wasm_runtime::value::Value::Text(
                        "dark".to_owned(),
                    )),
                }],
            }],
            view: vec![],
            headless: true,
            surfaces: vec![],
        }],
        ..Program::default()
    };
    let hw_bytes = encode_program(&hw_writer);
    pre_bundle.manifest.artifacts.insert(
        "actor-0.wir".to_owned(),
        ArtifactDigest {
            bytes: hw_bytes.len(),
            sha256: sha256_hex_bytes(&hw_bytes),
        },
    );
    pre_bundle.assets.insert(
        "actor-0.wir".to_owned(),
        ServedAsset {
            bytes: hw_bytes,
            mime: "application/octet-stream".to_owned(),
        },
    );

    let full_pre = prerender_route(
        &pre_bundle,
        &SsrRequest::new("/p/hello", "").with_dom_prefix(dom_prefix),
    )
    .expect("full prerender");
    assert!(!full_pre.per_actor_replay_json.contains_key(&2));
    assert!(full_pre.per_actor_replay_json.contains_key(&0));
    assert!(full_pre.per_actor_replay_json.contains_key(&1));
    assert!(full_pre.per_actor_replay_json.contains_key(&3));
    let exact_pre_bytes: usize = full_pre
        .per_actor_replay_json
        .values()
        .map(String::len)
        .sum();
    assert!(exact_pre_bytes > 0);

    let at_exact = prerender_route(
        &pre_bundle,
        &SsrRequest::new("/p/hello", "")
            .with_dom_prefix(dom_prefix)
            .with_resource_admission(
                SsrResourceAdmission::new().with_max_ssr_replay_bytes(exact_pre_bytes),
            ),
    )
    .expect("prerender at exact_pre_bytes");
    let at_exact_bytes: usize = at_exact
        .per_actor_replay_json
        .values()
        .map(String::len)
        .sum();
    assert_eq!(at_exact_bytes, exact_pre_bytes);
    assert_eq!(at_exact.per_actor_replay_json.len(), 3);

    let at_minus_one = prerender_route(
        &pre_bundle,
        &SsrRequest::new("/p/hello", "")
            .with_dom_prefix(dom_prefix)
            .with_resource_admission(
                SsrResourceAdmission::new().with_max_ssr_replay_bytes(exact_pre_bytes - 1),
            ),
    )
    .expect("prerender at exact_pre_bytes - 1");
    let minus_one_bytes: usize = at_minus_one
        .per_actor_replay_json
        .values()
        .map(String::len)
        .sum();
    assert!(minus_one_bytes < exact_pre_bytes);
    assert!(at_minus_one.per_actor_replay_json.len() < 3);

    let at_zero = prerender_route(
        &pre_bundle,
        &SsrRequest::new("/p/hello", "")
            .with_dom_prefix(dom_prefix)
            .with_resource_admission(SsrResourceAdmission::new().with_max_ssr_replay_bytes(0)),
    )
    .expect("prerender at 0");
    assert!(at_zero.per_actor_replay_json.is_empty());
}

#[test]
#[ignore = "requires real Chromium and built actor_wasm_runtime.wasm + actor_wasm_runtime_core.wasm + fetch_broker_wasm.wasm"]
fn real_chromium_remediation_f1_f4_slice_binding_relocation_broker_pins_and_runtime_compat() {
    let chrome = find_chromium().expect("Chromium/Chrome/Edge executable not found");
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let runtime_dir = locate_wasm_runtime_dir(&repo_root);
    let opt_b_bundle = compile_with_runtime(true, &runtime_dir);
    let mut ssr_bundle = SsrBundle::from_wasm_bundle(&opt_b_bundle).expect("Option B SsrBundle");

    let broker_bytes = ssr_bundle.wasm_files["fetch_broker_wasm.wasm"].clone();
    let actor_bytes = ssr_bundle
        .wasm_files
        .get("actor_wasm_runtime.wasm")
        .cloned()
        .unwrap_or_else(|| fs::read(runtime_dir.join("actor_wasm_runtime.wasm")).unwrap());
    ssr_bundle
        .wasm_files
        .entry("actor_wasm_runtime.wasm".to_owned())
        .or_insert_with(|| actor_bytes.clone());
    let mut wrong_same_abi_broker = broker_bytes.clone();
    // Append a valid WASM custom section (id=0, payload_len=5, name_len=3, "tag", '!')
    // so the binary is a valid same-ABI WASM module with identical exports whose SHA-256 differs!
    wrong_same_abi_broker.extend_from_slice(&[0x00, 0x05, 0x03, b't', b'a', b'g', b'!']);

    // Minimal valid WASM module missing `CAP_ISOLATED_BIND` and `actor_bind_isolated_actor`.
    let mut missing_iso_wasm: Vec<u8> = vec![0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00];
    let push_section = |out: &mut Vec<u8>, id: u8, payload: &[u8]| {
        out.push(id);
        let mut n = payload.len();
        loop {
            let mut b = (n & 0x7f) as u8;
            n >>= 7;
            if n != 0 {
                b |= 0x80;
            }
            out.push(b);
            if n == 0 {
                break;
            }
        }
        out.extend_from_slice(payload);
    };
    let push_str = |out: &mut Vec<u8>, s: &str| {
        out.push(s.len() as u8);
        out.extend_from_slice(s.as_bytes());
    };
    push_section(
        &mut missing_iso_wasm,
        1,
        &[2, 0x60, 0, 1, 0x7f, 0x60, 1, 0x7f, 1, 0x7f],
    );
    push_section(&mut missing_iso_wasm, 3, &[4, 0, 0, 0, 1]);
    push_section(&mut missing_iso_wasm, 5, &[1, 0x00, 1]);
    let mut exp = Vec::new();
    let exports: &[(&str, u8, u8)] = &[
        ("memory", 2, 0),
        ("actor_abi_version", 0, 0),
        ("actor_capabilities_flags", 0, 1),
        ("actor_output_ptr", 0, 2),
        ("actor_output_len", 0, 2),
        ("actor_mount", 0, 2),
        ("actor_dispose", 0, 2),
        ("actor_input_ptr", 0, 3),
        ("actor_load_program", 0, 3),
        ("actor_dispatch_event", 0, 3),
        ("actor_deliver_response", 0, 3),
        ("actor_deliver_error", 0, 3),
    ];
    exp.push(exports.len() as u8);
    for &(name, kind, idx) in exports {
        push_str(&mut exp, name);
        exp.push(kind);
        exp.push(idx);
    }
    push_section(&mut missing_iso_wasm, 7, &exp);
    push_section(
        &mut missing_iso_wasm,
        10,
        &[
            4, // 4 functions
            4, 0, 0x41, 1, 0x0b, // i32.const 1
            4, 0, 0x41, 7, 0x0b, // i32.const 7 (missing CAP_ISOLATED_BIND=16)
            4, 0, 0x41, 0, 0x0b, // i32.const 0
            4, 0, 0x41, 0, 0x0b, // i32.const 0
        ],
    );

    let core_wasm_path = runtime_dir.join("actor_wasm_runtime_core.wasm");
    let core_wasm_bytes = fs::read(&core_wasm_path).expect("built actor_wasm_runtime_core.wasm");

    ssr_bundle.assets.insert(
        "relocated/rt/actor.wasm".to_owned(),
        ServedAsset {
            bytes: core_wasm_bytes.clone(),
            mime: "application/wasm".to_owned(),
        },
    );
    ssr_bundle.assets.insert(
        "relocated/rt/broker.wasm".to_owned(),
        ServedAsset {
            bytes: broker_bytes.clone(),
            mime: "application/wasm".to_owned(),
        },
    );
    for i in 0..4 {
        let slice = ssr_bundle.assets[&format!("actor-{i}.wir")].bytes.clone();
        // Served as `.bin` because `http.rs` allowlists `.wir` exclusively from
        // `manifest.runtime.actor_modules` while serving arbitrary non-`.wir`
        // bundle assets with `application/octet-stream`.
        ssr_bundle.assets.insert(
            format!("relocated/slices/a{i}.bin"),
            ServedAsset {
                bytes: slice,
                mime: "application/octet-stream".to_owned(),
            },
        );
    }
    ssr_bundle.assets.insert(
        "bad/wrong_same_abi_broker.wasm".to_owned(),
        ServedAsset {
            bytes: wrong_same_abi_broker,
            mime: "application/wasm".to_owned(),
        },
    );
    ssr_bundle.assets.insert(
        "bad/missing_iso_actor.wasm".to_owned(),
        ServedAsset {
            bytes: missing_iso_wasm.clone(),
            mime: "application/wasm".to_owned(),
        },
    );
    ssr_bundle.assets.insert(
        "bad/core_no_doc.wasm".to_owned(),
        ServedAsset {
            bytes: core_wasm_bytes.clone(),
            mime: "application/wasm".to_owned(),
        },
    );

    let mut swapped_manifest = ssr_bundle.manifest.clone();
    let s0 = ssr_bundle.assets["actor-0.wir"].bytes.clone();
    let s1 = ssr_bundle.assets["actor-1.wir"].bytes.clone();
    ssr_bundle.assets.insert(
        "swapped/actor-0.bin".to_owned(),
        ServedAsset {
            bytes: s1.clone(),
            mime: "application/octet-stream".to_owned(),
        },
    );
    ssr_bundle.assets.insert(
        "swapped/actor-1.bin".to_owned(),
        ServedAsset {
            bytes: s0.clone(),
            mime: "application/octet-stream".to_owned(),
        },
    );
    swapped_manifest.runtime.actor_modules.as_mut().unwrap()[0].wir =
        Some("./swapped/actor-0.bin".to_owned());
    swapped_manifest.runtime.actor_modules.as_mut().unwrap()[1].wir =
        Some("./swapped/actor-1.bin".to_owned());
    swapped_manifest.artifacts.insert(
        "swapped/actor-0.bin".to_owned(),
        ArtifactDigest {
            bytes: s1.len(),
            sha256: sha256_hex_bytes(&s1),
        },
    );
    swapped_manifest.artifacts.insert(
        "swapped/actor-1.bin".to_owned(),
        ArtifactDigest {
            bytes: s0.len(),
            sha256: sha256_hex_bytes(&s0),
        },
    );

    let mut missing_iso_manifest = ssr_bundle.manifest.clone();
    let missing_iso_sha = sha256_hex_bytes(&missing_iso_wasm);
    for m in missing_iso_manifest.runtime.actor_modules.as_mut().unwrap() {
        m.wasm = "./bad/missing_iso_actor.wasm".to_owned();
        m.sha256 = missing_iso_sha.clone();
    }
    missing_iso_manifest.artifacts.insert(
        "bad/missing_iso_actor.wasm".to_owned(),
        ArtifactDigest {
            bytes: missing_iso_wasm.len(),
            sha256: missing_iso_sha,
        },
    );

    let mut core_for_doc_manifest = ssr_bundle.manifest.clone();
    let core_sha = sha256_hex_bytes(&core_wasm_bytes);
    core_for_doc_manifest.runtime_profile = "full".to_owned();
    core_for_doc_manifest.needs_doc_engine = true;
    for m in core_for_doc_manifest
        .runtime
        .actor_modules
        .as_mut()
        .unwrap()
    {
        m.wasm = "./bad/core_no_doc.wasm".to_owned();
        m.sha256 = core_sha.clone();
        if let Some(rc) = m.required_capabilities.as_mut() {
            *rc |= 8u32;
        }
    }
    core_for_doc_manifest.artifacts.insert(
        "bad/core_no_doc.wasm".to_owned(),
        ArtifactDigest {
            bytes: core_wasm_bytes.len(),
            sha256: core_sha,
        },
    );

    for (path, mf) in [
        ("manifests/swapped.json", &swapped_manifest),
        ("manifests/missing-iso.json", &missing_iso_manifest),
        ("manifests/core-for-doc.json", &core_for_doc_manifest),
    ] {
        let raw = serde_json::to_vec(mf).unwrap();
        ssr_bundle.assets.insert(
            path.to_owned(),
            ServedAsset {
                bytes: raw,
                mime: "application/json; charset=utf-8".to_owned(),
            },
        );
    }

    let boot_calls = Arc::new(AtomicUsize::new(0));
    let notes_calls = Arc::new(AtomicUsize::new(0));
    let save_calls = Arc::new(AtomicUsize::new(0));
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind f1/f4 browser port");
    let server = spawn_ssr_server(
        Arc::new(ssr_bundle),
        listener,
        SsrHttpServerConfig::default()
            .with_page_options(wodget_ssr::SsrPageOptions::new().with_autostart(false))
            .with_transport(Arc::new(wodget_ssr::DeferringSsrTransport))
            .with_api_handler(Arc::new(LiveApiHandler {
                boot_calls: Arc::clone(&boot_calls),
                notes_calls: Arc::clone(&notes_calls),
                save_calls: Arc::clone(&save_calls),
            })),
    )
    .expect("spawn f1/f4 server");
    let base_url = server.origin();

    let profile_dir = env::temp_dir().join(format!(
        "wodget-f1-f4-cdp-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&profile_dir).unwrap();

    let mut child = ProcessCommand::new(&chrome)
        .args([
            "--headless=new",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-networking",
            "--disable-sync",
            "--remote-debugging-port=0",
            "--window-size=1280,860",
            &format!("--user-data-dir={}", profile_dir.display()),
            "about:blank",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn Chromium");

    let active_port_file = profile_dir.join("DevToolsActivePort");
    let ws_url = {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if let Ok(raw) = fs::read_to_string(&active_port_file)
                && let Some(port_line) = raw.lines().next()
                && let Ok(cdp_port) = port_line.trim().parse::<u16>()
                && let Ok(targets) = cdp_list_targets(cdp_port)
                && let Some(u) = targets
                    .as_array()
                    .and_then(|arr| arr.iter().find(|t| t["type"] == "page"))
                    .and_then(|t| t["webSocketDebuggerUrl"].as_str())
            {
                break u.to_owned();
            }
            assert!(Instant::now() < deadline, "timed out waiting for CDP");
            thread::sleep(Duration::from_millis(50));
        }
    };

    let mut cdp = CdpClient::connect(&ws_url).expect("connect CDP");
    cdp.call("Page.enable", json!({})).unwrap();
    cdp.call("Runtime.enable", json!({})).unwrap();
    cdp.call("Page.navigate", json!({ "url": format!("{base_url}/") }))
        .unwrap();
    thread::sleep(Duration::from_millis(400));

    let results = cdp
        .eval_promise(
            r#"(async () => {
                const mod = await import('/dom-shell.mjs');
                const baseManifest = await (await fetch('/manifest.json')).json();
                const makeRoot = () => {
                    const el = document.createElement('div');
                    document.body.appendChild(el);
                    return el;
                };
                const expectReject = async (label, env) => {
                    const root = makeRoot();
                    try {
                        await mod.mount(root, env);
                        return { label, rejected: false, childCount: root.childElementCount };
                    } catch (err) {
                        return {
                            label,
                            rejected: true,
                            code: err && err.code || null,
                            message: String(err && err.message || err),
                            childCount: root.childElementCount,
                        };
                    } finally {
                        root.remove();
                    }
                };

                // Case 1: Two different expected slices overridden to ONE URL -> rejected BEFORE any fetch!
                const c1Fetches = [];
                const c1 = await expectReject('conflicting_url', {
                    config: structuredClone(baseManifest),
                    transport: { fetch: (url, opts) => { c1Fetches.push(String(url)); return fetch(url, opts); } },
                    actorWir: { '0': './actor-0.wir', '1': './actor-0.wir' },
                });
                c1.fetchCount = c1Fetches.length;

                // Case 2: Swapped slices with matching file SHA-256 -> rejected by actor_bind_isolated_actor before mount!
                const swappedManifest = await (await fetch('/manifests/swapped.json')).json();
                const c2 = await expectReject('swapped_matching_sha', {
                    config: swappedManifest,
                });

                // Case 3: Same-ABI wrong broker bytes -> rejected by broker pin verification!
                const c3 = await expectReject('same_abi_wrong_broker', {
                    config: structuredClone(baseManifest),
                    brokerWasm: './bad/wrong_same_abi_broker.wasm',
                });

                // Case 4: Opaque precompiled WebAssembly.Module override on pinned broker path -> rejected!
                const brokerRaw = new Uint8Array(await (await fetch('/fetch_broker_wasm.wasm')).arrayBuffer());
                const brokerCompiled = await WebAssembly.compile(brokerRaw);
                const c4 = await expectReject('opaque_precompiled_broker', {
                    config: structuredClone(baseManifest),
                    brokerWasm: brokerCompiled,
                });

                // Case 5: Opaque precompiled WebAssembly.Module override on pinned actor path -> rejected!
                const actorRaw = new Uint8Array(await (await fetch('/actor_wasm_runtime.wasm')).arrayBuffer());
                const actorCompiled = await WebAssembly.compile(actorRaw);
                const c5 = await expectReject('opaque_precompiled_actor', {
                    config: structuredClone(baseManifest),
                    actorWasm: actorCompiled,
                });

                // Case 6: Missing isolation exports (CAP_ISOLATED_BIND / actor_bind_isolated_actor) -> rejected!
                const missingIsoManifest = await (await fetch('/manifests/missing-iso.json')).json();
                const c6 = await expectReject('missing_isolation_exports', {
                    config: missingIsoManifest,
                });

                // Case 7: Wrong core-for-doc runtime (CAP_DOC_ENGINE missing) -> rejected!
                const coreDocManifest = await (await fetch('/manifests/core-for-doc.json')).json();
                const c7 = await expectReject('core_for_doc_missing_cap', {
                    config: coreDocManifest,
                });

                return { c1, c2, c3, c4, c5, c6, c7 };
            })()"#,
        )
        .expect("evaluate Finding 1 & 4 rejection scenarios");

    assert_eq!(
        boot_calls.load(Ordering::SeqCst),
        0,
        "rejected mounts c1..c7 must dispatch ZERO boot API calls"
    );
    assert_eq!(
        notes_calls.load(Ordering::SeqCst),
        0,
        "rejected mounts c1..c7 must dispatch ZERO notes API calls"
    );

    assert_eq!(results["c1"]["rejected"], true, "c1: {results}");
    assert_eq!(results["c1"]["code"], "ACTOR_MODULE_DIGEST_MISMATCH");
    assert_eq!(
        results["c1"]["fetchCount"], 0,
        "conflicting expected digests on one URL must reject BEFORE any fetch"
    );
    assert_eq!(results["c1"]["childCount"], 0);

    assert_eq!(results["c2"]["rejected"], true, "c2: {results}");
    assert_eq!(
        results["c2"]["childCount"], 0,
        "swapped slices with matching SHA-256 must reject before any actor mounts"
    );

    assert_eq!(results["c3"]["rejected"], true, "c3: {results}");
    assert_eq!(results["c3"]["code"], "BROKER_MODULE_DIGEST_MISMATCH");

    assert_eq!(results["c4"]["rejected"], true, "c4: {results}");
    assert_eq!(results["c4"]["code"], "BROKER_MODULE_DIGEST_MISMATCH");

    assert_eq!(results["c5"]["rejected"], true, "c5: {results}");
    assert_eq!(results["c5"]["code"], "ACTOR_MODULE_DIGEST_MISMATCH");

    assert_eq!(results["c6"]["rejected"], true, "c6: {results}");
    assert_eq!(results["c6"]["code"], "RUNTIME_INCOMPATIBLE");

    assert_eq!(results["c7"]["rejected"], true, "c7: {results}");
    assert_eq!(results["c7"]["code"], "RUNTIME_INCOMPATIBLE");

    // Case 8: Valid relocated assets (actorWasm, brokerWasm, actorWir) -> succeeds cleanly!
    let c8 = cdp
        .eval_promise(
            r#"(async () => {
                const mod = await import('/dom-shell.mjs');
                const baseManifest = await (await fetch('/manifest.json')).json();
                const relocRoot = document.createElement('div');
                document.body.appendChild(relocRoot);
                try {
                    const inst = await mod.mount(relocRoot, {
                        config: structuredClone(baseManifest),
                        actorWasm: './relocated/rt/actor.wasm',
                        brokerWasm: './relocated/rt/broker.wasm',
                        actorWir: {
                            '0': './relocated/slices/a0.bin',
                            '1': './relocated/slices/a1.bin',
                            '2': './relocated/slices/a2.bin',
                            '3': './relocated/slices/a3.bin',
                        },
                    });
                    await new Promise(r => setTimeout(r, 250));
                    const out = {
                        ok: true,
                        bystander: relocRoot.querySelector('.bystander-label')?.textContent || null,
                        stats: inst && typeof inst.getStats === 'function' ? inst.getStats() : null,
                    };
                    if (inst && typeof inst.dispose === 'function') inst.dispose();
                    return out;
                } catch (err) {
                    return { ok: false, error: String(err && err.message || err) };
                } finally {
                    relocRoot.remove();
                }
            })()"#,
        )
        .expect("evaluate relocated assets mount");

    assert_eq!(c8["ok"], true, "c8 relocated assets: {c8}");
    assert_eq!(c8["bystander"], "bystander-private-token-991");
    assert_eq!(c8["stats"]["perActorIsolation"], true);
    assert_eq!(c8["stats"]["actorInstanceCount"], 4);

    let _ = child.kill();
    let _ = child.wait();
    drop(server);
    let _ = fs::remove_dir_all(&profile_dir);
    let _ = fs::remove_dir_all(&runtime_dir);
}

#[test]
#[ignore = "requires real Chromium and built actor_wasm_runtime.wasm + fetch_broker_wasm.wasm"]
fn real_chromium_remediation_f2_two_writers_tx_id_1_hydration_exact_parity() {
    let chrome = find_chromium().expect("Chromium/Chrome/Edge executable not found");
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let runtime_dir = locate_wasm_runtime_dir(&repo_root);
    let ssr_bundle = build_f2_two_writers_bundle(Some(&runtime_dir));

    struct HydrateOrderState {
        mid_seen: bool,
        final_seen: bool,
    }
    struct OrderedHydrateSsrTransport {
        state: Mutex<HydrateOrderState>,
        cv: std::sync::Condvar,
    }
    impl SsrTransport for OrderedHydrateSsrTransport {
        fn execute_query(&self, req: &SsrQueryRequest) -> SsrQueryOutcome {
            match req.path.as_str() {
                "/api/w1" => SsrQueryOutcome::OkJson(r#"{"val":"a1"}"#.to_owned()),
                "/api/w2" => {
                    let mut st = self.state.lock().unwrap();
                    let deadline = Instant::now() + Duration::from_millis(500);
                    while !st.mid_seen {
                        let rem = deadline.saturating_duration_since(Instant::now());
                        if rem.is_zero() {
                            break;
                        }
                        let (guard, _) = self.cv.wait_timeout(st, rem).unwrap();
                        st = guard;
                    }
                    SsrQueryOutcome::OkJson(r#"{"val":"b1"}"#.to_owned())
                }
                "/api/obs" => {
                    let parsed: Value = req
                        .body
                        .as_deref()
                        .and_then(|b| serde_json::from_slice(b).ok())
                        .unwrap_or_else(|| json!({}));
                    let a = parsed["a"].as_str().unwrap_or("?");
                    let b = parsed["b"].as_str().unwrap_or("?");
                    let mut st = self.state.lock().unwrap();
                    if a == "a1" && b == "init-b" {
                        st.mid_seen = true;
                        self.cv.notify_all();
                    }
                    if a == "a1" && b == "b1" {
                        st.final_seen = true;
                        self.cv.notify_all();
                        drop(st);
                        return SsrQueryOutcome::OkJson(
                            json!({ "tag": format!("obs-{a}-{b}") }).to_string(),
                        );
                    }
                    let deadline = Instant::now() + Duration::from_millis(500);
                    while !st.final_seen {
                        let rem = deadline.saturating_duration_since(Instant::now());
                        if rem.is_zero() {
                            break;
                        }
                        let (guard, _) = self.cv.wait_timeout(st, rem).unwrap();
                        st = guard;
                    }
                    SsrQueryOutcome::OkJson(json!({ "tag": format!("obs-{a}-{b}") }).to_string())
                }
                other => SsrQueryOutcome::Error {
                    code: "not_found".to_owned(),
                    message: format!("unexpected {other}"),
                },
            }
        }
    }

    struct F2BrowserApi {
        w1_calls: Arc<AtomicUsize>,
        w2_calls: Arc<AtomicUsize>,
        obs_calls: Arc<AtomicUsize>,
    }
    impl HttpApiHandler for F2BrowserApi {
        fn handle(
            &self,
            method: &str,
            path: &str,
            _query: &str,
            _body: &[u8],
        ) -> Option<ApiResponse> {
            match (method, path) {
                ("POST" | "GET", "/api/w1") => {
                    self.w1_calls.fetch_add(1, Ordering::SeqCst);
                    Some(ApiResponse::json_ok(r#"{"val":"a1"}"#))
                }
                ("POST" | "GET", "/api/w2") => {
                    self.w2_calls.fetch_add(1, Ordering::SeqCst);
                    Some(ApiResponse::json_ok(r#"{"val":"b1"}"#))
                }
                ("POST" | "GET", "/api/obs") => {
                    self.obs_calls.fetch_add(1, Ordering::SeqCst);
                    Some(ApiResponse::json_ok(r#"{"tag":"browser-refetched"}"#))
                }
                _ => None,
            }
        }
    }

    let w1_calls = Arc::new(AtomicUsize::new(0));
    let w2_calls = Arc::new(AtomicUsize::new(0));
    let obs_calls = Arc::new(AtomicUsize::new(0));
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind f2 browser port");
    let server = spawn_ssr_server(
        Arc::new(ssr_bundle),
        listener,
        SsrHttpServerConfig::from(SsrServerOptions::static_only(3_000))
            .with_transport(Arc::new(OrderedHydrateSsrTransport {
                state: Mutex::new(HydrateOrderState {
                    mid_seen: false,
                    final_seen: false,
                }),
                cv: std::sync::Condvar::new(),
            }))
            .with_api_handler(Arc::new(F2BrowserApi {
                w1_calls: Arc::clone(&w1_calls),
                w2_calls: Arc::clone(&w2_calls),
                obs_calls: Arc::clone(&obs_calls),
            })),
    )
    .expect("spawn f2 SSR server");
    let base_url = server.origin();

    let profile_dir = env::temp_dir().join(format!(
        "wodget-f2-hydrate-cdp-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&profile_dir).unwrap();

    let mut child = ProcessCommand::new(&chrome)
        .args([
            "--headless=new",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-networking",
            "--disable-sync",
            "--remote-debugging-port=0",
            "--window-size=1280,860",
            &format!("--user-data-dir={}", profile_dir.display()),
            "about:blank",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn Chromium");

    let active_port_file = profile_dir.join("DevToolsActivePort");
    let ws_url = {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if let Ok(raw) = fs::read_to_string(&active_port_file)
                && let Some(port_line) = raw.lines().next()
                && let Ok(cdp_port) = port_line.trim().parse::<u16>()
                && let Ok(targets) = cdp_list_targets(cdp_port)
                && let Some(u) = targets
                    .as_array()
                    .and_then(|arr| arr.iter().find(|t| t["type"] == "page"))
                    .and_then(|t| t["webSocketDebuggerUrl"].as_str())
            {
                break u.to_owned();
            }
            assert!(Instant::now() < deadline, "timed out waiting for CDP");
            thread::sleep(Duration::from_millis(50));
        }
    };

    let mut cdp = CdpClient::connect(&ws_url).expect("connect CDP");
    cdp.call("Page.enable", json!({})).unwrap();
    cdp.call("Runtime.enable", json!({})).unwrap();
    cdp.call("Page.navigate", json!({ "url": format!("{base_url}/") }))
        .unwrap();

    let hydrated = cdp
        .eval_promise(
            r#"(async () => {
                const deadline = Date.now() + 8000;
                while (Date.now() < deadline) {
                    if (document.documentElement.dataset.ready === 'true') {
                        const a2Script = document.querySelector('script[data-wodget-replay="a2"]');
                        return {
                            ok: true,
                            a: document.querySelector('.f2-a')?.textContent,
                            b: document.querySelector('.f2-b')?.textContent,
                            obs: document.querySelector('.f2-obs')?.textContent,
                            a2Replay: a2Script ? JSON.parse(a2Script.textContent || '{}') : null,
                            stats: window.__WODGET_WASM__ ? window.__WODGET_WASM__.getStats() : null,
                        };
                    }
                    await new Promise(r => setTimeout(r, 30));
                }
                return { ok: false };
            })()"#,
        )
        .expect("evaluate f2 two-writer hydration");

    assert_eq!(
        hydrated["ok"], true,
        "f2 page failed to hydrate: {hydrated}"
    );
    assert_eq!(hydrated["a"], "a1");
    assert_eq!(hydrated["b"], "b1");
    assert_eq!(hydrated["obs"], "obs-a1-b1");
    assert_eq!(hydrated["stats"]["hydrated"], true);
    assert_eq!(
        hydrated["stats"]["hydrationFallback"], false,
        "distinct writer tx_id=1 deliveries must NOT coalesce into 1 reconciliation and trigger HydrationMismatchError fallback: {hydrated}"
    );
    assert_eq!(
        w1_calls.load(Ordering::SeqCst),
        0,
        "hydrated writer_a must not refetch"
    );
    assert_eq!(
        w2_calls.load(Ordering::SeqCst),
        0,
        "hydrated writer_b must not refetch"
    );
    assert_eq!(
        obs_calls.load(Ordering::SeqCst),
        0,
        "hydrated reader must not refetch /api/obs (exact effect_id=3 parity!)"
    );
    let a2_entries = hydrated["a2Replay"]["entries"]
        .as_array()
        .expect("a2Replay.entries array");
    let a2_updates: Vec<&Value> = a2_entries
        .iter()
        .filter(|e| e["kind"] == "store_update")
        .collect();
    assert_eq!(a2_updates.len(), 2, "a2Replay updates: {a2_entries:?}");
    assert_eq!(a2_updates[0]["tx_id"], 1);
    assert_eq!(a2_updates[1]["tx_id"], 1);
    let rb0 = a2_updates[0]["relay_batch"].as_u64().unwrap();
    let rb1 = a2_updates[1]["relay_batch"].as_u64().unwrap();
    assert!(rb0 > 0 && rb1 > 0 && rb0 != rb1);
    let final_obs = a2_entries
        .iter()
        .find(|e| e["op"] == "load_obs" && e["kind"] == "ok")
        .expect("final load_obs replay entry");
    assert_eq!(final_obs["effect_id"], 3);
    assert!(
        cdp.console_errors.is_empty(),
        "unexpected console errors: {:?}",
        cdp.console_errors
    );

    let _ = child.kill();
    let _ = child.wait();
    drop(server);
    let _ = fs::remove_dir_all(&profile_dir);
    let _ = fs::remove_dir_all(&runtime_dir);
}

#[test]
fn remediation_f7_ssr_interleaved_writers_cancellation_and_fault_scaling() {
    // End-to-end SSR test for Finding 7 complementing the deterministic unit-level
    // `RelayWorkCounters` linear scaling tests in `stream.rs`:
    // exercises interleaved multi-writer transactions, dense declared/approved grants,
    // cancellation, and reader fault retirement across both sync and async SSR.
    let mut bundle = build_f2_two_writers_bundle(None);

    // Pad `declared_writes` and `approved_writes` with 256 extra distinct synthetic grants
    // BEFORE the real writer grants to exercise O(1) indexed grant lookup over dense tables.
    if let Some(relays) = bundle.manifest.relays.as_mut() {
        let mut padded_declared = Vec::with_capacity(256 + relays.declared_writes.len());
        let mut padded_approved = Vec::with_capacity(256 + relays.approved_writes.len());
        for i in 0..256usize {
            let synthetic = wodget::wasm::RelayStoreWriteGrant {
                writer_actor: 0,
                cap_id: 10_000 + i,
                store_id: 0,
                field_id: 0,
            };
            padded_declared.push(synthetic.clone());
            padded_approved.push(synthetic);
        }
        padded_declared.extend(relays.declared_writes.iter().cloned());
        padded_approved.extend(relays.approved_writes.iter().cloned());
        relays.declared_writes = padded_declared;
        relays.approved_writes = padded_approved;
    }
    bundle.manifest_json = serde_json::to_string_pretty(&bundle.manifest).unwrap();

    struct F7Transport {
        fault_reader: bool,
    }
    impl SsrTransport for F7Transport {
        fn execute_query(&self, req: &SsrQueryRequest) -> SsrQueryOutcome {
            match req.path.as_str() {
                "/api/w1" => SsrQueryOutcome::OkJson(r#"{"val":"a1"}"#.to_owned()),
                "/api/w2" => SsrQueryOutcome::OkJson(r#"{"val":"b1"}"#.to_owned()),
                "/api/obs" => {
                    if self.fault_reader {
                        // Oversized invalid/corrupt payload or transport error on reader does not
                        // poison sibling writers or leak queued work.
                        SsrQueryOutcome::Error {
                            code: "reader_fault".to_owned(),
                            message: "synthetic reader fault".to_owned(),
                        }
                    } else {
                        let parsed: Value = req
                            .body
                            .as_deref()
                            .and_then(|b| serde_json::from_slice(b).ok())
                            .unwrap_or_else(|| json!({}));
                        let a = parsed["a"].as_str().unwrap_or("?");
                        let b = parsed["b"].as_str().unwrap_or("?");
                        SsrQueryOutcome::OkJson(json!({ "tag": format!("ok-{a}-{b}") }).to_string())
                    }
                }
                _ => SsrQueryOutcome::Defer,
            }
        }
    }

    // 1. Healthy interleaved writers with 258-entry dense grant tables: sync & async parity.
    let mut sync_out = Vec::new();
    let sync_rep = stream_page(
        &bundle,
        &SsrRequest::new("/", "")
            .with_dom_prefix("wm-f7-sync")
            .with_deadline_ms(3_000),
        &mut InProcessActorEngine::new(),
        &mut InProcessBrokerEngine::new(),
        Arc::new(F7Transport {
            fault_reader: false,
        }),
        &mut sync_out,
    )
    .expect("f7 sync dense grants");
    let sync_html = String::from_utf8(sync_out).unwrap();
    assert!(sync_html.contains("<span class=\"f2-obs\">ok-a1-b1</span>"));

    let mut async_out = VecAsyncOutput::new();
    let async_rep = block_on_std(stream_page_async(
        &bundle,
        &AsyncSsrRequest::new("/", "")
            .with_dom_prefix("wm-f7-async")
            .with_deadline_ms(3_000),
        Arc::new(SyncTransportAdapter::new(Arc::new(F7Transport {
            fault_reader: false,
        }))),
        &mut async_out,
    ))
    .expect("f7 async dense grants");
    let async_html = async_out.into_string().unwrap();
    assert!(async_html.contains("<span class=\"f2-obs\">ok-a1-b1</span>"));
    assert_eq!(sync_rep.queries_deferred, 0);
    assert_eq!(async_rep.queries_deferred, 0);

    // 2. Reader error / fault path with dense grants completes cleanly with zero panic or hang.
    let mut fault_sync_out = Vec::new();
    let _ = stream_page(
        &bundle,
        &SsrRequest::new("/", "")
            .with_dom_prefix("wm-f7-fault-sync")
            .with_deadline_ms(3_000),
        &mut InProcessActorEngine::new(),
        &mut InProcessBrokerEngine::new(),
        Arc::new(F7Transport { fault_reader: true }),
        &mut fault_sync_out,
    )
    .expect("f7 fault sync");
    let mut fault_async_out = VecAsyncOutput::new();
    let _ = block_on_std(stream_page_async(
        &bundle,
        &AsyncSsrRequest::new("/", "")
            .with_dom_prefix("wm-f7-fault-async")
            .with_deadline_ms(3_000),
        Arc::new(SyncTransportAdapter::new(Arc::new(F7Transport {
            fault_reader: true,
        }))),
        &mut fault_async_out,
    ))
    .expect("f7 fault async");
    assert!(!fault_sync_out.is_empty());
    assert!(!fault_async_out.bytes().is_empty());
}

#[test]
fn p2_ssr_read_grant_admission_scales_logarithmically_with_dense_approved_reads() {
    use wodget::wasm::RelayStoreReadGrant;

    let ceil_log2_plus_1 = |g: usize| -> usize {
        if g == 0 {
            0
        } else {
            (usize::BITS - g.leading_zeros()) as usize
        }
    };

    struct DenseReadsTransport;
    impl SsrTransport for DenseReadsTransport {
        fn execute_query(&self, req: &SsrQueryRequest) -> SsrQueryOutcome {
            match req.path.as_str() {
                "/api/w1" => SsrQueryOutcome::OkJson(r#"{"val":"a1"}"#.to_owned()),
                "/api/w2" => SsrQueryOutcome::OkJson(r#"{"val":"b1"}"#.to_owned()),
                "/api/obs" => {
                    let parsed: Value = req
                        .body
                        .as_deref()
                        .and_then(|b| serde_json::from_slice(b).ok())
                        .unwrap_or_else(|| json!({}));
                    let a = parsed["a"].as_str().unwrap_or("?");
                    let b = parsed["b"].as_str().unwrap_or("?");
                    SsrQueryOutcome::OkJson(json!({ "tag": format!("dense-{a}-{b}") }).to_string())
                }
                _ => SsrQueryOutcome::Defer,
            }
        }
    }

    let mut max_cmp_by_g = BTreeMap::new();
    for g in [64usize, 512usize, 1024usize] {
        let mut bundle = build_f2_two_writers_bundle(None);
        let relays = bundle
            .manifest
            .relays
            .as_mut()
            .expect("f2 bundle must carry relays");
        let existing_count = relays.approved_reads.len();
        assert!(existing_count > 0 && existing_count < g);

        // Pad `approved_reads` in unsorted order with synthetic high-numbered
        // `(reader_actor, store_id)` grants (plus duplicates) so total unique
        // grants == `g`, while keeping actor 2's real read grant intact and
        // NEVER granting unauthorized synthetic reader 99_999.
        let extra = g - existing_count;
        let mut padded = Vec::with_capacity(g + 8);
        for i in (0..extra).rev() {
            let grant = RelayStoreReadGrant {
                reader_actor: 100 + (i / 16),
                store_id: (i % 16) * 2 + 2,
            };
            padded.push(grant.clone());
            if i % 13 == 0 {
                padded.push(grant);
            }
        }
        padded.extend(relays.approved_reads.iter().cloned());
        relays.approved_reads = padded;
        bundle.manifest_json = serde_json::to_string_pretty(&bundle.manifest).unwrap();

        // Verify sorted binary search exact equivalence + O(log G) comparisons on this manifest.
        let mut sorted_pairs: Vec<(usize, usize)> = bundle
            .manifest
            .relays
            .as_ref()
            .unwrap()
            .approved_reads
            .iter()
            .map(|r| (r.reader_actor, r.store_id))
            .collect();
        sorted_pairs.sort_unstable();
        sorted_pairs.dedup();
        assert_eq!(sorted_pairs.len(), g);
        assert!(is_sorted_read_grants_exec(&sorted_pairs));

        let bound = ceil_log2_plus_1(g);
        let mut worst = 0usize;
        for &(reader, store) in &sorted_pairs {
            let linear = admit_ssr_replay_store_entry(true, reader, store, &sorted_pairs);
            let (admitted, cmp) =
                admit_ssr_replay_store_entry_sorted_counted(true, reader, store, &sorted_pairs);
            assert!(linear && admitted);
            assert!(cmp >= 1 && cmp <= bound);
            worst = worst.max(cmp);
        }
        for unauthorized in [(99_999usize, 0usize), (100, 1), (100, 3)] {
            let linear =
                admit_ssr_replay_store_entry(true, unauthorized.0, unauthorized.1, &sorted_pairs);
            let (admitted, cmp) = admit_ssr_replay_store_entry_sorted_counted(
                true,
                unauthorized.0,
                unauthorized.1,
                &sorted_pairs,
            );
            assert!(!linear && !admitted);
            assert!(cmp >= 1 && cmp <= bound);
            worst = worst.max(cmp);
        }
        max_cmp_by_g.insert(g, worst);

        // End-to-end sync + async SSR parity with dense `approved_reads` table.
        let mut sync_out = Vec::new();
        let sync_rep = stream_page(
            &bundle,
            &SsrRequest::new("/", "")
                .with_dom_prefix(format!("wm-p2-sync-{g}"))
                .with_deadline_ms(3_000),
            &mut InProcessActorEngine::new(),
            &mut InProcessBrokerEngine::new(),
            Arc::new(DenseReadsTransport),
            &mut sync_out,
        )
        .expect("p2 dense approved_reads sync SSR");
        let sync_html = String::from_utf8(sync_out).unwrap();
        assert!(sync_html.contains("<span class=\"f2-obs\">dense-a1-b1</span>"));
        assert_eq!(sync_rep.queries_deferred, 0);

        let mut async_out = VecAsyncOutput::new();
        let async_rep = block_on_std(stream_page_async(
            &bundle,
            &AsyncSsrRequest::new("/", "")
                .with_dom_prefix(format!("wm-p2-async-{g}"))
                .with_deadline_ms(3_000),
            Arc::new(SyncTransportAdapter::new(Arc::new(DenseReadsTransport))),
            &mut async_out,
        ))
        .expect("p2 dense approved_reads async SSR");
        let async_html = async_out.into_string().unwrap();
        assert!(async_html.contains("<span class=\"f2-obs\">dense-a1-b1</span>"));
        assert_eq!(async_rep.queries_deferred, 0);
    }

    assert!(max_cmp_by_g[&64] <= 7);
    assert!(max_cmp_by_g[&512] <= 10);
    assert!(max_cmp_by_g[&1024] <= 11);
    assert!(max_cmp_by_g[&1024] < max_cmp_by_g[&64] * 2);
}

// ============================================================================
// Phase 4.5 F6 — Behavioral Receipt Coverage (F1, F2, F5, F6) in Real Chromium
// ============================================================================

const F6_F1_APP_SOURCE: &str = r#"
app "F6 F1 Strict Prerequisite App" {
  layout shell;

  record Empty {}
  record PingRes { ok: bool; label: text; }

  capability load_ping query(Empty) -> PingRes;

  actor main {
    uses load_ping;
    resource ping: PingRes = load_ping(Empty {});

    view {
      <section class="f1-box">
        <span class="f1-label">{#if has_value(ping.data)}{value_or(ping.data, PingRes { ok: false, label: "" }).label}{:else}loading{/if}</span>
      </section>
    }
  }
}
"#;

const F6_F1_APP_POLICY: &str = r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {
    "Empty": {},
    "PingRes": { "ok": "bool", "label": "text" }
  },
  "providers": {
    "ping_api": { "transport": "json", "path": "/api/f1-ping" }
  },
  "operations": {
    "load_ping": {
      "kind": "query",
      "input": { "record": "Empty" },
      "output": { "record": "PingRes" },
      "binding": "ping_api"
    }
  },
  "actors": {
    "main": { "reads": [], "uses": ["load_ping"] }
  }
}"#;

const F6_F2_FOCUS_APP_SOURCE: &str = r#"
app "F6 F2 Focus-On-Mount Guard App" {
  layout shell;

  record Empty {}
  record GreetRes { label: text; }
  record FocusAuditReq { seq: number; }
  record FocusAuditRes { ack: text; }

  capability load_greeting query(Empty) -> GreetRes;
  capability audit_focus mutation(FocusAuditReq) -> FocusAuditRes;

  actor focus_panel {
    uses load_greeting, audit_focus;
    state focus_events: number = 0;
    state focus_ack: text = "idle";
    state manual_clicks: number = 0;
    resource greeting: GreetRes = load_greeting(Empty {});

    action on_focus_change(within: bool) {
      if (within) {
        set focus_events = focus_events + 1;
        let res = await audit_focus(FocusAuditReq { seq: focus_events });
        set focus_ack = res.ack;
      }
    }

    action manual_bump() {
      set manual_clicks = manual_clicks + 1;
    }

    view {
      <section class="focus-zone" on:focuswithin={on_focus_change(event.within)}>
        <span class="greet-text">{#if has_value(greeting.data)}{value_or(greeting.data, GreetRes { label: "" }).label}{:else}loading{/if}</span>
        <span class="focus-count">{focus_events}</span>
        <span class="focus-ack">{focus_ack}</span>
        <span class="manual-count">{manual_clicks}</span>
        <button type="button" class="autofocus-target" focus-on-mount="true">Auto Focus Target</button>
        <button type="button" class="manual-btn" on:click={manual_bump()}>Manual</button>
      </section>
    }
  }
}
"#;

const F6_F2_FOCUS_APP_POLICY: &str = r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {
    "Empty": {},
    "GreetRes": { "label": "text" },
    "FocusAuditReq": { "seq": "number" },
    "FocusAuditRes": { "ack": "text" }
  },
  "providers": {
    "greet_api": { "transport": "json", "path": "/api/f2-greet" },
    "focus_audit_api": { "transport": "json", "path": "/api/f2-focus-audit" }
  },
  "operations": {
    "load_greeting": {
      "kind": "query",
      "input": { "record": "Empty" },
      "output": { "record": "GreetRes" },
      "binding": "greet_api"
    },
    "audit_focus": {
      "kind": "mutation",
      "input": { "record": "FocusAuditReq" },
      "output": { "record": "FocusAuditRes" },
      "binding": "focus_audit_api"
    }
  },
  "actors": {
    "focus_panel": { "reads": [], "uses": ["load_greeting", "audit_focus"] }
  }
}"#;

const F6_OPT_A_MULTIBATCH_SOURCE: &str = r#"
app "F6 Option A Multi-Batch Observer App" {
  layout shell;

  record Empty {}
  record ChunkRes { label: text; }

  capability load_fast query(Empty) -> ChunkRes;
  capability load_slow query(Empty) -> ChunkRes;
  capability load_deferred query(Empty) -> ChunkRes;

  actor dashboard {
    uses load_fast, load_slow, load_deferred;
    resource fast: ChunkRes = load_fast(Empty {});
    resource slow: ChunkRes = load_slow(Empty {});
    resource deferred: ChunkRes = load_deferred(Empty {});

    view {
      <section class="multibatch-box">
        <span class="mb-fast">{#if has_value(fast.data)}{value_or(fast.data, ChunkRes { label: "" }).label}{:else}loading-fast{/if}</span>
        <span class="mb-slow">{#if has_value(slow.data)}{value_or(slow.data, ChunkRes { label: "" }).label}{:else}loading-slow{/if}</span>
        <span class="mb-def">{#if has_value(deferred.data)}{value_or(deferred.data, ChunkRes { label: "" }).label}{:else}pending-def{/if}</span>
      </section>
    }
  }
}
"#;

const F6_OPT_A_MULTIBATCH_POLICY: &str = r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {
    "Empty": {},
    "ChunkRes": { "label": "text" }
  },
  "providers": {
    "fast_api": { "transport": "json", "path": "/api/mb/fast" },
    "slow_api": { "transport": "json", "path": "/api/mb/slow" },
    "def_api": { "transport": "json", "path": "/api/mb/deferred" }
  },
  "operations": {
    "load_fast": { "kind": "query", "input": { "record": "Empty" }, "output": { "record": "ChunkRes" }, "binding": "fast_api" },
    "load_slow": { "kind": "query", "input": { "record": "Empty" }, "output": { "record": "ChunkRes" }, "binding": "slow_api" },
    "load_deferred": { "kind": "query", "input": { "record": "Empty" }, "output": { "record": "ChunkRes" }, "binding": "def_api" }
  },
  "actors": {
    "dashboard": { "reads": [], "uses": ["load_fast", "load_slow", "load_deferred"] }
  }
}"#;

struct F6SleepFuture {
    done: Arc<AtomicBool>,
    waker: Arc<Mutex<Option<Waker>>>,
}

impl F6SleepFuture {
    fn new(dur: Duration) -> Self {
        let done = Arc::new(AtomicBool::new(false));
        let waker: Arc<Mutex<Option<Waker>>> = Arc::new(Mutex::new(None));
        let done_c = Arc::clone(&done);
        let waker_c = Arc::clone(&waker);
        thread::spawn(move || {
            thread::sleep(dur);
            done_c.store(true, Ordering::SeqCst);
            if let Some(w) = waker_c.lock().unwrap().take() {
                w.wake();
            }
        });
        Self { done, waker }
    }
}

impl Future for F6SleepFuture {
    type Output = ();
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if self.done.load(Ordering::SeqCst) {
            return Poll::Ready(());
        }
        *self.waker.lock().unwrap() = Some(cx.waker().clone());
        if self.done.load(Ordering::SeqCst) {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}

struct F6RecordingAsyncOutput {
    inner: VecAsyncOutput,
    observed: Vec<(String, String)>,
    fail_on_batch: Option<usize>,
}

impl F6RecordingAsyncOutput {
    fn new() -> Self {
        Self {
            inner: VecAsyncOutput::new(),
            observed: Vec::new(),
            fail_on_batch: None,
        }
    }

    fn failing_on(batch_idx: usize) -> Self {
        Self {
            inner: VecAsyncOutput::new(),
            observed: Vec::new(),
            fail_on_batch: Some(batch_idx),
        }
    }
}

impl AsyncSsrOutput for F6RecordingAsyncOutput {
    fn replay_batch(&mut self, dom_prefix: &str, json: &str) -> std::io::Result<()> {
        let idx = self.observed.len();
        if self.fail_on_batch == Some(idx) {
            return Err(std::io::Error::other("f6 host observer rejected batch"));
        }
        self.observed.push((dom_prefix.to_owned(), json.to_owned()));
        Ok(())
    }

    fn write_chunk<'a>(
        &'a mut self,
        chunk: Vec<u8>,
    ) -> Pin<Box<dyn Future<Output = std::io::Result<()>> + Send + 'a>> {
        self.inner.write_chunk(chunk)
    }

    fn flush<'a>(&'a mut self) -> Pin<Box<dyn Future<Output = std::io::Result<()>> + Send + 'a>> {
        self.inner.flush()
    }
}

fn f6_expected_consumed_from_observed(
    observed: &[(String, String)],
    per_actor: bool,
) -> Vec<Value> {
    let mut rows = Vec::new();
    for (_prefix, escaped_json) in observed {
        let parsed: Value = serde_json::from_str(escaped_json)
            .unwrap_or_else(|e| panic!("observed JSON must parse: {e}: {escaped_json}"));
        if per_actor {
            let actor_idx = parsed["actor_idx"].as_u64().expect("envelope actor_idx");
            if let Some(su_arr) = parsed["store_updates"].as_array() {
                for su in su_arr {
                    let mut row = su.clone();
                    row["actor"] = json!(actor_idx);
                    rows.push(row);
                }
            }
            if let Some(entries) = parsed["entries"].as_array() {
                for entry in entries {
                    let mut row = entry.clone();
                    if row["kind"] == "store_update" {
                        row["actor"] = json!(actor_idx);
                    }
                    rows.push(row);
                }
            }
        } else {
            let arr = parsed.as_array().expect("shared batch must be array");
            for item in arr {
                rows.push(item.clone());
            }
        }
    }
    rows
}

fn f6_build_two_writers_bundle(runtime_dir: Option<&Path>, minify_js: bool) -> SsrBundle {
    let policy = WodgetPolicy::from_json(F2_TWO_WRITERS_POLICY).expect("f2 policy");
    let wasm = compile_wasm(
        F2_TWO_WRITERS_SOURCE,
        &policy,
        Profile::Legacy,
        &WasmEmitOptions {
            enable_ssr: true,
            per_actor_isolation: true,
            minify_js,
            runtime_dir: runtime_dir.map(Path::to_path_buf),
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile f6 two-writers bundle");
    let mut bundle = SsrBundle::from_wasm_bundle(&wasm).expect("f6 two-writers SsrBundle");

    let make_writer_prog =
        |name: &str, op: &str, cap: &str, field: &str, res_name: &str, action_name: &str| Program {
            operations: vec![OperationSpec {
                name: op.to_owned(),
                kind: OP_QUERY,
                invalidates: vec![],
                output_type: None,
                item_type: None,
            }],
            data_stores: vec![DataStore {
                name: "shared".to_owned(),
                fields: vec![
                    (
                        "a".to_owned(),
                        actor_wasm_runtime::value::Value::Text("init-a".to_owned()),
                    ),
                    (
                        "b".to_owned(),
                        actor_wasm_runtime::value::Value::Text("init-b".to_owned()),
                    ),
                ],
            }],
            capabilities: vec![(cap.to_owned(), "shared".to_owned(), field.to_owned())],
            actors: vec![Actor {
                name: name.to_owned(),
                reads: vec!["shared".to_owned()],
                uses: vec![op.to_owned(), cap.to_owned()],
                state: vec![],
                scope_fields: vec![],
                derived: vec![],
                resources: vec![Resource {
                    name: res_name.to_owned(),
                    operation: op.to_owned(),
                    op_kind: OP_QUERY,
                    query: None,
                    argument: Expr::Record(vec![]),
                    when: None,
                    watch: None,
                    ready: Some(action_name.to_owned()),
                    family: None,
                    cursor: None,
                    cache: None,
                    data_parents: vec![],
                }],
                resource_order: vec![res_name.to_owned()],
                interactions: vec![],
                actions: vec![Action {
                    name: action_name.to_owned(),
                    scope: None,
                    concurrency: CONC_DROP,
                    lifetime: LIFE_ACTOR,
                    params: vec![],
                    body: vec![Stmt::Invoke {
                        capability: cap.to_owned(),
                        store: "shared".to_owned(),
                        field: field.to_owned(),
                        argument: Expr::Field {
                            base: Box::new(Expr::SrcResource {
                                name: res_name.to_owned(),
                                member: "data".to_owned(),
                            }),
                            name: "val".to_owned(),
                        },
                    }],
                }],
                view: vec![],
                headless: true,
                surfaces: vec![],
            }],
            ..Program::default()
        };

    let w0_wir = encode_program(&make_writer_prog(
        "writer_a", "load_w1", "set_a", "a", "r1", "apply_a",
    ));
    let w1_wir = encode_program(&make_writer_prog(
        "writer_b", "load_w2", "set_b", "b", "r2", "apply_b",
    ));
    for (file, bytes) in [("actor-0.wir", w0_wir), ("actor-1.wir", w1_wir)] {
        bundle.manifest.artifacts.insert(
            file.to_owned(),
            ArtifactDigest {
                bytes: bytes.len(),
                sha256: sha256_hex_bytes(&bytes),
            },
        );
        bundle.assets.insert(
            file.to_owned(),
            ServedAsset {
                bytes,
                mime: "application/octet-stream".to_owned(),
            },
        );
    }
    bundle.manifest_json = serde_json::to_string_pretty(&bundle.manifest).unwrap();
    bundle
}

struct F6OptAMultiBatchTransport {
    fast_label: String,
    slow_label: String,
    slow_delay_ms: u64,
    defer_third: bool,
}

impl AsyncSsrTransport for F6OptAMultiBatchTransport {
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
        cancel: SsrCancellationToken,
    ) -> Pin<Box<dyn Future<Output = SsrQueryOutcome> + Send + 'a>> {
        let fast = self.fast_label.clone();
        let slow = self.slow_label.clone();
        let delay = self.slow_delay_ms;
        let defer_third = self.defer_third;
        Box::pin(async move {
            match req.path.as_str() {
                "/api/mb/fast" => {
                    if cancel.is_cancelled() {
                        return SsrQueryOutcome::Defer;
                    }
                    SsrQueryOutcome::OkJson(json!({ "label": fast }).to_string())
                }
                "/api/mb/slow" => {
                    if delay > 0 {
                        F6SleepFuture::new(Duration::from_millis(delay)).await;
                    }
                    if cancel.is_cancelled() {
                        return SsrQueryOutcome::Defer;
                    }
                    SsrQueryOutcome::OkJson(json!({ "label": slow }).to_string())
                }
                "/api/mb/deferred" => {
                    if defer_third || cancel.is_cancelled() {
                        SsrQueryOutcome::Defer
                    } else {
                        SsrQueryOutcome::OkJson(json!({ "label": "ssr-def" }).to_string())
                    }
                }
                other => SsrQueryOutcome::Error {
                    code: "not_found".to_owned(),
                    message: format!("unexpected {other}"),
                },
            }
        })
    }
}

struct F6TwoWritersSpecialTransport {
    val_a: String,
    val_b: String,
    state: Mutex<(bool, bool)>,
    cv: Condvar,
}

impl F6TwoWritersSpecialTransport {
    fn new(val_a: &str, val_b: &str) -> Self {
        Self {
            val_a: val_a.to_owned(),
            val_b: val_b.to_owned(),
            state: Mutex::new((false, false)),
            cv: Condvar::new(),
        }
    }
}

impl SsrTransport for F6TwoWritersSpecialTransport {
    fn execute_query(&self, req: &SsrQueryRequest) -> SsrQueryOutcome {
        match req.path.as_str() {
            "/api/w1" => SsrQueryOutcome::OkJson(json!({ "val": self.val_a }).to_string()),
            "/api/w2" => {
                let mut st = self.state.lock().unwrap();
                let deadline = Instant::now() + Duration::from_millis(500);
                while !st.0 {
                    let rem = deadline.saturating_duration_since(Instant::now());
                    if rem.is_zero() {
                        break;
                    }
                    let (guard, _) = self.cv.wait_timeout(st, rem).unwrap();
                    st = guard;
                }
                SsrQueryOutcome::OkJson(json!({ "val": self.val_b }).to_string())
            }
            "/api/obs" => {
                let parsed: Value = req
                    .body
                    .as_deref()
                    .and_then(|b| serde_json::from_slice(b).ok())
                    .unwrap_or_else(|| json!({}));
                let a = parsed["a"].as_str().unwrap_or("?");
                let b = parsed["b"].as_str().unwrap_or("?");
                let mut st = self.state.lock().unwrap();
                if a == self.val_a && b == "init-b" {
                    st.0 = true;
                    self.cv.notify_all();
                }
                if a == self.val_a && b == self.val_b {
                    st.1 = true;
                    self.cv.notify_all();
                    drop(st);
                    return SsrQueryOutcome::OkJson(
                        json!({ "tag": format!("obs-{a}-{b}") }).to_string(),
                    );
                }
                let deadline = Instant::now() + Duration::from_millis(500);
                while !st.1 {
                    let rem = deadline.saturating_duration_since(Instant::now());
                    if rem.is_zero() {
                        break;
                    }
                    let (guard, _) = self.cv.wait_timeout(st, rem).unwrap();
                    st = guard;
                }
                SsrQueryOutcome::OkJson(json!({ "tag": format!("obs-{a}-{b}") }).to_string())
            }
            other => SsrQueryOutcome::Error {
                code: "not_found".to_owned(),
                message: format!("unexpected {other}"),
            },
        }
    }
}

/// Spawns a tiny static+API HTTP server serving an arbitrary map of routes
/// (`path -> (mime, bytes)`) plus a dynamic API handler callback.
struct F6HttpServer {
    port: u16,
    stop: Arc<AtomicBool>,
}

impl F6HttpServer {
    fn origin(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
}

impl Drop for F6HttpServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

fn spawn_f6_http_server<F>(
    routes: BTreeMap<String, (String, Vec<u8>)>,
    csp: String,
    api_handler: F,
) -> F6HttpServer
where
    F: Fn(&str, &str, &[u8]) -> Option<(&'static str, Vec<u8>)> + Send + Sync + 'static,
{
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind F6 HTTP server");
    let port = listener.local_addr().unwrap().port();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = Arc::clone(&stop);
    let routes = Arc::new(routes);
    let api = Arc::new(api_handler);

    thread::spawn(move || {
        for stream in listener.incoming() {
            if stop_srv.load(Ordering::SeqCst) {
                break;
            }
            let Ok(mut stream) = stream else { continue };
            let routes = Arc::clone(&routes);
            let api = Arc::clone(&api);
            let csp = csp.clone();
            thread::spawn(move || {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                let mut head = Vec::new();
                let mut buf = [0u8; 1024];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    let Ok(n) = stream.read(&mut buf) else { return };
                    if n == 0 {
                        return;
                    }
                    head.extend_from_slice(&buf[..n]);
                }
                let head_end = head.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
                let req_str = String::from_utf8_lossy(&head[..head_end]);
                let mut parts = req_str
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .split_whitespace();
                let method = parts.next().unwrap_or_default().to_owned();
                let target = parts.next().unwrap_or_default().to_owned();
                let (path, _) = target.split_once('?').unwrap_or((&target, ""));
                let content_len: usize = req_str
                    .lines()
                    .filter_map(|l| l.split_once(':'))
                    .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                    .and_then(|(_, v)| v.trim().parse().ok())
                    .unwrap_or(0);
                let mut req_body = head[head_end..].to_vec();
                while req_body.len() < content_len {
                    let Ok(n) = stream.read(&mut buf) else { break };
                    if n == 0 {
                        break;
                    }
                    req_body.extend_from_slice(&buf[..n]);
                }
                req_body.truncate(content_len);

                let (status, mime, body): (&str, String, Vec<u8>) =
                    if let Some((m, b)) = api(&method, path, &req_body) {
                        ("200 OK", m.to_owned(), b)
                    } else if let Some((m, b)) = routes.get(path) {
                        ("200 OK", m.clone(), b.clone())
                    } else {
                        (
                            "404 Not Found",
                            "text/plain".to_owned(),
                            b"Not found".to_vec(),
                        )
                    };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nContent-Security-Policy: {csp}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(&body);
            });
        }
    });

    F6HttpServer { port, stop }
}

fn routes_from_wasm_bundle(bundle: &WasmBundle) -> BTreeMap<String, (String, Vec<u8>)> {
    let mut routes = BTreeMap::new();
    routes.insert(
        "/app.css".to_owned(),
        (
            "text/css; charset=utf-8".to_owned(),
            bundle.app_css.as_bytes().to_vec(),
        ),
    );
    routes.insert(
        "/dom-shell.mjs".to_owned(),
        (
            "text/javascript; charset=utf-8".to_owned(),
            bundle.dom_shell_mjs.as_bytes().to_vec(),
        ),
    );
    routes.insert(
        "/manifest.json".to_owned(),
        (
            "application/json; charset=utf-8".to_owned(),
            bundle.manifest_json.as_bytes().to_vec(),
        ),
    );
    if let Some(wir) = &bundle.app_wir {
        routes.insert(
            "/app.wir".to_owned(),
            ("application/octet-stream".to_owned(), wir.clone()),
        );
    }
    for (name, text) in &bundle.extra_text_files {
        let mime = if name.ends_with(".mjs") || name.ends_with(".js") {
            "text/javascript; charset=utf-8"
        } else {
            "text/plain; charset=utf-8"
        };
        routes.insert(
            format!("/{name}"),
            (mime.to_owned(), text.as_bytes().to_vec()),
        );
    }
    for (name, bytes) in &bundle.binary_files {
        let mime = if name.ends_with(".wasm") {
            "application/wasm"
        } else {
            "application/octet-stream"
        };
        routes.insert(format!("/{name}"), (mime.to_owned(), bytes.clone()));
    }
    routes
}

fn routes_from_ssr_bundle(bundle: &SsrBundle) -> BTreeMap<String, (String, Vec<u8>)> {
    let mut routes = BTreeMap::new();
    routes.insert(
        "/app.css".to_owned(),
        (
            "text/css; charset=utf-8".to_owned(),
            bundle.app_css.as_bytes().to_vec(),
        ),
    );
    routes.insert(
        "/dom-shell.mjs".to_owned(),
        (
            "text/javascript; charset=utf-8".to_owned(),
            bundle.dom_shell_mjs.as_bytes().to_vec(),
        ),
    );
    if let Some(swap) = &bundle.stream_swap_mjs {
        routes.insert(
            "/stream-swap.mjs".to_owned(),
            (
                "text/javascript; charset=utf-8".to_owned(),
                swap.as_bytes().to_vec(),
            ),
        );
    }
    routes.insert(
        "/manifest.json".to_owned(),
        (
            "application/json; charset=utf-8".to_owned(),
            bundle.manifest_json.as_bytes().to_vec(),
        ),
    );
    if let Some(wir) = &bundle.wir_bytes {
        routes.insert(
            "/app.wir".to_owned(),
            ("application/octet-stream".to_owned(), wir.clone()),
        );
    }
    for (name, bytes) in &bundle.wasm_files {
        routes.insert(
            format!("/{name}"),
            ("application/wasm".to_owned(), bytes.clone()),
        );
    }
    for (name, asset) in &bundle.assets {
        routes.insert(
            format!("/{name}"),
            (asset.mime.clone(), asset.bytes.clone()),
        );
    }
    routes
}

struct F6BrowserSession {
    child: std::process::Child,
    profile_dir: PathBuf,
    cdp: CdpClient,
}

impl F6BrowserSession {
    fn launch(label: &str) -> Self {
        let chrome = find_chromium().expect("Chromium/Chrome/Edge executable not found");
        let profile_dir = env::temp_dir().join(format!(
            "wodget-f6-{label}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&profile_dir).unwrap();
        let child = ProcessCommand::new(&chrome)
            .args([
                "--headless=new",
                "--disable-gpu",
                "--no-first-run",
                "--no-default-browser-check",
                "--disable-background-networking",
                "--disable-sync",
                "--remote-debugging-port=0",
                "--window-size=1280,860",
                &format!("--user-data-dir={}", profile_dir.display()),
                "about:blank",
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn Chromium for F6 receipt suite");

        let active_port_file = profile_dir.join("DevToolsActivePort");
        let ws_url = {
            let deadline = Instant::now() + Duration::from_secs(15);
            loop {
                if let Ok(raw) = fs::read_to_string(&active_port_file)
                    && let Some(port_line) = raw.lines().next()
                    && let Ok(cdp_port) = port_line.trim().parse::<u16>()
                    && let Ok(targets) = cdp_list_targets(cdp_port)
                    && let Some(u) = targets
                        .as_array()
                        .and_then(|arr| arr.iter().find(|t| t["type"] == "page"))
                        .and_then(|t| t["webSocketDebuggerUrl"].as_str())
                {
                    break u.to_owned();
                }
                assert!(Instant::now() < deadline, "timed out waiting for CDP");
                thread::sleep(Duration::from_millis(50));
            }
        };
        let mut cdp = CdpClient::connect(&ws_url).expect("connect CDP");
        let _ = cdp.call(
            "Emulation.setFocusEmulationEnabled",
            json!({ "enabled": true }),
        );
        Self {
            child,
            profile_dir,
            cdp,
        }
    }

    fn navigate_and_wait(&mut self, url: &str, ready_expr: &str) {
        self.cdp.console_errors.clear();
        self.cdp
            .call("Page.navigate", json!({ "url": url }))
            .expect("Page.navigate");
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Ok(Value::Bool(true)) = self.cdp.eval_promise(&format!(
                "(async () => document.readyState === 'complete' && Boolean({ready_expr}))()"
            )) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for `{ready_expr}` on {url}; errors={:?}",
                self.cdp.console_errors
            );
            thread::sleep(Duration::from_millis(30));
        }
    }
}

impl Drop for F6BrowserSession {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.profile_dir);
    }
}

fn render_prerendered_page_html(page: &wodget_ssr::PrerenderedPage) -> String {
    let mut html = format!(
        "<!doctype html><html><body><div id=\"app\" data-wodget-ssr=\"true\" data-wodget-dom-prefix=\"{}\">{}</div>",
        page.dom_prefix, page.root_html
    );
    if let Some(replay) = &page.replay_json {
        html.push_str(&format!(
            "<script type=\"application/json\" data-wodget-replay=\"{}\">{replay}</script>",
            page.dom_prefix
        ));
    }
    for (actor_idx, json_text) in &page.per_actor_replay_json {
        html.push_str(&format!(
            "<script type=\"application/json\" data-wodget-replay=\"a{actor_idx}\" data-wodget-prefix=\"{}\">{json_text}</script>",
            page.dom_prefix
        ));
    }
    html.push_str("</body></html>");
    html
}

fn synthetic_no_hydrate_actor_wasm(per_actor: bool) -> Vec<u8> {
    const P0: &[u8] = &[];
    const P1: &[u8] = &[0x7F];
    const P2: &[u8] = &[0x7F, 0x7F];
    const R1: &[u8] = &[0x7F];
    // CAP_NEEDS_WIR (1) [+ CAP_ISOLATED_BIND (16)], deliberately OMITTING CAP_HYDRATE (4)
    // and omitting `actor_hydrate` / `actor_hydrate_prepare`!
    let caps = 1 | if per_actor { 16 } else { 0 };
    let exports: &[(&str, &[u8], &[u8], i32)] = &[
        ("actor_abi_version", P0, R1, 1),
        ("actor_capabilities_flags", P0, R1, caps),
        ("actor_input_ptr", P1, R1, 0),
        ("actor_output_ptr", P0, R1, 0),
        ("actor_output_len", P0, R1, 0),
        ("actor_load_program", P1, R1, 0),
        ("actor_set_isolated_actor", P1, R1, 0),
        ("actor_bind_isolated_actor", P2, R1, 0),
        ("actor_load_program_for_actor", P2, R1, 0),
        ("actor_set_dom_prefix", P1, R1, 0),
        ("actor_mount", P0, R1, 0),
        ("actor_dispatch_event", P1, R1, 0),
        ("actor_deliver_response", P1, R1, 0),
        ("actor_deliver_tagged_response", P1, R1, 0),
        ("actor_deliver_error", P1, R1, 0),
        ("actor_deliver_store_update", P1, R1, 0),
        ("actor_deliver_store_update_batch", P1, R1, 0),
        ("actor_deliver_invalidation", P1, R1, 0),
        ("actor_cancel", P1, R1, 0),
        ("actor_stream_complete", P1, R1, 0),
        ("actor_dispose", P0, R1, 0),
    ];
    common::build_synthetic_runtime_wasm(exports, b"no_hydrate")
}

/// Deterministic non-ignored preflight verifying all F6 fixtures compile across
/// `(shared, per_actor) x (unminified, minified)`, pass Finding 4 `wasmparser`
/// validation, emit `FocusNode` + `focuswithin`, emit exact HTML-escaped JSON to
/// `AsyncSsrOutput::replay_batch` (both Option A multi-batch and Option B
/// two-writer `tx_id = 1`), and discard observations on cancellation/error.
#[test]
fn f6_receipt_fixtures_compile_stream_and_observer_parity() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let runtime_dir = locate_wasm_runtime_dir(&repo_root);
    let f1_policy = WodgetPolicy::from_json(F6_F1_APP_POLICY).expect("f1 policy");
    let f2_policy = WodgetPolicy::from_json(F6_F2_FOCUS_APP_POLICY).expect("f2 policy");
    let mb_policy = WodgetPolicy::from_json(F6_OPT_A_MULTIBATCH_POLICY).expect("mb policy");

    for per_actor in [false, true] {
        for minify_js in [false, true] {
            // F1 non-SSR CLI bundle + SSR bundle compile & validate cleanly
            let non_ssr = compile_wasm(
                F6_F1_APP_SOURCE,
                &f1_policy,
                Profile::Uix1,
                &WasmEmitOptions {
                    enable_ssr: false,
                    per_actor_isolation: per_actor,
                    minify_js,
                    runtime_dir: Some(runtime_dir.clone()),
                    ..WasmEmitOptions::default()
                },
            )
            .expect("compile F1 non-SSR bundle");
            assert!(non_ssr.dom_shell_mjs.contains("SSR hydration unavailable"));
            assert!(
                non_ssr
                    .dom_shell_mjs
                    .contains("SSR confirmReplay must be a function")
            );

            // F2 focus-on-mount + on:focuswithin compiles, hydrates, and emits FocusNode!
            let f2_bundle = compile_wasm(
                F6_F2_FOCUS_APP_SOURCE,
                &f2_policy,
                Profile::Uix1,
                &WasmEmitOptions {
                    enable_ssr: true,
                    per_actor_isolation: per_actor,
                    minify_js,
                    runtime_dir: Some(runtime_dir.clone()),
                    ..WasmEmitOptions::default()
                },
            )
            .expect("compile F2 focus-on-mount bundle");
            let wir_slice = if per_actor {
                f2_bundle
                    .binary_files
                    .get("actor-0.wir")
                    .expect("actor-0.wir")
            } else {
                f2_bundle.app_wir.as_ref().expect("app.wir")
            };
            let mut rt = Runtime::new();
            let l = rt.set_input_bytes(wir_slice).unwrap();
            assert_eq!(rt.load_program_from_input(l), 1);
            assert_eq!(rt.hydrate_prepare(), 0);
            assert_eq!(rt.hydrate(), 0);
            let frame = decode_response_frame(rt.output()).expect("decode F2 hydrate WFRM");
            assert!(
                frame
                    .patches
                    .iter()
                    .any(|p| matches!(p, actor_wasm_runtime::ir_bin::PatchOp::FocusNode { .. })),
                "F2 focus-on-mount app must emit PatchOp::FocusNode during hydrate"
            );
            assert!(
                frame.patches.iter().any(|p| matches!(
                    p,
                    actor_wasm_runtime::ir_bin::PatchOp::SetEventListener { event_name, .. }
                        if event_name == "focuswithin"
                )),
                "F2 focus-on-mount app must bind on:focuswithin listener during hydrate"
            );
        }
    }

    // Option A multi-batch observer parity with special HTML chars + deferred pending query
    let mb_wasm = compile_wasm(
        F6_OPT_A_MULTIBATCH_SOURCE,
        &mb_policy,
        Profile::Uix1,
        &WasmEmitOptions {
            enable_ssr: true,
            per_actor_isolation: false,
            minify_js: true,
            runtime_dir: Some(runtime_dir.clone()),
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile Option A multibatch");
    let mb_ssr = SsrBundle::from_wasm_bundle(&mb_wasm).expect("mb SsrBundle");
    let mut rec_a = F6RecordingAsyncOutput::new();
    let rep_a = block_on_std(stream_page_async(
        &mb_ssr,
        &AsyncSsrRequest::new("/", "")
            .with_dom_prefix("mb-pref")
            .with_autostart(false)
            .with_deadline_ms(3_000),
        Arc::new(F6OptAMultiBatchTransport {
            fast_label: "fast</script><ok>".to_owned(),
            slow_label: "slow&<tag>".to_owned(),
            slow_delay_ms: 80,
            defer_third: true,
        }),
        &mut rec_a,
    ))
    .expect("stream Option A multibatch");
    assert_eq!(rep_a.queries_completed, 2);
    assert_eq!(rep_a.queries_deferred, 1);
    assert_eq!(
        rec_a.observed.len(),
        2,
        "Option A multi-batch must observe 2 distinct streamed replay batches"
    );
    let html_a = String::from_utf8(rec_a.inner.bytes().to_vec()).unwrap();
    for (pref, raw_json) in &rec_a.observed {
        assert_eq!(pref, "mb-pref");
        assert!(!raw_json.contains("</script>") && !raw_json.contains("<ok>"));
        assert!(html_a.contains(raw_json));
    }
    let rows_a = f6_expected_consumed_from_observed(&rec_a.observed, false);
    assert_eq!(rows_a.len(), 2);

    // Observer failure propagates and cancellation prevents unverified completion
    let mut fail_a = F6RecordingAsyncOutput::failing_on(0);
    let err = block_on_std(stream_page_async(
        &mb_ssr,
        &AsyncSsrRequest::new("/", "")
            .with_dom_prefix("mb-fail")
            .with_autostart(false)
            .with_deadline_ms(2_000),
        Arc::new(F6OptAMultiBatchTransport {
            fast_label: "fast".to_owned(),
            slow_label: "slow".to_owned(),
            slow_delay_ms: 0,
            defer_third: true,
        }),
        &mut fail_a,
    ))
    .expect_err("observer failure must propagate");
    assert!(err.to_string().contains("f6 host observer rejected batch"));

    let cancel = SsrCancellationToken::new();
    cancel.cancel();
    let mut cancel_a = F6RecordingAsyncOutput::new();
    let cancel_err = block_on_std(stream_page_async(
        &mb_ssr,
        &AsyncSsrRequest::new("/", "")
            .with_dom_prefix("mb-cancel")
            .with_autostart(false)
            .with_cancellation(cancel)
            .with_deadline_ms(2_000),
        Arc::new(F6OptAMultiBatchTransport {
            fast_label: "fast".to_owned(),
            slow_label: "slow".to_owned(),
            slow_delay_ms: 0,
            defer_third: true,
        }),
        &mut cancel_a,
    ))
    .expect_err("pre-cancelled render must fail closed with Interrupted");
    assert_eq!(cancel_err.kind(), std::io::ErrorKind::Interrupted);
    assert!(cancel_a.observed.is_empty());

    // Option B two writers (both tx_id=1) observer parity with special HTML chars
    let tw_ssr = f6_build_two_writers_bundle(Some(&runtime_dir), true);
    let mut rec_b = F6RecordingAsyncOutput::new();
    let rep_b = block_on_std(stream_page_async(
        &tw_ssr,
        &AsyncSsrRequest::new("/", "")
            .with_dom_prefix("tw-pref")
            .with_autostart(false)
            .with_deadline_ms(3_000),
        Arc::new(SyncTransportAdapter::new(Arc::new(
            F6TwoWritersSpecialTransport::new("a1</script><ok>", "b1&<tag>"),
        ))),
        &mut rec_b,
    ))
    .expect("stream Option B two-writers");
    assert_eq!(rep_b.queries_deferred, 0);
    assert_eq!(rec_b.observed.len(), 3, "3 actor envelopes observed");
    let html_b = String::from_utf8(rec_b.inner.bytes().to_vec()).unwrap();
    for (pref, raw_json) in &rec_b.observed {
        assert_eq!(pref, "tw-pref");
        assert!(!raw_json.contains("</script>") && !raw_json.contains("<ok>"));
        assert!(html_b.contains(raw_json));
    }
    let rows_b = f6_expected_consumed_from_observed(&rec_b.observed, true);
    let store_rows: Vec<&Value> = rows_b
        .iter()
        .filter(|r| r["kind"] == "store_update")
        .collect();
    assert_eq!(store_rows.len(), 2);
    assert_eq!(store_rows[0]["tx_id"], 1);
    assert_eq!(store_rows[1]["tx_id"], 1);
    assert_ne!(store_rows[0]["relay_batch"], store_rows[1]["relay_batch"]);

    let _ = fs::remove_dir_all(&runtime_dir);
}

#[test]
#[ignore = "requires real Chromium and built actor_wasm_runtime.wasm + fetch_broker_wasm.wasm"]
fn real_chromium_f6_f1_non_ssr_and_prerequisites_matrix() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let runtime_dir = locate_wasm_runtime_dir(&repo_root);
    let policy = WodgetPolicy::from_json(F6_F1_APP_POLICY).expect("f1 policy");
    let mut browser = F6BrowserSession::launch("f1-prereqs");

    for per_actor in [false, true] {
        for minify_js in [false, true] {
            let mode = format!(
                "{}-{}",
                if per_actor { "per_actor" } else { "shared" },
                if minify_js { "min" } else { "unmin" }
            );

            // ---- Part 1: Ordinary CLI-produced non-SSR bundle (`enable_ssr: false`) ----
            let non_ssr_wasm = compile_wasm(
                F6_F1_APP_SOURCE,
                &policy,
                Profile::Uix1,
                &WasmEmitOptions {
                    enable_ssr: false,
                    per_actor_isolation: per_actor,
                    minify_js,
                    runtime_dir: Some(runtime_dir.clone()),
                    ..WasmEmitOptions::default()
                },
            )
            .expect("compile non-SSR CLI bundle");

            let non_ssr_api_hits = Arc::new(AtomicUsize::new(0));
            let non_ssr_api_hits_srv = Arc::clone(&non_ssr_api_hits);
            let mut non_ssr_routes = routes_from_wasm_bundle(&non_ssr_wasm);
            non_ssr_routes.insert(
                "/".to_owned(),
                (
                    "text/html; charset=utf-8".to_owned(),
                    b"<!doctype html><html><body><div id=\"app\"></div></body></html>".to_vec(),
                ),
            );
            let non_ssr_srv = spawn_f6_http_server(
                non_ssr_routes,
                "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; connect-src 'self'; style-src 'self'"
                    .to_owned(),
                move |method, path, _body| {
                    if method == "POST" && path == "/api/f1-ping" {
                        non_ssr_api_hits_srv.fetch_add(1, Ordering::SeqCst);
                        Some((
                            "application/json",
                            r#"{"ok":true,"label":"CSR-Live"}"#.as_bytes().to_vec(),
                        ))
                    } else {
                        None
                    }
                },
            );

            browser.navigate_and_wait(
                &format!("{}/", non_ssr_srv.origin()),
                "Boolean(document.getElementById('app'))",
            );

            let f1_non_ssr = browser
                .cdp
                .eval_promise(
                    r#"(async () => {
                        const mod = await import('/dom-shell.mjs');
                        const root = document.getElementById('app');

                        let cbCalls = 0;
                        const fetchesA = [];
                        let errA = null;
                        try {
                            await mod.mount(root, {
                                config: './manifest.json',
                                transport: { fetch: (u, o) => { fetchesA.push(String(u)); return fetch(u, o); } },
                                confirmReplay: () => { cbCalls += 1; return true; },
                            });
                        } catch (e) {
                            errA = String(e && e.message || e);
                        }
                        const childrenA = root.childElementCount;

                        const fetchesB = [];
                        let errB = null;
                        let isTypeErrB = false;
                        try {
                            await mod.mount(root, {
                                config: './manifest.json',
                                transport: { fetch: (u, o) => { fetchesB.push(String(u)); return fetch(u, o); } },
                                confirmReplay: 'yes',
                            });
                        } catch (e) {
                            errB = String(e && e.message || e);
                            isTypeErrB = e instanceof TypeError;
                        }
                        const childrenB = root.childElementCount;

                        const fetchesC = [];
                        let isTypeErrC = false;
                        try {
                            await mod.mount(root, {
                                config: './manifest.json',
                                transport: { fetch: (u, o) => { fetchesC.push(String(u)); return fetch(u, o); } },
                                confirmReplay: 123,
                            });
                        } catch (e) {
                            isTypeErrC = e instanceof TypeError;
                        }

                        return {
                            cbCalls,
                            errA,
                            childrenA,
                            fetchCountA: fetchesA.length,
                            errB,
                            isTypeErrB,
                            childrenB,
                            fetchCountB: fetchesB.length,
                            isTypeErrC,
                            fetchCountC: fetchesC.length,
                        };
                    })()"#,
                )
                .expect("eval non-SSR F1 cases");

            assert_eq!(
                non_ssr_api_hits.load(Ordering::SeqCst),
                0,
                "{mode}: rejected non-SSR confirmReplay mounts must issue ZERO app requests"
            );
            assert_eq!(f1_non_ssr["cbCalls"], json!(0), "{mode}: {f1_non_ssr}");
            assert_eq!(
                f1_non_ssr["errA"],
                json!("SSR hydration unavailable"),
                "{mode}: {f1_non_ssr}"
            );
            assert_eq!(f1_non_ssr["childrenA"], json!(0), "{mode}: {f1_non_ssr}");
            assert_eq!(f1_non_ssr["fetchCountA"], json!(0), "{mode}: {f1_non_ssr}");
            assert_eq!(
                f1_non_ssr["isTypeErrB"],
                json!(true),
                "{mode}: {f1_non_ssr}"
            );
            assert_eq!(
                f1_non_ssr["errB"],
                json!("SSR confirmReplay must be a function"),
                "{mode}: {f1_non_ssr}"
            );
            assert_eq!(f1_non_ssr["childrenB"], json!(0), "{mode}: {f1_non_ssr}");
            assert_eq!(f1_non_ssr["fetchCountB"], json!(0), "{mode}: {f1_non_ssr}");
            assert_eq!(
                f1_non_ssr["isTypeErrC"],
                json!(true),
                "{mode}: {f1_non_ssr}"
            );
            assert_eq!(f1_non_ssr["fetchCountC"], json!(0), "{mode}: {f1_non_ssr}");

            // Subsequent clean CSR mount without confirmReplay on the SAME rootEl must work!
            let csr_ok = browser
                .cdp
                .eval_promise(
                    r#"(async () => {
                        const mod = await import('/dom-shell.mjs');
                        const root = document.getElementById('app');
                        const h = await mod.mount(root, { config: './manifest.json' });
                        const deadline = Date.now() + 4000;
                        while (Date.now() < deadline) {
                            if (root.querySelector('.f1-label')?.textContent === 'CSR-Live') break;
                            await new Promise((r) => setTimeout(r, 25));
                        }
                        const label = root.querySelector('.f1-label')?.textContent;
                        h.unmount();
                        return { label };
                    })()"#,
                )
                .expect("clean CSR mount after F1 rejection");
            assert_eq!(csr_ok["label"], json!("CSR-Live"), "{mode}: {csr_ok}");
            assert_eq!(non_ssr_api_hits.load(Ordering::SeqCst), 1, "{mode}");
            assert!(
                browser.cdp.console_errors.is_empty(),
                "{mode} non-SSR errors: {:?}",
                browser.cdp.console_errors
            );
            drop(non_ssr_srv);

            // ---- Part 2: SSR bundle prerequisites (missing SSR markup, stale context, missing CAP_HYDRATE) ----
            let ssr_wasm = compile_wasm(
                F6_F1_APP_SOURCE,
                &policy,
                Profile::Uix1,
                &WasmEmitOptions {
                    enable_ssr: true,
                    per_actor_isolation: per_actor,
                    minify_js,
                    runtime_dir: Some(runtime_dir.clone()),
                    ..WasmEmitOptions::default()
                },
            )
            .expect("compile SSR prerequisite bundle");
            let ssr_bundle = SsrBundle::from_wasm_bundle(&ssr_wasm).expect("f1 SsrBundle");

            let no_hydrate_wasm = synthetic_no_hydrate_actor_wasm(per_actor);
            let no_hydrate_sha = sha256_hex_bytes(&no_hydrate_wasm);

            // Manifest A: keeps CAP_HYDRATE in required_capabilities -> RUNTIME_INCOMPATIBLE
            let mut mf_missing_cap_strict = ssr_bundle.manifest.clone();
            mf_missing_cap_strict.runtime.actor_wasm = "./bad/no_hydrate.wasm".to_owned();
            if let Some(mods) = mf_missing_cap_strict.runtime.actor_modules.as_mut() {
                for m in mods {
                    m.wasm = "./bad/no_hydrate.wasm".to_owned();
                    m.sha256 = no_hydrate_sha.clone();
                }
            }
            mf_missing_cap_strict.artifacts.insert(
                "bad/no_hydrate.wasm".to_owned(),
                ArtifactDigest {
                    bytes: no_hydrate_wasm.len(),
                    sha256: no_hydrate_sha.clone(),
                },
            );

            // Manifest B: strips CAP_HYDRATE from required_capabilities and sets
            // dom_shell_features.has_hydration = false so validateActorExports allows
            // instantiation and execution reaches hydrate.rs's CAP_HYDRATE gate -> SSR hydration unavailable
            let mut mf_missing_cap_fallback_gate = mf_missing_cap_strict.clone();
            mf_missing_cap_fallback_gate
                .dom_shell_features
                .has_hydration = false;
            if let Some(rc) = mf_missing_cap_fallback_gate.required_capabilities.as_mut() {
                *rc &= !4u32;
            }
            if let Some(mods) = mf_missing_cap_fallback_gate.runtime.actor_modules.as_mut() {
                for m in mods {
                    if let Some(rc) = m.required_capabilities.as_mut() {
                        *rc &= !4u32;
                    }
                }
            }

            let ssr_api_hits = Arc::new(AtomicUsize::new(0));
            let ssr_api_hits_srv = Arc::clone(&ssr_api_hits);
            let mut ssr_routes = routes_from_ssr_bundle(&ssr_bundle);
            ssr_routes.insert(
                "/".to_owned(),
                (
                    "text/html; charset=utf-8".to_owned(),
                    b"<!doctype html><html><body><div id=\"no-ssr\"></div><div id=\"with-ssr\" data-wodget-ssr=\"true\" data-wodget-dom-prefix=\"p1\"></div></body></html>".to_vec(),
                ),
            );
            ssr_routes.insert(
                "/bad/no_hydrate.wasm".to_owned(),
                ("application/wasm".to_owned(), no_hydrate_wasm),
            );
            ssr_routes.insert(
                "/manifest-no-hydrate-req.json".to_owned(),
                (
                    "application/json; charset=utf-8".to_owned(),
                    serde_json::to_vec(&mf_missing_cap_strict).unwrap(),
                ),
            );
            ssr_routes.insert(
                "/manifest-no-hydrate-gate.json".to_owned(),
                (
                    "application/json; charset=utf-8".to_owned(),
                    serde_json::to_vec(&mf_missing_cap_fallback_gate).unwrap(),
                ),
            );

            let ssr_srv = spawn_f6_http_server(
                ssr_routes,
                ssr_bundle.csp.clone(),
                move |method, path, _body| {
                    if method == "POST" && path == "/api/f1-ping" {
                        ssr_api_hits_srv.fetch_add(1, Ordering::SeqCst);
                        Some((
                            "application/json",
                            r#"{"ok":true,"label":"UNEXPECTED"}"#.as_bytes().to_vec(),
                        ))
                    } else {
                        None
                    }
                },
            );

            browser.navigate_and_wait(
                &format!("{}/", ssr_srv.origin()),
                "Boolean(document.getElementById('with-ssr'))",
            );

            let prereq_res = browser
                .cdp
                .eval_promise(
                    r#"(async () => {
                        const mod = await import('/dom-shell.mjs');
                        const noSsr = document.getElementById('no-ssr');
                        const withSsr = document.getElementById('with-ssr');

                        // 1. Missing data-wodget-ssr -> rejected BEFORE loadConfig/WASM/CSR!
                        let cb1 = 0;
                        const fetches1 = [];
                        let err1 = null;
                        try {
                            await mod.mount(noSsr, {
                                config: './manifest.json',
                                transport: { fetch: (u, o) => { fetches1.push(String(u)); return fetch(u, o); } },
                                confirmReplay: () => { cb1 += 1; return true; },
                            });
                        } catch (e) {
                            err1 = String(e && e.message || e);
                        }

                        // 2. Stale context (validateContext -> false, even with onStaleContext:'csr_fallback')
                        let cb2 = 0;
                        let err2 = null;
                        try {
                            await mod.mount(withSsr, {
                                config: './manifest.json',
                                validateContext: () => false,
                                onStaleContext: 'csr_fallback',
                                confirmReplay: () => { cb2 += 1; return true; },
                            });
                        } catch (e) {
                            err2 = String(e && e.message || e);
                        }

                        // 3a. Missing runtime CAP_HYDRATE / actor_hydrate (with CAP_HYDRATE required in manifest)
                        let cb3a = 0;
                        let err3a = null;
                        let code3a = null;
                        try {
                            await mod.mount(withSsr, {
                                config: './manifest-no-hydrate-req.json',
                                confirmReplay: () => { cb3a += 1; return true; },
                            });
                        } catch (e) {
                            err3a = String(e && e.message || e);
                            code3a = e && e.code || null;
                        }

                        // 3b. Missing runtime CAP_HYDRATE / actor_hydrate (reaching hydrate.rs gate)
                        let cb3b = 0;
                        let err3b = null;
                        try {
                            await mod.mount(withSsr, {
                                config: './manifest-no-hydrate-gate.json',
                                confirmReplay: () => { cb3b += 1; return true; },
                            });
                        } catch (e) {
                            err3b = String(e && e.message || e);
                        }

                        return {
                            cb1, err1, fetchCount1: fetches1.length, noSsrChildren: noSsr.childElementCount,
                            cb2, err2, withSsrChildren: withSsr.childElementCount,
                            cb3a, err3a, code3a,
                            cb3b, err3b,
                        };
                    })()"#,
                )
                .expect("eval SSR F1 prerequisite cases");

            assert_eq!(
                ssr_api_hits.load(Ordering::SeqCst),
                0,
                "{mode}: failed prerequisites must dispatch ZERO app requests"
            );
            assert_eq!(prereq_res["cb1"], json!(0), "{mode}: {prereq_res}");
            assert_eq!(
                prereq_res["err1"],
                json!("SSR document required"),
                "{mode}: {prereq_res}"
            );
            assert_eq!(prereq_res["fetchCount1"], json!(0), "{mode}: {prereq_res}");
            assert_eq!(
                prereq_res["noSsrChildren"],
                json!(0),
                "{mode}: {prereq_res}"
            );

            assert_eq!(prereq_res["cb2"], json!(0), "{mode}: {prereq_res}");
            assert_eq!(
                prereq_res["err2"],
                json!("SSR context rejected"),
                "{mode}: {prereq_res}"
            );
            assert_eq!(
                prereq_res["withSsrChildren"],
                json!(0),
                "{mode}: {prereq_res}"
            );

            assert_eq!(prereq_res["cb3a"], json!(0), "{mode}: {prereq_res}");
            assert_eq!(
                prereq_res["code3a"],
                json!("RUNTIME_INCOMPATIBLE"),
                "{mode}: {prereq_res}"
            );
            assert_eq!(prereq_res["cb3b"], json!(0), "{mode}: {prereq_res}");
            assert_eq!(
                prereq_res["err3b"],
                json!("SSR hydration unavailable"),
                "{mode}: {prereq_res}"
            );
            assert!(
                browser.cdp.console_errors.is_empty(),
                "{mode} SSR prereq errors: {:?}",
                browser.cdp.console_errors
            );
        }
    }

    let _ = fs::remove_dir_all(&runtime_dir);
}

#[test]
#[ignore = "requires real Chromium and built actor_wasm_runtime.wasm + fetch_broker_wasm.wasm"]
fn real_chromium_f6_f2_zero_actor_execution_before_confirmation_focus_on_mount() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let runtime_dir = locate_wasm_runtime_dir(&repo_root);
    let policy = WodgetPolicy::from_json(F6_F2_FOCUS_APP_POLICY).expect("f2 focus policy");
    let mut browser = F6BrowserSession::launch("f2-focus");

    let greet_label = "Hydrated </script><ok>";

    for per_actor in [false, true] {
        for minify_js in [false, true] {
            let mode = format!(
                "{}-{}",
                if per_actor { "per_actor" } else { "shared" },
                if minify_js { "min" } else { "unmin" }
            );
            let wasm_bundle = compile_wasm(
                F6_F2_FOCUS_APP_SOURCE,
                &policy,
                Profile::Uix1,
                &WasmEmitOptions {
                    enable_ssr: true,
                    per_actor_isolation: per_actor,
                    minify_js,
                    runtime_dir: Some(runtime_dir.clone()),
                    ..WasmEmitOptions::default()
                },
            )
            .expect("compile F2 focus bundle");
            let ssr_bundle = SsrBundle::from_wasm_bundle(&wasm_bundle).expect("f2 SsrBundle");

            let dom_prefix = format!(
                "f2-{}-{}",
                if per_actor { "pa" } else { "sh" },
                if minify_js { "m" } else { "u" }
            );
            let mut rec_out = F6RecordingAsyncOutput::new();
            let rep = block_on_std(stream_page_async(
                &ssr_bundle,
                &AsyncSsrRequest::new("/", "")
                    .with_dom_prefix(&dom_prefix)
                    .with_autostart(false)
                    .with_deadline_ms(3_000),
                Arc::new(SyncTransportAdapter::new(Arc::new(
                    ClosureSsrTransport::new(move |req| {
                        if req.path == "/api/f2-greet" {
                            SsrQueryOutcome::OkJson(json!({ "label": greet_label }).to_string())
                        } else {
                            SsrQueryOutcome::Defer
                        }
                    }),
                ))),
                &mut rec_out,
            ))
            .expect("stream F2 focus page");
            assert_eq!(rep.queries_completed, 1, "{mode}");
            assert_eq!(rep.queries_deferred, 0, "{mode}");
            let expected_consumed =
                f6_expected_consumed_from_observed(&rec_out.observed, per_actor);

            let greet_hits = Arc::new(AtomicUsize::new(0));
            let focus_audit_hits = Arc::new(AtomicUsize::new(0));
            let greet_hits_srv = Arc::clone(&greet_hits);
            let focus_hits_srv = Arc::clone(&focus_audit_hits);

            let mut routes = routes_from_ssr_bundle(&ssr_bundle);
            routes.insert(
                "/".to_owned(),
                (
                    "text/html; charset=utf-8".to_owned(),
                    rec_out.inner.bytes().to_vec(),
                ),
            );
            let srv =
                spawn_f6_http_server(routes, ssr_bundle.csp.clone(), move |method, path, body| {
                    if method == "POST" && path == "/api/f2-greet" {
                        greet_hits_srv.fetch_add(1, Ordering::SeqCst);
                        Some((
                            "application/json",
                            json!({ "label": "UNEXPECTED-REFETCH" })
                                .to_string()
                                .into_bytes(),
                        ))
                    } else if method == "POST" && path == "/api/f2-focus-audit" {
                        let n = focus_hits_srv.fetch_add(1, Ordering::SeqCst) + 1;
                        let parsed: Value =
                            serde_json::from_slice(body).unwrap_or_else(|_| json!({}));
                        let seq = parsed["seq"].as_u64().unwrap_or(0);
                        Some((
                            "application/json",
                            json!({ "ack": format!("ack-{n}-seq-{seq}") })
                                .to_string()
                                .into_bytes(),
                        ))
                    } else {
                        None
                    }
                });

            browser.navigate_and_wait(
                &format!("{}/", srv.origin()),
                "Boolean(document.querySelector('#app[data-wodget-ssr=\"true\"] .autofocus-target'))",
            );

            let script = format!(
                r#"(async () => {{
                    const mod = await import('/dom-shell.mjs');
                    const root = document.getElementById('app');
                    const expectedPrefix = {prefix_json};
                    const expectedConsumed = {expected_json};

                    const auditFetches = [];
                    const greetFetches = [];
                    const spyTransport = {{
                        fetch: (url, opts) => {{
                            const s = String(url);
                            if (s.includes('/api/f2-focus-audit')) auditFetches.push(s);
                            if (s.includes('/api/f2-greet')) greetFetches.push(s);
                            return fetch(url, opts);
                        }},
                    }};

                    const runReject = async (label, cb) => {{
                        const target = root.querySelector('.autofocus-target');
                        if (document.activeElement === target) target.blur();
                        let snapshotInside = null;
                        let errMsg = null;
                        try {{
                            await mod.mount(root, {{
                                config: './manifest.json',
                                transport: spyTransport,
                                confirmReplay: (receipt) => {{
                                    // Trigger a reentrant DOM click inside confirmReplay: must NOT execute actor action!
                                    root.querySelector('.manual-btn').click();
                                    snapshotInside = {{
                                        version: receipt.version,
                                        prefix: receipt.prefix,
                                        pending: receipt.pending,
                                        frozen: Object.isFrozen(receipt),
                                        consumedFrozen: Object.isFrozen(receipt.consumed),
                                        consumed: receipt.consumed.map((x) => ({{ ...x }})),
                                        activeIsTarget: document.activeElement === target,
                                        focusCount: root.querySelector('.focus-count')?.textContent,
                                        focusAck: root.querySelector('.focus-ack')?.textContent,
                                        manualCount: root.querySelector('.manual-count')?.textContent,
                                        auditFetchCount: auditFetches.length,
                                        greetFetchCount: greetFetches.length,
                                    }};
                                    return cb(receipt);
                                }},
                            }});
                        }} catch (e) {{
                            errMsg = String(e && e.message || e);
                        }}
                        // Post-rejection teardown verification: focusing target and clicking button must do NOTHING!
                        target.focus();
                        root.querySelector('.manual-btn').click();
                        await new Promise((r) => setTimeout(r, 80));
                        target.blur();
                        return {{
                            label,
                            errMsg,
                            snapshotInside,
                            afterFocusCount: root.querySelector('.focus-count')?.textContent,
                            afterFocusAck: root.querySelector('.focus-ack')?.textContent,
                            afterManualCount: root.querySelector('.manual-count')?.textContent,
                            afterAuditFetches: auditFetches.length,
                            afterGreetFetches: greetFetches.length,
                        }};
                    }};

                    const rFalse = await runReject('false', () => false);
                    const rThrow = await runReject('throw', () => {{ throw new Error('f2-callback-boom'); }});
                    const rAsync = await runReject('async_promise', () => Promise.resolve(true));
                    const rNonBool = await runReject('non_bool', () => 1);

                    // Now perform a clean approved mount on the SAME rootEl!
                    const target = root.querySelector('.autofocus-target');
                    if (document.activeElement === target) target.blur();
                    let approveInside = null;
                    const handle = await mod.mount(root, {{
                        config: './manifest.json',
                        transport: spyTransport,
                        confirmReplay: (receipt) => {{
                            approveInside = {{
                                version: receipt.version,
                                prefix: receipt.prefix,
                                pending: receipt.pending,
                                frozen: Object.isFrozen(receipt),
                                consumedFrozen: Object.isFrozen(receipt.consumed),
                                consumed: receipt.consumed.map((x) => ({{ ...x }})),
                                activeIsTarget: document.activeElement === target,
                                focusCount: root.querySelector('.focus-count')?.textContent,
                                focusAck: root.querySelector('.focus-ack')?.textContent,
                                auditFetchCount: auditFetches.length,
                                greetFetchCount: greetFetches.length,
                            }};
                            return receipt.version === 1
                                && receipt.prefix === expectedPrefix
                                && receipt.pending === 0
                                && receipt.consumed.length === expectedConsumed.length;
                        }},
                    }});

                    const deadline = Date.now() + 5000;
                    while (Date.now() < deadline) {{
                        if (root.querySelector('.focus-ack')?.textContent === 'ack-1-seq-1') break;
                        await new Promise((r) => setTimeout(r, 25));
                    }}
                    // Wait slightly to verify no duplicate focus-audit or greet refetch fires.
                    await new Promise((r) => setTimeout(r, 120));
                    const afterApprove = {{
                        greetText: root.querySelector('.greet-text')?.textContent,
                        focusCount: root.querySelector('.focus-count')?.textContent,
                        focusAck: root.querySelector('.focus-ack')?.textContent,
                        manualCountBeforeClick: root.querySelector('.manual-count')?.textContent,
                        activeIsTarget: document.activeElement === target,
                        auditFetchCount: auditFetches.length,
                        greetFetchCount: greetFetches.length,
                        stats: handle.getStats(),
                    }};

                    root.querySelector('.manual-btn').click();
                    await new Promise((r) => setTimeout(r, 60));
                    afterApprove.manualCountAfterClick = root.querySelector('.manual-count')?.textContent;

                    handle.unmount();
                    return {{ rFalse, rThrow, rAsync, rNonBool, approveInside, afterApprove }};
                }})()"#,
                prefix_json = serde_json::to_string(&dom_prefix).unwrap(),
                expected_json = serde_json::to_string(&expected_consumed).unwrap(),
            );

            let out = browser
                .cdp
                .eval_promise(&script)
                .expect("eval F2 focus suite");

            // Check every rejection mode: zero execution before AND after rejection!
            for (key, expected_err) in [
                ("rFalse", "SSR replay not confirmed"),
                ("rThrow", "f2-callback-boom"),
                ("rAsync", "SSR replay not confirmed"),
                ("rNonBool", "SSR replay not confirmed"),
            ] {
                let r = &out[key];
                assert_eq!(r["errMsg"], json!(expected_err), "{mode} {key}: {r}");
                let snap = &r["snapshotInside"];
                assert_eq!(snap["version"], json!(1), "{mode} {key}: {snap}");
                assert_eq!(snap["prefix"], json!(dom_prefix), "{mode} {key}: {snap}");
                assert_eq!(snap["pending"], json!(0), "{mode} {key}: {snap}");
                assert_eq!(snap["frozen"], json!(true), "{mode} {key}: {snap}");
                assert_eq!(snap["consumedFrozen"], json!(true), "{mode} {key}: {snap}");
                assert_eq!(
                    snap["consumed"],
                    Value::Array(expected_consumed.clone()),
                    "{mode} {key}: receipt.consumed parity"
                );
                assert_eq!(
                    snap["activeIsTarget"],
                    json!(false),
                    "{mode} {key}: focus-on-mount must be deferred before confirmReplay returns true"
                );
                assert_eq!(snap["focusCount"], json!("0"), "{mode} {key}: {snap}");
                assert_eq!(snap["focusAck"], json!("idle"), "{mode} {key}: {snap}");
                assert_eq!(snap["manualCount"], json!("0"), "{mode} {key}: {snap}");
                assert_eq!(snap["auditFetchCount"], json!(0), "{mode} {key}: {snap}");
                assert_eq!(snap["greetFetchCount"], json!(0), "{mode} {key}: {snap}");

                assert_eq!(r["afterFocusCount"], json!("0"), "{mode} {key}: {r}");
                assert_eq!(r["afterFocusAck"], json!("idle"), "{mode} {key}: {r}");
                assert_eq!(r["afterManualCount"], json!("0"), "{mode} {key}: {r}");
                assert_eq!(r["afterAuditFetches"], json!(0), "{mode} {key}: {r}");
                assert_eq!(r["afterGreetFetches"], json!(0), "{mode} {key}: {r}");
            }

            // Inside confirmReplay on approved mount: still ZERO actions/fetches before returning true!
            let ai = &out["approveInside"];
            assert_eq!(ai["activeIsTarget"], json!(false), "{mode}: {ai}");
            assert_eq!(ai["focusCount"], json!("0"), "{mode}: {ai}");
            assert_eq!(ai["focusAck"], json!("idle"), "{mode}: {ai}");
            assert_eq!(ai["auditFetchCount"], json!(0), "{mode}: {ai}");
            assert_eq!(ai["greetFetchCount"], json!(0), "{mode}: {ai}");

            // After literal true approval: focus-on-mount -> on:focuswithin runs EXACTLY ONCE!
            let aa = &out["afterApprove"];
            assert_eq!(aa["greetText"], json!(greet_label), "{mode}: {aa}");
            assert_eq!(aa["focusCount"], json!("1"), "{mode}: {aa}");
            assert_eq!(aa["focusAck"], json!("ack-1-seq-1"), "{mode}: {aa}");
            assert_eq!(aa["manualCountBeforeClick"], json!("0"), "{mode}: {aa}");
            assert_eq!(aa["manualCountAfterClick"], json!("1"), "{mode}: {aa}");
            assert_eq!(aa["auditFetchCount"], json!(1), "{mode}: {aa}");
            assert_eq!(aa["greetFetchCount"], json!(0), "{mode}: {aa}");
            assert_eq!(aa["stats"]["hydrated"], json!(true), "{mode}: {aa}");
            assert_eq!(
                aa["stats"]["hydrationFallback"],
                json!(false),
                "{mode}: {aa}"
            );

            assert_eq!(
                focus_audit_hits.load(Ordering::SeqCst),
                1,
                "{mode}: server must see EXACTLY ONE /api/f2-focus-audit request across all 4 rejections + 1 approval"
            );
            assert_eq!(
                greet_hits.load(Ordering::SeqCst),
                0,
                "{mode}: server must see ZERO unintended /api/f2-greet refetches"
            );
            assert!(
                browser.cdp.console_errors.is_empty(),
                "{mode}: console errors: {:?}",
                browser.cdp.console_errors
            );
        }
    }

    let _ = fs::remove_dir_all(&runtime_dir);
}

#[test]
#[ignore = "requires real Chromium and built actor_wasm_runtime.wasm + fetch_broker_wasm.wasm"]
fn real_chromium_f6_f5_observer_parity_malformed_two_writers_and_fallback() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let runtime_dir = locate_wasm_runtime_dir(&repo_root);
    let mb_policy = WodgetPolicy::from_json(F6_OPT_A_MULTIBATCH_POLICY).expect("mb policy");
    let mut browser = F6BrowserSession::launch("f5-f6-observer");

    // ---- Part 1: Option A (shared) multi-batch AsyncSsrOutput::replay_batch + malformed + sibling + sparse prerender + fallback ----
    for minify_js in [false, true] {
        let mode = format!("shared-{}", if minify_js { "min" } else { "unmin" });
        let mb_wasm = compile_wasm(
            F6_OPT_A_MULTIBATCH_SOURCE,
            &mb_policy,
            Profile::Uix1,
            &WasmEmitOptions {
                enable_ssr: true,
                per_actor_isolation: false,
                minify_js,
                runtime_dir: Some(runtime_dir.clone()),
                ..WasmEmitOptions::default()
            },
        )
        .expect("compile Option A multibatch");
        let mb_ssr = SsrBundle::from_wasm_bundle(&mb_wasm).expect("mb SsrBundle");

        let fast_val = "fast</script><ok>&1";
        let slow_val = "slow&<tag></script>2";
        let dom_prefix = format!("shmb-{}", if minify_js { "m" } else { "u" });
        let mut rec_out = F6RecordingAsyncOutput::new();
        let rep = block_on_std(stream_page_async(
            &mb_ssr,
            &AsyncSsrRequest::new("/", "")
                .with_dom_prefix(&dom_prefix)
                .with_autostart(false)
                .with_deadline_ms(3_000),
            Arc::new(F6OptAMultiBatchTransport {
                fast_label: fast_val.to_owned(),
                slow_label: slow_val.to_owned(),
                slow_delay_ms: 80,
                defer_third: true,
            }),
            &mut rec_out,
        ))
        .expect("stream Option A multibatch");
        assert_eq!(rep.queries_completed, 2, "{mode}");
        assert_eq!(rep.queries_deferred, 1, "{mode}");
        assert_eq!(
            rec_out.observed.len(),
            2,
            "{mode}: Option A must stream 2 separate observed batches"
        );
        let html_str = String::from_utf8(rec_out.inner.bytes().to_vec()).unwrap();
        for (p, j) in &rec_out.observed {
            assert_eq!(p, &dom_prefix, "{mode}");
            assert!(
                !j.contains("</script>") && !j.contains("<ok>"),
                "{mode}: {j}"
            );
            assert!(html_str.contains(j), "{mode}");
        }
        let expected_consumed = f6_expected_consumed_from_observed(&rec_out.observed, false);

        // Also prepare a sparse prerender HTML page (via `prerender_route`) with zero queries completed.
        let prerendered = prerender_route(
            &mb_ssr,
            &SsrRequest::new("/", "")
                .with_dom_prefix(format!("shpre-{}", if minify_js { "m" } else { "u" }))
                .with_autostart(false),
        )
        .expect("prerender Option A");
        let prerender_html = render_prerendered_page_html(&prerendered);

        let fast_hits = Arc::new(AtomicUsize::new(0));
        let slow_hits = Arc::new(AtomicUsize::new(0));
        let def_hits = Arc::new(AtomicUsize::new(0));
        let fh_srv = Arc::clone(&fast_hits);
        let sh_srv = Arc::clone(&slow_hits);
        let dh_srv = Arc::clone(&def_hits);

        let mut routes = routes_from_ssr_bundle(&mb_ssr);
        routes.insert(
            "/".to_owned(),
            ("text/html; charset=utf-8".to_owned(), html_str.into_bytes()),
        );
        routes.insert(
            "/prerender".to_owned(),
            (
                "text/html; charset=utf-8".to_owned(),
                prerender_html.into_bytes(),
            ),
        );
        let srv = spawn_f6_http_server(routes, mb_ssr.csp.clone(), move |method, path, _body| {
            if method == "POST" && path == "/api/mb/fast" {
                fh_srv.fetch_add(1, Ordering::SeqCst);
                Some((
                    "application/json",
                    json!({ "label": "CSR-fast" }).to_string().into_bytes(),
                ))
            } else if method == "POST" && path == "/api/mb/slow" {
                sh_srv.fetch_add(1, Ordering::SeqCst);
                Some((
                    "application/json",
                    json!({ "label": "CSR-slow" }).to_string().into_bytes(),
                ))
            } else if method == "POST" && path == "/api/mb/deferred" {
                let n = dh_srv.fetch_add(1, Ordering::SeqCst) + 1;
                Some((
                    "application/json",
                    json!({ "label": format!("Deferred-Live-{n}") })
                        .to_string()
                        .into_bytes(),
                ))
            } else {
                None
            }
        });

        browser.navigate_and_wait(
            &format!("{}/", srv.origin()),
            "Boolean(document.querySelector('#app[data-wodget-ssr=\"true\"] .mb-slow'))",
        );

        let opt_a_script = format!(
            r#"(async () => {{
                const mod = await import('/dom-shell.mjs');
                const root = document.getElementById('app');
                const prefix = {prefix_json};
                const expectedConsumed = {expected_json};

                // Inject an UNRELATED sibling root + corrupted sibling replay script with a DIFFERENT prefix!
                const siblingRoot = document.createElement('div');
                siblingRoot.id = 'sibling-root';
                siblingRoot.dataset.wodgetSsr = 'true';
                siblingRoot.dataset.wodgetDomPrefix = 'other-sibling-prefix';
                document.body.appendChild(siblingRoot);
                const siblingBad = document.createElement('script');
                siblingBad.type = 'application/json';
                siblingBad.setAttribute('data-wodget-replay', 'other-sibling-prefix');
                siblingBad.textContent = '{{malformed sibling json';
                document.body.appendChild(siblingBad);

                // Save original valid replay scripts for restoring between strict rejection tests.
                const origScripts = Array.from(document.querySelectorAll(`script[data-wodget-replay="${{prefix}}"]`)).map((s) => s.textContent);
                const replaceReplays = (texts) => {{
                    for (const s of document.querySelectorAll(`script[data-wodget-replay="${{prefix}}"]`)) s.remove();
                    for (const txt of texts) {{
                        const el = document.createElement('script');
                        el.type = 'application/json';
                        el.setAttribute('data-wodget-replay', prefix);
                        el.textContent = txt;
                        document.body.appendChild(el);
                    }}
                }};

                const testStrictReject = async (label, texts) => {{
                    replaceReplays(texts);
                    let cbCalls = 0;
                    let errMsg = null;
                    try {{
                        await mod.mount(root, {{
                            config: './manifest.json',
                            confirmReplay: () => {{ cbCalls += 1; return true; }},
                        }});
                    }} catch (e) {{
                        errMsg = String(e && e.message || e);
                    }}
                    return {{ label, cbCalls, errMsg }};
                }};

                const badJson = await testStrictReject('malformed_json', ['{{broken']);
                const badRow = await testStrictReject('invalid_row', [JSON.stringify([{{ ...expectedConsumed[0], rogue_field: 1 }}])]);
                const badActor = await testStrictReject('mismatched_actor', [JSON.stringify([{{ ...expectedConsumed[0], actor: 99 }}])]);

                // Restore valid multi-batch replays (while malformed sibling script STILL exists!) -> MUST SUCCEED!
                const savedSsrNodes = Array.from(root.childNodes, (n) => n.cloneNode(true));
                replaceReplays(origScripts);
                let approvedReceipt = null;
                const handle = await mod.mount(root, {{
                    config: './manifest.json',
                    confirmReplay: (r) => {{
                        approvedReceipt = {{
                            version: r.version,
                            prefix: r.prefix,
                            pending: r.pending,
                            frozen: Object.isFrozen(r),
                            consumedFrozen: Object.isFrozen(r.consumed),
                            consumed: r.consumed.map((x) => ({{ ...x }})),
                        }};
                        return true;
                    }},
                }});
                const deadline = Date.now() + 5000;
                while (Date.now() < deadline) {{
                    if (root.querySelector('.mb-def')?.textContent === 'Deferred-Live-1') break;
                    await new Promise((r) => setTimeout(r, 25));
                }}
                await new Promise((r) => setTimeout(r, 80));
                const okState = {{
                    fastText: root.querySelector('.mb-fast')?.textContent,
                    slowText: root.querySelector('.mb-slow')?.textContent,
                    defText: root.querySelector('.mb-def')?.textContent,
                    stats: handle.getStats(),
                }};
                handle.unmount();

                // Ordinary fallback WITHOUT confirmReplay when replay is corrupted -> succeeds cleanly via CSR fallback!
                root.replaceChildren(...savedSsrNodes);
                delete root.dataset.wodgetHydrated;
                replaceReplays(['{{corrupted-for-fallback']);
                const fbHandle = await mod.mount(root, {{ config: './manifest.json' }});
                const fbDeadline = Date.now() + 5000;
                while (Date.now() < fbDeadline) {{
                    if (root.querySelector('.mb-fast')?.textContent === 'CSR-fast'
                        && root.querySelector('.mb-slow')?.textContent === 'CSR-slow') break;
                    await new Promise((r) => setTimeout(r, 25));
                }}
                const fbState = {{
                    fastText: root.querySelector('.mb-fast')?.textContent,
                    slowText: root.querySelector('.mb-slow')?.textContent,
                    stats: fbHandle.getStats(),
                }};
                fbHandle.unmount();
                return {{ badJson, badRow, badActor, approvedReceipt, okState, fbState }};
            }})()"#,
            prefix_json = serde_json::to_string(&dom_prefix).unwrap(),
            expected_json = serde_json::to_string(&expected_consumed).unwrap(),
        );

        let res_a = browser
            .cdp
            .eval_promise(&opt_a_script)
            .expect("eval Option A F5/F6");

        assert_eq!(res_a["badJson"]["cbCalls"], json!(0), "{mode}: {res_a}");
        assert!(
            res_a["badJson"]["errMsg"]
                .as_str()
                .unwrap_or("")
                .contains("malformed replay JSON"),
            "{mode}: {res_a}"
        );
        assert_eq!(res_a["badRow"]["cbCalls"], json!(0), "{mode}: {res_a}");
        assert!(
            res_a["badRow"]["errMsg"]
                .as_str()
                .unwrap_or("")
                .contains("unsupported field"),
            "{mode}: {res_a}"
        );
        assert_eq!(res_a["badActor"]["cbCalls"], json!(0), "{mode}: {res_a}");
        assert!(
            res_a["badActor"]["errMsg"]
                .as_str()
                .unwrap_or("")
                .contains("out of range"),
            "{mode}: {res_a}"
        );

        let ar = &res_a["approvedReceipt"];
        assert_eq!(ar["version"], json!(1), "{mode}: {ar}");
        assert_eq!(ar["prefix"], json!(dom_prefix), "{mode}: {ar}");
        assert_eq!(ar["pending"], json!(1), "{mode}: {ar}");
        assert_eq!(ar["frozen"], json!(true), "{mode}: {ar}");
        assert_eq!(ar["consumedFrozen"], json!(true), "{mode}: {ar}");
        assert_eq!(
            ar["consumed"],
            Value::Array(expected_consumed.clone()),
            "{mode}: Option A multi-batch receipt.consumed must match AsyncSsrOutput::replay_batch"
        );
        assert_eq!(res_a["okState"]["fastText"], json!(fast_val), "{mode}");
        assert_eq!(res_a["okState"]["slowText"], json!(slow_val), "{mode}");
        assert_eq!(
            res_a["okState"]["defText"],
            json!("Deferred-Live-1"),
            "{mode}"
        );
        assert_eq!(res_a["okState"]["stats"]["hydrated"], json!(true), "{mode}");
        assert_eq!(
            res_a["okState"]["stats"]["hydrationFallback"],
            json!(false),
            "{mode}"
        );

        // Ordinary fallback succeeded via CSR without confirmReplay
        assert_eq!(res_a["fbState"]["fastText"], json!("CSR-fast"), "{mode}");
        assert_eq!(res_a["fbState"]["slowText"], json!("CSR-slow"), "{mode}");
        assert_eq!(
            res_a["fbState"]["stats"]["hydrationFallback"],
            json!(true),
            "{mode}"
        );
        // fast & slow were hit ONLY by CSR fallback (1 each), NEVER by strict-hydrated mount!
        assert_eq!(fast_hits.load(Ordering::SeqCst), 1, "{mode}");
        assert_eq!(slow_hits.load(Ordering::SeqCst), 1, "{mode}");
        // deferred was hit once by strict-hydrated mount + once by CSR fallback = 2!
        assert_eq!(def_hits.load(Ordering::SeqCst), 2, "{mode}");

        // Sparse prerender acceptance in Option A
        browser.navigate_and_wait(
            &format!("{}/prerender", srv.origin()),
            "Boolean(document.querySelector('#app[data-wodget-ssr=\"true\"]'))",
        );
        let pre_a = browser
            .cdp
            .eval_promise(
                r#"(async () => {
                    const mod = await import('/dom-shell.mjs');
                    const root = document.getElementById('app');
                    let rec = null;
                    const h = await mod.mount(root, {
                        config: './manifest.json',
                        confirmReplay: (r) => {
                            rec = { version: r.version, pending: r.pending, consumedLen: r.consumed.length };
                            return true;
                        },
                    });
                    const st = h.getStats();
                    h.unmount();
                    return { rec, st };
                })()"#,
            )
            .expect("eval Option A sparse prerender");
        assert_eq!(pre_a["rec"]["version"], json!(1), "{mode}: {pre_a}");
        assert_eq!(pre_a["rec"]["consumedLen"], json!(0), "{mode}: {pre_a}");
        assert_eq!(pre_a["rec"]["pending"], json!(3), "{mode}: {pre_a}");
        assert_eq!(pre_a["st"]["hydrated"], json!(true), "{mode}: {pre_a}");
    }

    // ---- Part 2: Option B (per-actor) two-writer tx_id=1 + store updates + escaping + malformed + duplicate + schema + sibling + sparse prerender + fallback ----
    for minify_js in [false, true] {
        let mode = format!("per_actor-{}", if minify_js { "min" } else { "unmin" });
        let tw_ssr = f6_build_two_writers_bundle(Some(&runtime_dir), minify_js);

        let val_a = "a1</script><ok>";
        let val_b = "b1&<tag>";
        let dom_prefix = format!("patw-{}", if minify_js { "m" } else { "u" });
        let mut rec_out = F6RecordingAsyncOutput::new();
        let rep = block_on_std(stream_page_async(
            &tw_ssr,
            &AsyncSsrRequest::new("/", "")
                .with_dom_prefix(&dom_prefix)
                .with_autostart(false)
                .with_deadline_ms(3_000),
            Arc::new(SyncTransportAdapter::new(Arc::new(
                F6TwoWritersSpecialTransport::new(val_a, val_b),
            ))),
            &mut rec_out,
        ))
        .expect("stream Option B two-writers");
        assert_eq!(rep.queries_deferred, 0, "{mode}");
        assert_eq!(rec_out.observed.len(), 3, "{mode}");
        let html_str = String::from_utf8(rec_out.inner.bytes().to_vec()).unwrap();
        for (p, j) in &rec_out.observed {
            assert_eq!(p, &dom_prefix, "{mode}");
            assert!(
                !j.contains("</script>") && !j.contains("<ok>"),
                "{mode}: {j}"
            );
            assert!(html_str.contains(j), "{mode}");
        }
        let expected_consumed = f6_expected_consumed_from_observed(&rec_out.observed, true);

        // Sparse prerender HTML (zero completed queries -> sparse/empty per-actor envelopes)
        let prerendered = prerender_route(
            &tw_ssr,
            &SsrRequest::new("/", "")
                .with_dom_prefix(format!("papre-{}", if minify_js { "m" } else { "u" }))
                .with_autostart(false),
        )
        .expect("prerender Option B");
        let prerender_html = render_prerendered_page_html(&prerendered);

        let w1_hits = Arc::new(AtomicUsize::new(0));
        let w2_hits = Arc::new(AtomicUsize::new(0));
        let obs_hits = Arc::new(AtomicUsize::new(0));
        let w1_srv = Arc::clone(&w1_hits);
        let w2_srv = Arc::clone(&w2_hits);
        let obs_srv = Arc::clone(&obs_hits);

        let mut routes = routes_from_ssr_bundle(&tw_ssr);
        routes.insert(
            "/".to_owned(),
            ("text/html; charset=utf-8".to_owned(), html_str.into_bytes()),
        );
        routes.insert(
            "/prerender".to_owned(),
            (
                "text/html; charset=utf-8".to_owned(),
                prerender_html.into_bytes(),
            ),
        );
        let srv = spawn_f6_http_server(routes, tw_ssr.csp.clone(), move |method, path, _body| {
            if method == "POST" && path == "/api/w1" {
                w1_srv.fetch_add(1, Ordering::SeqCst);
                Some((
                    "application/json",
                    json!({ "val": "csr-a" }).to_string().into_bytes(),
                ))
            } else if method == "POST" && path == "/api/w2" {
                w2_srv.fetch_add(1, Ordering::SeqCst);
                Some((
                    "application/json",
                    json!({ "val": "csr-b" }).to_string().into_bytes(),
                ))
            } else if method == "POST" && path == "/api/obs" {
                obs_srv.fetch_add(1, Ordering::SeqCst);
                Some((
                    "application/json",
                    json!({ "tag": "csr-obs" }).to_string().into_bytes(),
                ))
            } else {
                None
            }
        });

        browser.navigate_and_wait(
            &format!("{}/", srv.origin()),
            "Boolean(document.querySelector('#app[data-wodget-ssr=\"true\"] .f2-obs'))",
        );

        let opt_b_script = format!(
            r#"(async () => {{
                const mod = await import('/dom-shell.mjs');
                const root = document.getElementById('app');
                const prefix = {prefix_json};
                const expectedConsumed = {expected_json};

                // Add unrelated sibling root + broken sibling envelope on same page -> MUST be ignored!
                const sibRoot = document.createElement('div');
                sibRoot.dataset.wodgetSsr = 'true';
                sibRoot.dataset.wodgetDomPrefix = 'unrelated-pa-sibling';
                document.body.appendChild(sibRoot);
                const sibBad = document.createElement('script');
                sibBad.type = 'application/json';
                sibBad.setAttribute('data-wodget-replay', 'a0');
                sibBad.setAttribute('data-wodget-prefix', 'unrelated-pa-sibling');
                sibBad.textContent = '{{broken sibling envelope';
                document.body.appendChild(sibBad);

                const origEnvs = Array.from(
                    document.querySelectorAll(`script[data-wodget-replay][data-wodget-prefix="${{prefix}}"]`)
                ).map((s) => ({{ tag: s.getAttribute('data-wodget-replay'), text: s.textContent }}));

                const setEnvs = (list) => {{
                    for (const s of document.querySelectorAll(`script[data-wodget-replay][data-wodget-prefix="${{prefix}}"]`)) {{
                        s.remove();
                    }}
                    for (const item of list) {{
                        const el = document.createElement('script');
                        el.type = 'application/json';
                        el.setAttribute('data-wodget-replay', item.tag);
                        el.setAttribute('data-wodget-prefix', prefix);
                        el.textContent = item.text;
                        document.body.appendChild(el);
                    }}
                }};

                const testReject = async (label, mutate) => {{
                    const copy = origEnvs.map((e) => ({{ ...e }}));
                    mutate(copy);
                    setEnvs(copy);
                    let cbCalls = 0;
                    let errMsg = null;
                    try {{
                        await mod.mount(root, {{
                            config: './manifest.json',
                            confirmReplay: () => {{ cbCalls += 1; return true; }},
                        }});
                    }} catch (e) {{
                        errMsg = String(e && e.message || e);
                    }}
                    return {{ label, cbCalls, errMsg }};
                }};

                const badJson = await testReject('malformed_json', (c) => {{ c[0].text = '{{broken'; }});
                const badActorIdx = await testReject('mismatched_actor_idx', (c) => {{
                    const obj = JSON.parse(c[0].text);
                    obj.actor_idx = 99;
                    c[0].text = JSON.stringify(obj);
                }});
                const badActorName = await testReject('mismatched_actor_name', (c) => {{
                    const obj = JSON.parse(c[0].text);
                    obj.actor_name = 'imposter_actor';
                    c[0].text = JSON.stringify(obj);
                }});
                const dupEnv = await testReject('duplicate_envelope', (c) => {{
                    c.push({{ ...c[0] }});
                }});
                const badSchema = await testReject('unsupported_schema', (c) => {{
                    const obj = JSON.parse(c[0].text);
                    obj.schema_version = 2;
                    c[0].text = JSON.stringify(obj);
                }});
                const badRow = await testReject('invalid_row', (c) => {{
                    const obj = JSON.parse(c[2].text);
                    obj.entries[0] = {{ ...obj.entries[0], unexpected_extra: true }};
                    c[2].text = JSON.stringify(obj);
                }});

                // Restore valid per-actor envelopes (with broken sibling STILL present!) -> MUST SUCCEED!
                const savedSsrNodes = Array.from(root.childNodes, (n) => n.cloneNode(true));
                setEnvs(origEnvs);
                let approvedReceipt = null;
                const handle = await mod.mount(root, {{
                    config: './manifest.json',
                    confirmReplay: (r) => {{
                        approvedReceipt = {{
                            version: r.version,
                            prefix: r.prefix,
                            pending: r.pending,
                            frozen: Object.isFrozen(r),
                            consumedFrozen: Object.isFrozen(r.consumed),
                            consumed: r.consumed.map((x) => ({{ ...x }})),
                        }};
                        return true;
                    }},
                }});
                await new Promise((r) => setTimeout(r, 120));
                const okState = {{
                    a: root.querySelector('.f2-a')?.textContent,
                    b: root.querySelector('.f2-b')?.textContent,
                    obs: root.querySelector('.f2-obs')?.textContent,
                    stats: handle.getStats(),
                }};
                handle.unmount();

                // Ordinary fallback WITHOUT confirmReplay when a2 envelope is corrupted -> recovers cleanly!
                root.replaceChildren(...savedSsrNodes);
                delete root.dataset.wodgetHydrated;
                const brokenForFb = origEnvs.map((e) => ({{ ...e }}));
                brokenForFb[2].text = '{{corrupt-a2';
                setEnvs(brokenForFb);
                const fbHandle = await mod.mount(root, {{ config: './manifest.json' }});
                const fbDeadline = Date.now() + 5000;
                while (Date.now() < fbDeadline) {{
                    if (root.querySelector('.f2-obs')?.textContent === 'csr-obs') break;
                    await new Promise((r) => setTimeout(r, 25));
                }}
                const fbState = {{
                    obs: root.querySelector('.f2-obs')?.textContent,
                    stats: fbHandle.getStats(),
                }};
                fbHandle.unmount();

                return {{ badJson, badActorIdx, badActorName, dupEnv, badSchema, badRow, approvedReceipt, okState, fbState }};
            }})()"#,
            prefix_json = serde_json::to_string(&dom_prefix).unwrap(),
            expected_json = serde_json::to_string(&expected_consumed).unwrap(),
        );

        let res_b = browser
            .cdp
            .eval_promise(&opt_b_script)
            .expect("eval Option B F5/F6");

        for (key, substr) in [
            ("badJson", "invalid per-actor replay JSON"),
            ("badActorIdx", "actor_idx mismatch"),
            ("badActorName", "actor_name mismatch"),
            ("dupEnv", "duplicate per-actor replay envelope"),
            ("badSchema", "unsupported per-actor replay schema_version"),
            ("badRow", "unsupported field"),
        ] {
            assert_eq!(res_b[key]["cbCalls"], json!(0), "{mode} {key}: {res_b}");
            assert!(
                res_b[key]["errMsg"].as_str().unwrap_or("").contains(substr),
                "{mode} {key}: expected `{substr}` in {}",
                res_b[key]["errMsg"]
            );
        }

        let ar = &res_b["approvedReceipt"];
        assert_eq!(ar["version"], json!(1), "{mode}: {ar}");
        assert_eq!(ar["prefix"], json!(dom_prefix), "{mode}: {ar}");
        assert_eq!(ar["pending"], json!(0), "{mode}: {ar}");
        assert_eq!(ar["frozen"], json!(true), "{mode}: {ar}");
        assert_eq!(ar["consumedFrozen"], json!(true), "{mode}: {ar}");
        assert_eq!(
            ar["consumed"],
            Value::Array(expected_consumed.clone()),
            "{mode}: Option B two-writer receipt.consumed must match AsyncSsrOutput::replay_batch"
        );
        // Verify both writer_a and writer_b store updates share tx_id=1 with distinct relay_batch
        let consumed_arr = ar["consumed"].as_array().unwrap();
        let store_updates: Vec<&Value> = consumed_arr
            .iter()
            .filter(|e| e["kind"] == "store_update")
            .collect();
        assert_eq!(store_updates.len(), 2, "{mode}: {consumed_arr:?}");
        assert_eq!(store_updates[0]["tx_id"], json!(1), "{mode}");
        assert_eq!(store_updates[1]["tx_id"], json!(1), "{mode}");
        assert_ne!(
            store_updates[0]["relay_batch"], store_updates[1]["relay_batch"],
            "{mode}"
        );

        assert_eq!(res_b["okState"]["a"], json!(val_a), "{mode}");
        assert_eq!(res_b["okState"]["b"], json!(val_b), "{mode}");
        assert_eq!(
            res_b["okState"]["obs"],
            json!(format!("obs-{val_a}-{val_b}")),
            "{mode}"
        );
        assert_eq!(res_b["okState"]["stats"]["hydrated"], json!(true), "{mode}");
        assert_eq!(
            res_b["okState"]["stats"]["hydrationFallback"],
            json!(false),
            "{mode}"
        );

        // Ordinary fallback succeeded for corrupted a2 while writers a0/a1 stayed hydrated (zero refetch!)
        assert_eq!(res_b["fbState"]["obs"], json!("csr-obs"), "{mode}");
        assert_eq!(
            res_b["fbState"]["stats"]["hydrationFallback"],
            json!(true),
            "{mode}"
        );
        assert_eq!(w1_hits.load(Ordering::SeqCst), 0, "{mode}");
        assert_eq!(w2_hits.load(Ordering::SeqCst), 0, "{mode}");
        assert!(
            obs_hits.load(Ordering::SeqCst) >= 1,
            "{mode}: fallback actor a2 must fetch /api/obs"
        );

        // Sparse prerender acceptance in Option B
        browser.navigate_and_wait(
            &format!("{}/prerender", srv.origin()),
            "Boolean(document.querySelector('#app[data-wodget-ssr=\"true\"]'))",
        );
        let pre_b = browser
            .cdp
            .eval_promise(
                r#"(async () => {
                    const mod = await import('/dom-shell.mjs');
                    const root = document.getElementById('app');
                    let rec = null;
                    const h = await mod.mount(root, {
                        config: './manifest.json',
                        confirmReplay: (r) => {
                            rec = { version: r.version, pending: r.pending, consumedLen: r.consumed.length };
                            return true;
                        },
                    });
                    const st = h.getStats();
                    h.unmount();
                    return { rec, st };
                })()"#,
            )
            .expect("eval Option B sparse prerender");
        assert_eq!(pre_b["rec"]["version"], json!(1), "{mode}: {pre_b}");
        assert_eq!(pre_b["rec"]["consumedLen"], json!(0), "{mode}: {pre_b}");
        assert_eq!(pre_b["rec"]["pending"], json!(3), "{mode}: {pre_b}");
        assert_eq!(pre_b["st"]["hydrated"], json!(true), "{mode}: {pre_b}");
    }

    let _ = fs::remove_dir_all(&runtime_dir);
}
