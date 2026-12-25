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

use actor_broker_checked::relay::{InvalidationEdge, RelayEdge, StoreReadGrant, StoreWriteGrant};
use actor_wasm_runtime::{
    Runtime,
    ir_bin::{
        EffectIntent, InvalidationInput, StoreUpdateInput, decode_program, decode_response_frame,
        encode::{
            encode_deliver_invalidation, encode_deliver_response, encode_deliver_store_update,
        },
    },
};
use fetch_broker_wasm::{
    Broker,
    unified::{
        InitRelaysInput, RouteInvalidationInput, RouteStoreWriteInput,
        decode_route_invalidation_output, decode_route_store_write_output, encode_init_relays,
        encode_route_invalidation, encode_route_store_write,
    },
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    env, fs,
    future::Future,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Command as ProcessCommand, Stdio},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    task::{Context, Poll, Wake, Waker},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use wodget::{
    check::Policy as WodgetPolicy,
    wasm::{RelayManifest, WasmBundle, WasmEmitOptions, compile_wasm},
    web::profile::Profile,
};
use wodget_ssr::{
    ApiResponse, AsyncSsrRequest, HttpApiHandler, InProcessActorEngine, InProcessBrokerEngine,
    SsrBundle, SsrHttpServerConfig, SsrQueryOutcome, SsrQueryRequest, SsrRequest, SsrTransport,
    SyncTransportAdapter, VecAsyncOutput, spawn_ssr_server, stream_page, stream_page_async,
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

    view in reader_slot {
      <div class="reader-box">
        <span class="reader-theme">{shared.theme}</span>
        <span class="reader-count">{shared.count}</span>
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
    let stub_rt = env::temp_dir().join(format!(
        "wodget-stage4-diff-stub-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&stub_rt).unwrap();
    fs::write(stub_rt.join("actor_wasm_runtime.wasm"), b"\0asm\x01\0\0\0").unwrap();
    fs::write(
        stub_rt.join("actor_wasm_runtime_core.wasm"),
        b"\0asm\x01\0\0\0",
    )
    .unwrap();
    fs::write(stub_rt.join("fetch_broker_wasm.wasm"), b"\0asm\x01\0\0\0").unwrap();

    let policy = WodgetPolicy::from_json(MULTI_ACTOR_OPTION_B_POLICY).expect("valid policy");
    let legacy_bundle = compile_wasm(
        MULTI_ACTOR_OPTION_B_SOURCE,
        &policy,
        Profile::Legacy,
        &WasmEmitOptions {
            enable_ssr: true,
            per_actor_isolation: false,
            runtime_dir: Some(stub_rt.clone()),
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
            runtime_dir: Some(stub_rt.clone()),
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile Option B bundle");
    let _ = fs::remove_dir_all(&stub_rt);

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
    let len = legacy_rt.set_input_bytes(&legacy_bundle.app_wir).unwrap();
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

    let mut reader_texts = Vec::new();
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
            let payload = encode_deliver_store_update(&StoreUpdateInput {
                store: store.clone(),
                field: field.clone(),
                relay_seq: routed.relay_seq,
                value_json: value_json.clone(),
            });
            let pl = actors[r as usize].set_input_bytes(&payload).unwrap();
            assert_eq!(actors[r as usize].deliver_store_update_from_input(pl), 0);
            if r == 1 {
                reader_texts.extend(collect_text_updates(actors[1].output()));
            }
        }
    }
    assert!(
        reader_texts.iter().any(|t| t == "dark") && reader_texts.iter().any(|t| t == "1"),
        "Option B reader DOM patches must match legacy single-VM B06 updates: {reader_texts:?}"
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
    let opt_b_bundle = compile_with_runtime(true, &runtime_dir);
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
    cdp.call("Page.navigate", json!({ "url": format!("{base_url}/") }))
        .expect("navigate to Option B SSR page");

    // Wait for Option B hydration to complete and verify zero double-fetch on initial load.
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
    assert_eq!(initial["stats"]["relayStoreWrites"], 0);
    assert_eq!(initial["stats"]["relayInvalidations"], 0);
    assert_eq!(initial["stats"]["isolatedActorFaults"], 0);
    assert_eq!(initial["stats"]["blockedAttacks"], 0);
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

    // Click writer's B06 `bump-btn` -> verify broker-mediated relay updates BOTH writer and reader DOM!
    let after_b06 = cdp
        .eval_promise(
            r#"(async () => {
                document.querySelector('.bump-btn').click();
                const deadline = Date.now() + 5000;
                while (Date.now() < deadline) {
                    if (document.querySelector('.reader-theme')?.textContent === 'dark'
                        && document.querySelector('.reader-count')?.textContent === '1') {
                        return {
                            ok: true,
                            writerTheme: document.querySelector('.writer-theme')?.textContent,
                            writerCount: document.querySelector('.writer-count')?.textContent,
                            readerTheme: document.querySelector('.reader-theme')?.textContent,
                            readerCount: document.querySelector('.reader-count')?.textContent,
                        };
                    }
                    await new Promise(r => setTimeout(r, 30));
                }
                return {
                    ok: false,
                    writerTheme: document.querySelector('.writer-theme')?.textContent,
                    readerTheme: document.querySelector('.reader-theme')?.textContent,
                    readerCount: document.querySelector('.reader-count')?.textContent,
                };
            })()"#,
        )
        .expect("evaluate live B06 relay");
    assert_eq!(
        after_b06["ok"], true,
        "live B06 store write must relay from writer to reader via CheckedRelayRouter: {after_b06}"
    );
    assert_eq!(after_b06["writerTheme"], "dark");
    assert_eq!(after_b06["readerTheme"], "dark");
    assert_eq!(after_b06["readerCount"], "1");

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
