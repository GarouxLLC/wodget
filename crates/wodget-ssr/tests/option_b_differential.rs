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
        InitRelaysInput, RouteInvalidationInput, RouteStoreWriteInput,
        decode_route_invalidation_output, decode_route_store_write_output, encode_init_relays,
        encode_route_invalidation, encode_route_store_write,
    },
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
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
    wasm::{ArtifactDigest, RelayManifest, WasmBundle, WasmEmitOptions, compile_wasm},
    web::profile::Profile,
};
use wodget_ssr::{
    ActorEngine, ApiResponse, AsyncSsrRequest, BrokerEngine, HttpApiHandler, InProcessActorEngine,
    InProcessBrokerEngine, ServedAsset, SsrBundle, SsrHttpServerConfig, SsrQueryOutcome,
    SsrQueryRequest, SsrRequest, SsrTransport, SyncTransportAdapter, VecAsyncOutput,
    spawn_ssr_server, stream_page, stream_page_async,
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

    let stub_rt = env::temp_dir().join(format!(
        "wodget-stage4-atomic-stub-{}-{}",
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

    let atomic_policy =
        WodgetPolicy::from_json(SSR_ATOMIC_BATCH_POLICY).expect("valid atomic SSR policy");
    let atomic_wasm = compile_wasm(
        SSR_ATOMIC_BATCH_SOURCE,
        &atomic_policy,
        Profile::Legacy,
        &WasmEmitOptions {
            enable_ssr: true,
            per_actor_isolation: true,
            runtime_dir: Some(stub_rt.clone()),
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile atomic SSR Option B bundle");
    let _ = fs::remove_dir_all(&stub_rt);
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
        assert_eq!(store_entries[0]["relay_batch"], 1);
        assert_eq!(store_entries[1]["store"], "shared");
        assert_eq!(store_entries[1]["field"], "count");
        assert_eq!(store_entries[1]["relay_seq"], 2);
        assert_eq!(store_entries[1]["value_json"], "1");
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
