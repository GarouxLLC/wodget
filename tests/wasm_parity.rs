//! Comprehensive deterministic unit tests and real headless Chromium CDP parity
//! tests for Wodget's first-class WebAssembly target (`src/backends/wasm/`):
//! - Exhaustive `HostAdapter::ALL` coverage
//! - Bundled binary image & `@font-face` assets with SHA-256 digests
//! - `compile-wasm-embed` shared-document `print_page` rejection
//! - Live Chromium verification of `examples/plan-review`, `examples/uix-presentation`,
//!   `examples/uix-document-editor` (in-WASM parse/editor/export), `visibility`,
//!   activation-gated `clipboard_write` & `print_page`, `external_open`, `range`
//!   snapping, and incremental NDJSON `Kind::Stream` via `gateway_capability_wasm.wasm`.
//!
//! Deterministic checks:
//!   cargo test --locked --test wasm_parity
//!
//! Real headless Chromium CDP parity suite:
//!   cargo test --locked --test wasm_parity -- --ignored --nocapture

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    io::{Read, Write},
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Command as ProcessCommand, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use wodget::{
    assets::bundle::AssetKind,
    check::Policy as WodgetPolicy,
    providers::host::HostAdapter,
    wasm::{
        WIR_MAGIC, WIR_VERSION, WasmEmitOptions, WasmManifest, compile_wasm, compile_wasm_embed,
    },
    web::profile::Profile,
};

#[path = "support/wasm_host.rs"]
mod wasm_host;

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn strip_js_comments(source: &str) -> String {
    let allocator = oxc_allocator::Allocator::default();
    let parsed = oxc_parser::Parser::new(&allocator, source, oxc_span::SourceType::mjs()).parse();
    if !parsed.errors.is_empty() {
        return source.to_owned();
    }
    let mut out = String::with_capacity(source.len());
    let mut cursor = 0usize;
    for comment in &parsed.program.comments {
        let start = comment.span.start as usize;
        let end = comment.span.end as usize;
        if start >= cursor && end <= source.len() {
            out.push_str(&source[cursor..start]);
            cursor = end;
        }
    }
    out.push_str(&source[cursor..]);
    out
}

fn contains_js_string(source: &str, value: &str) -> bool {
    source.contains(&format!("'{value}'"))
        || source.contains(&format!("\"{value}\""))
        || source.contains(&format!("`{value}`"))
}

fn unique_temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = env::temp_dir().join(format!(
        "wodget-wasm-parity-{label}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn screenshot_dir() -> PathBuf {
    if let Some(dir) = env::var_os("WODGET_WASM_PARITY_SCREENSHOT_DIR") {
        let p = PathBuf::from(dir);
        fs::create_dir_all(&p).unwrap();
        return p;
    }
    let dir = env::temp_dir().join("wodget-wasm-parity-screenshots");
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn assert_clean_wasm_bundle_dir(name: &str, out_dir: &Path) -> WasmManifest {
    assert!(
        !out_dir.join("app.js").exists(),
        "{name}: app.js must not be emitted"
    );
    assert!(
        !out_dir.join("ses.js").exists(),
        "{name}: ses.js must not be emitted"
    );

    let manifest_text = fs::read_to_string(out_dir.join("manifest.json")).expect("manifest.json");
    let manifest: WasmManifest =
        serde_json::from_str(&manifest_text).expect("valid WasmManifest JSON");
    assert!(!manifest.ses_required, "{name}: ses_required must be false");

    let wir_paths: Vec<String> = if let Some(modules) = &manifest.runtime.actor_modules {
        assert!(
            !out_dir.join("app.wir").exists(),
            "{name}: per-actor bundle must not emit aggregate app.wir"
        );
        modules
            .iter()
            .map(|m| {
                m.wir
                    .as_deref()
                    .expect("actor module wir path")
                    .trim_start_matches("./")
                    .to_owned()
            })
            .collect()
    } else {
        vec!["app.wir".to_owned()]
    };
    let mut wir_ver = None;
    for rel in &wir_paths {
        let wir = fs::read(out_dir.join(rel)).unwrap_or_else(|e| panic!("{name}: {rel}: {e}"));
        assert!(wir.len() > 16, "{name}: {rel} too small");
        assert_eq!(&wir[..4], WIR_MAGIC, "{name}: {rel} bad WIR1 magic");
        let v = u32::from_le_bytes(wir[4..8].try_into().unwrap());
        assert!(
            matches!(
                v,
                WIR_VERSION
                    | wodget::wasm::ir_encode::WIR_CAP_TABLE_VERSION
                    | wodget::wasm::ir_encode::WIR_LAYOUT_VERSION
                    | wodget::wasm::ir_encode::WIR_STORE_SCHEMA_VERSION
                    | wodget::wasm::ir_encode::WIR_FORMATTING_VERSION
            ),
            "{name}: unexpected WIR v{v} in {rel}"
        );
        if let Some(prev) = wir_ver {
            assert_eq!(prev, v, "{name}: mismatched WIR versions across slices");
        }
        wir_ver = Some(v);
    }
    if let Some(v) = wir_ver {
        assert_eq!(manifest.wir_version, v);
    }

    let shell = fs::read_to_string(out_dir.join("dom-shell.mjs")).expect("dom-shell.mjs");
    let shell_code = strip_js_comments(&shell);
    for forbidden in [
        "eval(",
        "new Function",
        "innerHTML",
        "outerHTML",
        "document.write",
        "insertAdjacentHTML",
        "ses.js",
        "app.js",
    ] {
        assert!(
            !shell_code.contains(forbidden),
            "{name}: dom-shell.mjs must not contain `{forbidden}`"
        );
    }

    for (rel, digest_entry) in &manifest.artifacts {
        assert_eq!(
            digest_entry.sha256.len(),
            64,
            "{name}: {rel} must have 64-hex sha256"
        );
        let disk_path = out_dir.join(rel);
        if rel.ends_with(".wasm") && !disk_path.exists() {
            // Externally hosted runtime catalog entry (no --runtime-dir).
            continue;
        }
        let disk_bytes = fs::read(&disk_path)
            .unwrap_or_else(|e| panic!("{name}: missing manifest artifact {rel}: {e}"));
        assert_eq!(
            disk_bytes.len(),
            digest_entry.bytes,
            "{name}: {rel} byte count mismatch"
        );
        assert_eq!(
            sha256_hex(&disk_bytes),
            digest_entry.sha256,
            "{name}: {rel} sha256 mismatch"
        );
    }
    manifest
}

const SERVICES_CONTROLS_STREAM_SOURCE: &str = r#"
app "WASM Parity Services Controls Stream" {
  layout workspace;

  type CopyText = text { max_utf8_bytes: 512; };
  type CopyStatus = enum { values: ["copied"]; };
  type PrintStatus = enum { values: ["requested"]; };
  type ScrollBlock = enum { values: ["start", "center", "end", "nearest"]; };
  type ScrollBehavior = enum { values: ["instant", "smooth"]; };
  type ScrollStatus = enum { values: ["applied", "not_mounted"]; };
  type ErrorCode = enum {
    values: ["denied", "unsupported", "invalid_input", "stale_owner", "stale_handle", "limit_exceeded", "busy", "io_failure", "activation_required", "unknown_completion"];
  };
  type Retry = enum { values: ["never", "explicit", "reconcile"]; };
  type Message = text { max_utf8_bytes: 512; };

  record Problem { code: ErrorCode; retry: Retry; message: Message; }
  record CopyInput { text: CopyText; }
  union CopyReply { Ok(CopyStatus); Error(Problem); }
  record PrintInput {}
  union PrintReply { Ok(PrintStatus); Error(Problem); }
  record ScrollInput { target: element_ref<element>; block: ScrollBlock; behavior: ScrollBehavior; }
  union ScrollReply { Ok(ScrollStatus); Error(Problem); }
  record VisInput { enabled: bool; threshold: number; }
  record VisEvent { visible: bool; }
  record ClockInput { interval_ms: number; }
  record ClockEvent { now: number; }
  record Opened {}
  record StreamQuery { channel: text; }
  record StreamChunk { seq: number; msg: text; }

  capability copy mutation(CopyInput) -> CopyReply;
  capability print mutation(PrintInput) -> PrintReply;
  capability scroll_target mutation(ScrollInput) -> ScrollReply;
  capability watch_vis view(VisInput) -> VisEvent;
  capability tick view(ClockInput) -> ClockEvent;
  capability open_ext mutation(text) -> Opened;
  capability events stream(StreamQuery) -> StreamChunk;

  style {
    body { font-family: system-ui, sans-serif; margin: 0; background: #f6f8fa; color: #1a2433; }
    .workspace { max-width: 960px; margin: 0 auto; padding: 20px; display: grid; gap: 14px; }
    .panel { background: #fff; border: 1px solid #d0d9e4; border-radius: 10px; padding: 14px; }
    .vis-box { height: 48px; background: #e3f2fd; border: 1px solid #90caf9; padding: 8px; }
    .scroll-box { max-height: 80px; overflow: auto; border: 1px solid #ccc; padding: 8px; }
    .spacer { height: 160px; }
  }

  actor main {
    uses copy, print, scroll_target, watch_vis, tick, open_ext, events;

    ref scroll_dest: element_ref<element>;

    state copy_status: text = "idle";
    state print_status: text = "idle";
    state ext_status: text = "idle";
    state scroll_status: text = "idle";
    state vis_state: text = "unknown";
    state clock_now: number = 0;
    state slider_val: number = 0.3;
    state selected_tags: list<text> = ["alpha"];
    state form_name: text = "";
    state form_status: text = "idle";
    state stream_log: list<text> = [];

    resource feed: StreamChunk = events(StreamQuery { channel: "live" }) ready on_chunk;

    action on_chunk(chunk: StreamChunk) {
      set stream_log = append(stream_log, text(chunk.seq) + ":" + chunk.msg);
    }

    action on_copy(res: outcome<CopyReply>) {
      match (res) {
        Returned(reply) => {
          match (reply) {
            Ok(v) => { set copy_status = text(v); }
            Error(e) => { set copy_status = text(e.code); }
          }
        }
        _ => { set copy_status = "failed"; }
      }
    }

    action on_print(res: outcome<PrintReply>) {
      match (res) {
        Returned(reply) => {
          match (reply) {
            Ok(v) => { set print_status = text(v); }
            Error(e) => { set print_status = text(e.code); }
          }
        }
        _ => { set print_status = "failed"; }
      }
    }

    action open_bad() {
      await settled res = open_ext("https://evil.example/steal");
      match (res) {
        Returned(_) => { set ext_status = "opened_bad"; }
        Failed(_) => { set ext_status = "rejected_bad"; }
        _ => { set ext_status = "other_bad"; }
      }
    }

    action open_good() {
      await settled res = open_ext("https://docs.example.test/guide");
      match (res) {
        Returned(_) => { set ext_status = "opened_good"; }
        Failed(_) => { set ext_status = "rejected_good"; }
        _ => { set ext_status = "other_good"; }
      }
    }

    action do_scroll() {
      await settled res = scroll_target(ScrollInput {
        target: scroll_dest,
        block: ScrollBlock::literal("nearest"),
        behavior: ScrollBehavior::literal("instant")
      });
      match (res) {
        Returned(reply) => {
          match (reply) {
            Ok(v) => { set scroll_status = text(v); }
            Error(e) => { set scroll_status = text(e.code); }
          }
        }
        _ => { set scroll_status = "failed"; }
      }
    }

    action on_vis(ev: VisEvent) {
      set vis_state = if ev.visible then "visible" else "hidden";
    }

    action on_clock(ev: ClockEvent) {
      set clock_now = ev.now;
    }

    action on_form_invalid(ev: FormValidationEvent) {
      set form_status = "invalid:" + text(length(ev.issues));
    }

    action on_form_submit() {
      set form_status = "submitted:" + form_name;
    }

    view {
      <section class="panel">
        <h1>WASM Parity Services, Controls &amp; NDJSON Stream</h1>
        <div class="vis-wrap">
          <host
            class="vis-box"
            capability="watch_vis"
            value={VisInput { enabled: true, threshold: 0.1 }}
            on:event={on_vis(event)}
          ></host>
        </div>
        <host
          class="clock-host"
          capability="tick"
          value={ClockInput { interval_ms: 60000 }}
          on:event={on_clock(event)}
        ></host>
        <p class="vis-status">{vis_state}</p>
        <p class="clock-status">{clock_now}</p>

        <button
          class="btn-copy"
          activate:click={copy(CopyInput { text: CopyText::literal("hello-wasm-clipboard") })}
          on:activation={on_copy(event)}
        >Copy</button>
        <span class="copy-status">{copy_status}</span>

        <button
          class="btn-print"
          activate:click={print(PrintInput {})}
          on:activation={on_print(event)}
        >Print</button>
        <span class="print-status">{print_status}</span>

        <button class="btn-ext-bad" on:click={open_bad()}>Open Bad</button>
        <button class="btn-ext-good" on:click={open_good()}>Open Good</button>
        <span class="ext-status">{ext_status}</span>

        <button class="btn-scroll" on:click={do_scroll()}>Scroll</button>
        <span class="scroll-status">{scroll_status}</span>
        <div class="scroll-box" scroll-root="true">
          <div class="spacer"></div>
          <p class="scroll-dest" ref={scroll_dest}>Destination</p>
        </div>
      </section>

      <section class="panel">
        <h2>Native Controls</h2>
        <label>Range
          <input class="range-input" type="range" min="0" max="1" step="0.3" bind:value={slider_val}>
        </label>
        <output class="range-val">{slider_val}</output>

        <label>Tags
          <select class="multi-select" multiple="true" bind:value={selected_tags}>
            <option value="alpha">Alpha</option>
            <option value="beta">Beta</option>
            <option value="gamma">Gamma</option>
          </select>
        </label>
        <output class="select-val">{join(selected_tags, ",")}</output>

        <form class="test-form" on:invalid={on_form_invalid(event)} on:submit={on_form_submit()}>
          <input class="req-input" type="text" required="true" bind:value={form_name}>
          <button class="btn-submit" type="submit">Submit</button>
        </form>
        <output class="form-status">{form_status}</output>
      </section>

      <section class="panel">
        <h2>NDJSON Stream</h2>
        <p class="stream-status">{feed.status}</p>
        <ul class="stream-items">
          {#each stream_log as entry key entry}
            <li class="stream-entry">{entry}</li>
          {/each}
        </ul>
      </section>
    }
  }
}
"#;

const SERVICES_CONTROLS_STREAM_POLICY: &str = r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "scalars": {
    "CopyText": { "kind": "text", "max_utf8_bytes": 512 },
    "CopyStatus": { "kind": "enum", "values": ["copied"] },
    "PrintStatus": { "kind": "enum", "values": ["requested"] },
    "ScrollBlock": { "kind": "enum", "values": ["start", "center", "end", "nearest"] },
    "ScrollBehavior": { "kind": "enum", "values": ["instant", "smooth"] },
    "ScrollStatus": { "kind": "enum", "values": ["applied", "not_mounted"] },
    "ErrorCode": {
      "kind": "enum",
      "values": ["denied", "unsupported", "invalid_input", "stale_owner", "stale_handle", "limit_exceeded", "busy", "io_failure", "activation_required", "unknown_completion"]
    },
    "Retry": { "kind": "enum", "values": ["never", "explicit", "reconcile"] },
    "Message": { "kind": "text", "max_utf8_bytes": 512 }
  },
  "records": {
    "Problem": {
      "code": { "record": "ErrorCode" },
      "retry": { "record": "Retry" },
      "message": { "record": "Message" }
    },
    "CopyInput": { "text": { "record": "CopyText" } },
    "PrintInput": {},
    "ScrollInput": {
      "target": { "elementref": "element" },
      "block": { "record": "ScrollBlock" },
      "behavior": { "record": "ScrollBehavior" }
    },
    "VisInput": { "enabled": "bool", "threshold": "number" },
    "VisEvent": { "visible": "bool" },
    "ClockInput": { "interval_ms": "number" },
    "ClockEvent": { "now": "number" },
    "Opened": {},
    "StreamQuery": { "channel": "text" },
    "StreamChunk": { "seq": "number", "msg": "text" }
  },
  "unions": {
    "CopyReply": { "Ok": { "record": "CopyStatus" }, "Error": { "record": "Problem" } },
    "PrintReply": { "Ok": { "record": "PrintStatus" }, "Error": { "record": "Problem" } },
    "ScrollReply": { "Ok": { "record": "ScrollStatus" }, "Error": { "record": "Problem" } }
  },
  "providers": {
    "copy": { "transport": "host", "adapter": "clipboard_write", "path": "" },
    "print": { "transport": "host", "adapter": "print_page", "path": "" },
    "scroll_target": { "transport": "host", "adapter": "scroll_to", "path": "" },
    "watch_vis": { "transport": "host", "adapter": "visibility", "path": "" },
    "tick": { "transport": "host", "adapter": "relative_clock", "path": "" },
    "open_ext": { "transport": "host", "adapter": "external_open", "configuration": { "hosts": ["docs.example.test"] } },
    "events": { "transport": "ndjson", "path": "/api/events/stream" }
  },
  "operations": {
    "copy": { "kind": "mutation", "input": { "record": "CopyInput" }, "output": { "record": "CopyReply" }, "binding": "copy" },
    "print": { "kind": "mutation", "input": { "record": "PrintInput" }, "output": { "record": "PrintReply" }, "binding": "print" },
    "scroll_target": { "kind": "mutation", "input": { "record": "ScrollInput" }, "output": { "record": "ScrollReply" }, "binding": "scroll_target" },
    "watch_vis": { "kind": "view", "input": { "record": "VisInput" }, "output": { "record": "VisEvent" }, "binding": "watch_vis" },
    "tick": { "kind": "view", "input": { "record": "ClockInput" }, "output": { "record": "ClockEvent" }, "binding": "tick" },
    "open_ext": { "kind": "mutation", "input": "text", "output": { "record": "Opened" }, "binding": "open_ext" },
    "events": { "kind": "stream", "input": { "record": "StreamQuery" }, "output": { "record": "StreamChunk" }, "binding": "events" }
  },
  "actors": {
    "main": {
      "reads": [],
      "uses": ["copy", "print", "scroll_target", "watch_vis", "tick", "open_ext", "events"]
    }
  }
}"#;

// ============================================================================
// DETERMINISTIC RUST UNIT / CLI TESTS
// ============================================================================

#[test]
fn all_host_adapters_compile_cleanly_through_compile_wasm_without_app_js_or_ses_js() {
    assert_eq!(
        HostAdapter::ALL.len(),
        24,
        "expected 24 closed host adapters including document preview"
    );

    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let wodget_bin = PathBuf::from(env!("CARGO_BIN_EXE_wodget"));
    let out_base = unique_temp_dir("all29");

    let mut covered: BTreeSet<String> = BTreeSet::new();

    // 1. Real repository apps compiled via `wodget compile-wasm`.
    let cli_apps: [(&str, &str, &str, Option<&str>, bool); 10] = [
        (
            "document-review",
            "examples/document-review/app.wodget",
            "examples/document-review/policy.json",
            Some("web-uix-1"),
            true,
        ),
        (
            "uix-document-editor",
            "examples/uix-document-editor.wodget",
            "examples/uix-document-editor-policy.json",
            Some("web-uix-1"),
            false,
        ),
        (
            "uix-document-reader",
            "examples/uix-document-reader.wodget",
            "examples/uix-document-reader-policy.json",
            Some("web-uix-1"),
            false,
        ),
        (
            "plan-review",
            "examples/plan-review/app.wodget",
            "examples/plan-review/policy.json",
            Some("web-uix-1"),
            true,
        ),
        (
            "crm",
            "examples/crm/app.wodget",
            "examples/crm/policy.json",
            None,
            false,
        ),
        (
            "ui-menu",
            "examples/ui-menu/app.wodget",
            "examples/ui-menu/policy.json",
            Some("web-uix-1"),
            true,
        ),
        (
            "ui-notices",
            "examples/ui-notices/app.wodget",
            "examples/ui-notices/policy.json",
            Some("web-uix-1"),
            true,
        ),
        (
            "interactive-map",
            "examples/wasm-actor-prototype/apps/interactive-map/app.wodget",
            "examples/wasm-actor-prototype/apps/interactive-map/policy.json",
            None,
            false,
        ),
        (
            "viz-force-graph",
            "examples/viz-force-graph/app.wodget",
            "examples/viz-force-graph/policy.json",
            Some("web-uix-1"),
            false,
        ),
        (
            "canvas-board",
            "examples/canvas-board/app.wodget",
            "examples/canvas-board/policy.json",
            Some("web-uix-1"),
            true,
        ),
    ];

    for (name, source, policy, profile, use_root) in cli_apps {
        let out_dir = out_base.join(name);
        let policy_path = repo_root.join(policy);
        let policy_text = fs::read_to_string(&policy_path).expect("read example policy");
        let parsed_policy = WodgetPolicy::from_json(&policy_text).expect("parse example policy");
        let uses_doc_md = parsed_policy.providers.values().any(|p| {
            p.transport == wodget::providers::Transport::Neutral
                && p.configuration
                    .as_ref()
                    .and_then(|c| c.get("binding"))
                    .and_then(Value::as_str)
                    == Some(wodget::providers::neutral::doc_markdown::BINDING_ID)
        });
        let mut cmd = ProcessCommand::new(&wodget_bin);
        cmd.current_dir(&repo_root);
        if let Some(p) = profile {
            cmd.arg(format!("--profile={p}"));
        }
        if use_root {
            cmd.arg("--root").arg(&repo_root);
        }
        if uses_doc_md {
            let doc_wasm_bytes = fs::read(locate_or_build_doc_markdown_wasm(&repo_root)).unwrap();
            let doc_digest = sha256_hex(&doc_wasm_bytes);
            let (pkg, approval) =
                wodget::providers::neutral::doc_markdown::package_and_approval_for_policy(
                    &parsed_policy,
                    &doc_digest,
                )
                .expect("doc_markdown package & approval");
            let pkg_path = out_base.join(format!("{name}-package.json"));
            let app_path = out_base.join(format!("{name}-approval.json"));
            fs::write(&pkg_path, serde_json::to_string_pretty(&pkg).unwrap()).unwrap();
            fs::write(&app_path, serde_json::to_string_pretty(&approval).unwrap()).unwrap();
            cmd.arg(format!("--provider-package={}", pkg_path.display()));
            cmd.arg(format!("--provider-approval={}", app_path.display()));
        }
        cmd.arg("compile-wasm")
            .arg(repo_root.join(source))
            .arg(&policy_path)
            .arg(&out_dir);
        let output = cmd.output().expect("run compile-wasm");
        assert!(
            output.status.success(),
            "{name}: compile-wasm failed:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let manifest = assert_clean_wasm_bundle_dir(name, &out_dir);
        let app_shell = fs::read_to_string(out_dir.join("dom-shell.mjs")).expect("dom-shell.mjs");
        for host_op in manifest.host_ops.values() {
            assert!(
                contains_js_string(&app_shell, &host_op.adapter),
                "{name}: tree-shaken dom-shell.mjs missing handler for declared adapter `{}`",
                host_op.adapter
            );
            covered.insert(host_op.adapter.clone());
        }
    }

    // 2. Services, native controls & NDJSON stream app covering the remaining 4 HostAdapters
    //    (`print_page`, `scroll_to`, `visibility`, `relative_clock`) plus `clipboard_write` & `external_open`.
    let svc_policy =
        WodgetPolicy::from_json(SERVICES_CONTROLS_STREAM_POLICY).expect("parse services policy");
    let svc_bundle = compile_wasm(
        SERVICES_CONTROLS_STREAM_SOURCE,
        &svc_policy,
        Profile::Uix1,
        &WasmEmitOptions::default(),
    )
    .expect("compile services/controls/stream app via compile_wasm");
    let svc_dir = out_base.join("services-controls-stream");
    svc_bundle.write_to(&svc_dir).unwrap();
    let svc_manifest = assert_clean_wasm_bundle_dir("services-controls-stream", &svc_dir);
    for host_op in svc_manifest.host_ops.values() {
        covered.insert(host_op.adapter.clone());
    }
    assert!(
        svc_manifest
            .routes
            .iter()
            .any(|r| r.path == "/api/events/stream" && r.ndjson),
        "expected ndjson stream route in manifest"
    );

    // 2b. Minimal tile_map app covering the `tile_map` HostAdapter via `compile_wasm`.
    let tile_map_source = r#"
app "Tile Map Parity" {
  layout stack;
  record TileMapMarker {
    id: text;
    label: text;
    lat: number;
    lon: number;
    color: text;
    radius: number;
    dimmed: bool;
    tier: text;
  }
  record TileMapArc {
    id: text;
    from_lat: number;
    from_lon: number;
    to_lat: number;
    to_lon: number;
    color: text;
    dashed: bool;
  }
  record TileMapScene {
    center_lat: number;
    center_lon: number;
    zoom: number;
    markers: list<TileMapMarker>;
    arcs: list<TileMapArc>;
    selected_id: text;
    show_labels: bool;
    command: text;
    command_seq: number;
  }
  record TileMapEvent {
    kind: text;
    marker_id: text;
    center_lat: number;
    center_lon: number;
    zoom: number;
  }
  capability world_map view(TileMapScene) -> TileMapEvent;
  actor main {
    uses world_map;
    state selected: text = "";
    action on_map(ev: TileMapEvent) {
      set selected = ev.marker_id;
    }
    view {
      <host capability="world_map" value={TileMapScene {
        center_lat: 29.76,
        center_lon: -95.36,
        zoom: 4,
        markers: [],
        arcs: [],
        selected_id: selected,
        show_labels: true,
        command: "",
        command_seq: 0
      }} on:event={on_map(event)}></host>
    }
  }
}
"#;
    let tile_map_policy = WodgetPolicy::from_json(
        r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {
    "TileMapMarker": {
      "id": "text", "label": "text", "lat": "number", "lon": "number",
      "color": "text", "radius": "number", "dimmed": "bool", "tier": "text"
    },
    "TileMapArc": {
      "id": "text", "from_lat": "number", "from_lon": "number",
      "to_lat": "number", "to_lon": "number", "color": "text", "dashed": "bool"
    },
    "TileMapScene": {
      "center_lat": "number", "center_lon": "number", "zoom": "number",
      "markers": { "list": { "record": "TileMapMarker" } },
      "arcs": { "list": { "record": "TileMapArc" } },
      "selected_id": "text", "show_labels": "bool", "command": "text", "command_seq": "number"
    },
    "TileMapEvent": {
      "kind": "text", "marker_id": "text", "center_lat": "number", "center_lon": "number", "zoom": "number"
    }
  },
  "providers": {
    "world_map": {
      "transport": "host",
      "adapter": "tile_map",
      "configuration": {
        "tile_origin": "'self'",
        "tile_path_template": "/tiles/{z}/{x}/{y}.png",
        "min_zoom": 1,
        "max_zoom": 16,
        "attribution": "Synthetic Tiles"
      }
    }
  },
  "operations": {
    "world_map": {
      "kind": "view",
      "binding": "world_map",
      "input": { "record": "TileMapScene" },
      "output": { "record": "TileMapEvent" }
    }
  },
  "actors": {
    "main": { "reads": [], "uses": ["world_map"] }
  }
}"#,
    )
    .expect("parse tile_map policy");
    let tile_bundle = compile_wasm(
        tile_map_source,
        &tile_map_policy,
        Profile::Uix1,
        &WasmEmitOptions::default(),
    )
    .expect("compile tile_map app via compile_wasm");
    let tile_dir = out_base.join("tile-map");
    tile_bundle.write_to(&tile_dir).unwrap();
    let tile_manifest = assert_clean_wasm_bundle_dir("tile-map", &tile_dir);
    assert!(tile_manifest.dom_shell_features.has_tile_map);
    let tile_adapter_ref = tile_manifest
        .runtime
        .adapters
        .get("tile_map")
        .expect("tile_map manifest must pin runtime.adapters.tile_map");
    assert_eq!(tile_adapter_ref.module, "./adapters/tile-map.mjs");
    assert_eq!(tile_adapter_ref.feature, "has_tile_map");
    let tile_adapter_js = tile_bundle
        .extra_text_files
        .get("adapters/tile-map.mjs")
        .expect("tile_map bundle must emit standalone adapters/tile-map.mjs");
    assert!(tile_adapter_js.contains("export function mountAdapter("));
    assert_eq!(tile_adapter_ref.bytes, tile_adapter_js.len());
    for host_op in tile_manifest.host_ops.values() {
        covered.insert(host_op.adapter.clone());
    }

    // Compare the actual registry with the union of compiled manifests.
    let expected: BTreeSet<String> = HostAdapter::ALL
        .iter()
        .map(|a| a.name().to_owned())
        .collect();
    let missing: Vec<&String> = expected.difference(&covered).collect();
    assert!(
        missing.is_empty(),
        "missing HostAdapter variants in compile-wasm parity check: {missing:?}"
    );
    assert_eq!(covered, expected);

    // Verify the services bundle contains every inline adapter it declares and emits 0 lazy rich adapters.
    let svc_shell = &svc_bundle.dom_shell_mjs;
    for host_op in svc_manifest.host_ops.values() {
        assert!(
            contains_js_string(svc_shell, &host_op.adapter),
            "services dom-shell.mjs missing declared adapter `{}`",
            host_op.adapter
        );
    }
    assert!(
        svc_manifest.runtime.adapters.is_empty(),
        "services bundle must declare 0 lazy rich adapters"
    );
    assert!(
        !svc_bundle
            .extra_text_files
            .keys()
            .any(|k| k.starts_with("adapters/")),
        "services bundle must emit 0 adapters/*.mjs files"
    );
    assert_eq!(
        wodget::wasm::dom_shell::emit_for(tile_manifest.dom_shell_features),
        wodget::wasm::dom_shell::emit_for(tile_manifest.dom_shell_features.without_lazy_adapters()),
        "rich host-view feature flags must add 0 bytes to dom-shell.mjs"
    );

    // These are artifact checks. Real interactions run in the CDP suite.
    let full_shell = wodget::wasm::dom_shell::emit_all();
    let staged =
        wodget::wasm::dom_shell::emit_staged_csr(wodget::wasm::dom_shell::DomShellFeatures {
            has_hydration: false,
            has_per_actor_isolation: true,
            ..wodget::wasm::dom_shell::DomShellFeatures::all()
        })
        .unwrap();
    let all_lazy = wodget::wasm::dom_shell::emit_adapter_modules(
        wodget::wasm::dom_shell::DomShellFeatures::all(),
        true,
    );
    assert_eq!(all_lazy.len(), 6);
    for adapter in HostAdapter::ALL {
        assert!(
            contains_js_string(&staged, adapter.name()),
            "staged isolated shell missing adapter reference {}",
            adapter.name()
        );
        assert!(
            contains_js_string(&full_shell, adapter.name()),
            "dom_shell::emit_all() missing handler reference for HostAdapter `{}`",
            adapter.name()
        );
    }

    let _ = fs::remove_dir_all(&out_base);
}

#[test]
fn plan_review_and_uix_presentation_compile_wasm_with_bundled_assets_and_sha256_digests() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let wodget_bin = PathBuf::from(env!("CARGO_BIN_EXE_wodget"));
    let out_base = unique_temp_dir("assets-and-plan-review");

    // 1. examples/plan-review
    let pr_dir = out_base.join("plan-review");
    let pr_out = ProcessCommand::new(&wodget_bin)
        .current_dir(&repo_root)
        .arg("--profile=web-uix-1")
        .arg("--root")
        .arg(&repo_root)
        .arg("compile-wasm")
        .arg(repo_root.join("examples/plan-review/app.wodget"))
        .arg(repo_root.join("examples/plan-review/policy.json"))
        .arg(&pr_dir)
        .output()
        .expect("compile plan-review");
    assert!(
        pr_out.status.success(),
        "plan-review compile-wasm failed: {}",
        String::from_utf8_lossy(&pr_out.stderr)
    );
    let pr_manifest = assert_clean_wasm_bundle_dir("plan-review", &pr_dir);
    assert!(
        !pr_manifest.host_ops.contains_key("reader"),
        "plan-review renders via ordinary .wodget DocumentReaderView without host reader adapter"
    );
    assert_eq!(pr_manifest.runtime_profile, "core");
    assert_eq!(
        pr_manifest.host_ops.get("copy").map(|h| h.adapter.as_str()),
        Some("clipboard_write")
    );
    assert!(
        pr_manifest
            .routes
            .iter()
            .any(|r| r.path == "/demo-api/review_version"),
        "expected /demo-api/review_version route in plan-review manifest"
    );

    // 2. examples/uix-presentation (bundled WebP image + TTF font + OFL license!)
    let pres_dir = out_base.join("uix-presentation");
    let pres_out = ProcessCommand::new(&wodget_bin)
        .current_dir(&repo_root)
        .arg("--profile=web-uix-1")
        .arg("--root")
        .arg(&repo_root)
        .arg("compile-wasm")
        .arg(repo_root.join("examples/uix-presentation/app.wodget"))
        .arg(repo_root.join("examples/uix-presentation/policy.json"))
        .arg(&pres_dir)
        .output()
        .expect("compile uix-presentation");
    assert!(
        pres_out.status.success(),
        "uix-presentation compile-wasm failed: {}",
        String::from_utf8_lossy(&pres_out.stderr)
    );
    let pres_manifest = assert_clean_wasm_bundle_dir("uix-presentation", &pres_dir);
    assert!(
        pres_manifest.assets.len() >= 2,
        "expected bundled image and font assets in manifest.assets, got: {:?}",
        pres_manifest.assets
    );
    let has_image = pres_manifest
        .assets
        .values()
        .any(|a| a.kind == AssetKind::Image && a.path.starts_with("assets/"));
    let font_entry = pres_manifest
        .assets
        .values()
        .find(|a| a.kind == AssetKind::Font && a.path.starts_with("assets/"))
        .expect("expected bundled font entry in manifest.assets");
    assert!(has_image, "expected bundled image entry in manifest.assets");
    assert!(
        !font_entry.licenses.is_empty(),
        "expected upstream license file(s) recorded for bundled font"
    );

    for entry in pres_manifest.assets.values() {
        let on_disk = fs::read(pres_dir.join(&entry.path))
            .unwrap_or_else(|e| panic!("missing bundled asset {}: {e}", entry.path));
        assert_eq!(on_disk.len(), entry.bytes);
        assert_eq!(sha256_hex(&on_disk), entry.sha256);
        let art = pres_manifest
            .artifacts
            .get(&entry.path)
            .expect("asset must also be in manifest.artifacts");
        assert_eq!(art.sha256, entry.sha256);
        for lic in &entry.licenses {
            let lic_bytes = fs::read(pres_dir.join(lic))
                .unwrap_or_else(|e| panic!("missing license file {lic}: {e}"));
            assert!(!lic_bytes.is_empty());
        }
    }

    let css = fs::read_to_string(pres_dir.join("app.css")).expect("app.css");
    assert!(
        css.contains("@font-face") && css.contains(&font_entry.path),
        "app.css must contain @font-face pointing to {}",
        font_entry.path
    );
    let html = fs::read_to_string(pres_dir.join("index.html")).expect("index.html");
    assert!(
        html.contains("font-src 'self'") && html.contains(&font_entry.path),
        "index.html must preload bundled font with font-src 'self'"
    );

    let _ = fs::remove_dir_all(&out_base);
}

#[test]
fn compile_wasm_embed_rejects_print_page_matching_shared_document_policy() {
    let policy =
        WodgetPolicy::from_json(SERVICES_CONTROLS_STREAM_POLICY).expect("parse services policy");

    // Standalone compile succeeds with print_page.
    let standalone = compile_wasm(
        SERVICES_CONTROLS_STREAM_SOURCE,
        &policy,
        Profile::Uix1,
        &WasmEmitOptions::default(),
    )
    .expect("standalone compile_wasm must allow print_page");
    assert_eq!(
        standalone
            .manifest
            .host_ops
            .get("print")
            .map(|h| h.adapter.as_str()),
        Some("print_page")
    );

    // Embedded compile MUST reject print_page with SHARED_DOCUMENT_PROFILE!
    let err = compile_wasm_embed(SERVICES_CONTROLS_STREAM_SOURCE, &policy, Profile::Uix1)
        .err()
        .expect("compile_wasm_embed must reject print_page");
    assert_eq!(
        err.code, "SHARED_DOCUMENT_PROFILE",
        "unexpected error code for embed print_page: {err}"
    );
}

// ============================================================================
// REAL HEADLESS CHROMIUM CDP PARITY TESTS (1280x860)
// ============================================================================

fn locate_or_build_wasm(
    repo_root: &Path,
    env_var: &str,
    crate_dir: &str,
    wasm_name: &str,
) -> PathBuf {
    if let Some(explicit) = env::var_os(env_var) {
        let p = PathBuf::from(explicit);
        if p.is_file() {
            return p;
        }
    }
    let staged = env_var == "WODGET_STAGED_BROKER_WASM";
    let mut target = repo_root.join(crate_dir).join("target");
    if staged {
        target.push("candidate");
    }
    let built = target.join("wasm32-wasip1/release").join(wasm_name);
    if built.is_file() {
        return built;
    }
    let manifest = repo_root.join(crate_dir).join("Cargo.toml");
    assert!(
        manifest.is_file(),
        "missing {wasm_name}: set {env_var} or ensure {} exists",
        manifest.display()
    );
    let mut command = ProcessCommand::new("cargo");
    command.arg("build").arg("--target-dir").arg(&target);
    if staged {
        command.args(["--features", "candidate-host"]);
    }
    let status = command
        .args([
            "--locked",
            "--release",
            "--target",
            "wasm32-wasip1",
            "--manifest-path",
        ])
        .arg(&manifest)
        .status()
        .expect("invoke cargo build for wasm32-wasip1");
    assert!(status.success(), "failed to build {}", manifest.display());
    built
}

fn locate_or_build_doc_markdown_wasm(repo_root: &Path) -> PathBuf {
    if let Some(explicit) = env::var_os("WODGET_DOC_MARKDOWN_WASM") {
        let p = PathBuf::from(explicit);
        assert!(
            p.is_file(),
            "WODGET_DOC_MARKDOWN_WASM points to missing file: {}",
            p.display()
        );
        return p;
    }
    let built = repo_root
        .join("crates/doc-capabilities/target/wasm32-unknown-unknown/release/doc_markdown_v1.wasm");
    if built.is_file() {
        return built;
    }
    let manifest = repo_root.join("crates/doc-capabilities/Cargo.toml");
    assert!(
        manifest.is_file(),
        "missing doc_markdown_v1.wasm manifest at {}",
        manifest.display()
    );
    let status = ProcessCommand::new("cargo")
        .args([
            "build",
            "--locked",
            "--release",
            "--target",
            "wasm32-unknown-unknown",
            "--manifest-path",
        ])
        .arg(&manifest)
        .status()
        .expect("invoke cargo build for doc_markdown_v1.wasm");
    assert!(status.success(), "failed to build {}", manifest.display());
    assert!(
        built.is_file(),
        "missing doc_markdown_v1.wasm at {}",
        built.display()
    );
    built
}

fn stage_runtime_dir(label: &str, actor_wasm: &[u8], broker_wasm: &[u8]) -> PathBuf {
    let dir = unique_temp_dir(label);
    fs::write(dir.join("actor_wasm_runtime.wasm"), actor_wasm).unwrap();
    fs::write(dir.join("fetch_broker_wasm.wasm"), broker_wasm).unwrap();
    dir
}

fn load_dir_into_static(dir: &Path, prefix: &str, out: &mut BTreeMap<String, (String, Vec<u8>)>) {
    fn walk(base: &Path, cur: &Path, prefix: &str, out: &mut BTreeMap<String, (String, Vec<u8>)>) {
        for entry in fs::read_dir(cur).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if path.is_dir() {
                walk(base, &path, prefix, out);
            } else {
                let rel = path
                    .strip_prefix(base)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                let mime = match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
                    "html" => "text/html; charset=utf-8",
                    "css" => "text/css; charset=utf-8",
                    "mjs" | "js" => "text/javascript; charset=utf-8",
                    "json" => "application/json",
                    "wasm" => "application/wasm",
                    "webp" => "image/webp",
                    "png" => "image/png",
                    "jpg" | "jpeg" => "image/jpeg",
                    "ttf" => "font/ttf",
                    "woff2" => "font/woff2",
                    "txt" => "text/plain; charset=utf-8",
                    _ => "application/octet-stream",
                };
                let url_path = format!("{prefix}/{rel}");
                out.insert(url_path, (mime.to_owned(), fs::read(&path).unwrap()));
            }
        }
    }
    walk(dir, dir, prefix, out);
}

type DynamicHandler =
    Box<dyn Fn(&str, &str, &[u8], &mut TcpStream) -> bool + Send + Sync + 'static>;

struct ParityServer {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
    unauthorized_hits: Arc<AtomicUsize>,
}

impl ParityServer {
    fn start(static_files: BTreeMap<String, (String, Vec<u8>)>, dynamic: DynamicHandler) -> Self {
        let listener =
            TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = stop.clone();
        let unauthorized_hits = Arc::new(AtomicUsize::new(0));
        let unauth_bg = unauthorized_hits.clone();
        let files = Arc::new(static_files);
        let dyn_handler = Arc::new(dynamic);

        let handle = thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let f = files.clone();
                        let d = dyn_handler.clone();
                        let u = unauth_bg.clone();
                        thread::spawn(move || {
                            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                            let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
                            let mut buf = Vec::new();
                            let mut tmp = [0u8; 4096];
                            let header_end;
                            loop {
                                match stream.read(&mut tmp) {
                                    Ok(0) | Err(_) => return,
                                    Ok(n) => {
                                        buf.extend_from_slice(&tmp[..n]);
                                        if let Some(pos) =
                                            buf.windows(4).position(|w| w == b"\r\n\r\n")
                                        {
                                            header_end = pos + 4;
                                            break;
                                        }
                                        if buf.len() > 65_536 {
                                            return;
                                        }
                                    }
                                }
                            }
                            let header_str = String::from_utf8_lossy(&buf[..header_end]);
                            let mut lines = header_str.lines();
                            let req_line = lines.next().unwrap_or("");
                            let mut parts = req_line.split_whitespace();
                            let method = parts.next().unwrap_or("GET").to_owned();
                            let raw_target = parts.next().unwrap_or("/");
                            let path = raw_target.split('?').next().unwrap_or("/").to_owned();
                            let content_len: usize = lines
                                .filter_map(|l| l.split_once(':'))
                                .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                                .and_then(|(_, v)| v.trim().parse().ok())
                                .unwrap_or(0);
                            while buf.len() < header_end + content_len {
                                match stream.read(&mut tmp) {
                                    Ok(0) | Err(_) => break,
                                    Ok(n) => buf.extend_from_slice(&tmp[..n]),
                                }
                            }
                            let body = &buf[header_end..(header_end + content_len).min(buf.len())];

                            if d(&method, &path, body, &mut stream) {
                                return;
                            }
                            let lookup = if path == "/" {
                                "/index.html".to_owned()
                            } else {
                                path.clone()
                            };
                            if let Some((mime, bytes)) = f.get(&lookup) {
                                write_http(&mut stream, 200, mime, bytes);
                                return;
                            }
                            if path != "/favicon.ico" {
                                u.fetch_add(1, Ordering::SeqCst);
                            }
                            write_http(
                                &mut stream,
                                403,
                                "application/json",
                                br#"{"error":"forbidden"}"#,
                            );
                        });
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    // Chromium may abandon a loopback preconnect before accept.
                    Err(e)
                        if matches!(
                            e.kind(),
                            std::io::ErrorKind::ConnectionAborted
                                | std::io::ErrorKind::ConnectionReset
                                | std::io::ErrorKind::Interrupted
                        ) =>
                    {
                        continue;
                    }
                    Err(e) => panic!("accept parity request on {addr}: {e}"),
                }
            }
        });
        Self {
            addr,
            stop,
            handle: Some(handle),
            unauthorized_hits,
        }
    }

    fn origin(&self) -> String {
        format!("http://127.0.0.1:{}", self.addr.port())
    }
}

impl Drop for ParityServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = TcpStream::connect(self.addr);
        if let Some(h) = self.handle.take() {
            let result = h.join();
            if !thread::panicking() {
                result.expect("parity listener");
            }
        }
    }
}

fn write_http(stream: &mut TcpStream, status: u16, mime: &str, body: &[u8]) {
    let reason = if status == 200 { "OK" } else { "Forbidden" };
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(body);
}

fn with_chromium(
    label: &str,
    f: impl FnOnce(&mut CdpClient) -> Result<(), Box<dyn std::error::Error>>,
) {
    let browser_bin = find_browser();
    let work_dir = unique_temp_dir(label);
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
        .expect("launch Chromium");

    let active_port_file = profile_dir.join("DevToolsActivePort");
    let res = (|| -> Result<(), Box<dyn std::error::Error>> {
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
        let run_res = f(&mut cdp);
        let _ = cdp.call("Browser.close", json!({}));
        run_res
    })();

    for _ in 0..25 {
        if let Ok(Some(_)) = child.try_wait() {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
    for _ in 0..25 {
        if let Ok(Some(_)) = child.try_wait() {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    let _ = fs::remove_dir_all(&work_dir);
    if let Err(err) = res {
        panic!("Chromium CDP parity test `{label}` failed: {err}");
    }
}

fn assert_zero_js_and_zero_errors(cdp: &mut CdpClient) -> Result<(), Box<dyn std::error::Error>> {
    let resources = cdp.eval_json("performance.getEntriesByType('resource').map(e => e.name)")?;
    for entry in resources.as_array().ok_or("missing resource list")? {
        let url = entry.as_str().unwrap_or("");
        assert!(!url.contains("app.js"), "must not load app.js: {url}");
        assert!(!url.contains("ses.js"), "must not load ses.js: {url}");
    }
    assert!(
        cdp.console_errors.is_empty(),
        "unexpected browser console errors: {:?}",
        cdp.console_errors
    );
    Ok(())
}

// Exercise the production CLI by default. A development-only broker needs
// an explicit catalog so its host ABI is known before packaging validation.
fn compile_linked_example(name: &str, runtime: &Path, out: &Path) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let dir = root.join("examples").join(name);
    let source = dir.join("app.wodget");
    let policy = dir.join("policy.json");
    if let Some(catalog) = wasm_host::catalog(runtime) {
        let linked = wodget::source_files::load(&source, Some(&root)).unwrap();
        let policy = WodgetPolicy::from_json(&fs::read_to_string(policy).unwrap()).unwrap();
        let bundle = wodget::wasm::compile_wasm_linked(
            &linked,
            &policy,
            Profile::Uix1,
            None,
            &WasmEmitOptions {
                runtime_dir: Some(runtime.to_owned()),
                runtime_catalog: Some(catalog),
                ..WasmEmitOptions::default()
            },
        )
        .unwrap();
        assert_eq!(bundle.manifest.host_abi_version, Some(1));
        bundle.write_to(out).unwrap();
        return;
    }
    let output = ProcessCommand::new(env!("CARGO_BIN_EXE_wodget"))
        .current_dir(&root)
        .arg("--profile=web-uix-1")
        .arg("--root")
        .arg(&root)
        .arg(format!("--runtime-dir={}", runtime.display()))
        .arg("compile-wasm")
        .arg(source)
        .arg(policy)
        .arg(out)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "compile {name} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
#[ignore = "requires real Chromium and freshly built actor_wasm_runtime.wasm + fetch_broker_wasm.wasm"]
fn chromium_plan_review_wasm_parity() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let actor_wasm = fs::read(locate_or_build_wasm(
        &repo_root,
        "WODGET_ACTOR_WASM",
        "crates/actor-wasm-runtime",
        "actor_wasm_runtime.wasm",
    ))
    .unwrap();
    let broker_wasm = fs::read(locate_or_build_wasm(
        &repo_root,
        "WODGET_STAGED_BROKER_WASM",
        "crates/fetch-broker-wasm",
        "fetch_broker_wasm.wasm",
    ))
    .unwrap();

    let rt_dir = stage_runtime_dir("cdp-plan-review-rt", &actor_wasm, &broker_wasm);
    let out_dir = unique_temp_dir("cdp-plan-review-bundle");
    compile_linked_example("plan-review", &rt_dir, &out_dir);
    let _ = fs::remove_dir_all(&rt_dir);

    let mut files = BTreeMap::new();
    load_dir_into_static(&out_dir, "", &mut files);
    files.insert(
        "/actor_wasm_runtime.wasm".to_owned(),
        ("application/wasm".to_owned(), actor_wasm),
    );
    files.insert(
        "/fetch_broker_wasm.wasm".to_owned(),
        ("application/wasm".to_owned(), broker_wasm),
    );

    let fixture = Arc::new(wodget::fixture::Fixture::default());
    let srv = ParityServer::start(
        files,
        Box::new(move |method, path, body, stream| {
            if method == "POST" && path == "/demo-api/review_version" {
                match fixture.query_readonly(path, body) {
                    Ok(val) => {
                        let payload = serde_json::to_vec(&val).unwrap();
                        write_http(stream, 200, "application/json", &payload);
                        return true;
                    }
                    Err(code) => {
                        write_http(stream, code, "application/json", br#"{"error":"fixture"}"#);
                        return true;
                    }
                }
            }
            false
        }),
    );

    let shot_path = screenshot_dir().join("plan-review-wasm-parity.png");
    let origin = srv.origin();
    with_chromium("cdp-plan-review", |cdp| {
        cdp.call("Page.navigate", json!({ "url": format!("{origin}/") }))?;
        wait_until(
            cdp,
            "document.documentElement?.dataset?.ready === 'true' && document.body?.innerText.includes('Release plan') && document.body?.innerText.includes('Release immediately.') && document.body?.innerText.includes('Version 1 ready')",
            "plan-review v1 did not load from document_fixture::review_version in DocumentReaderView",
        )?;

        // Switch to Version 2!
        cdp.eval_json("document.querySelector('button.version-two').click()")?;
        wait_until(
            cdp,
            "document.body.innerText.includes('Version 2 ready') && document.body.innerText.includes('Run the validation checklist before release.') && document.body.innerText.includes('Keep an audit record of the decision.')",
            "plan-review did not switch to v2 from document_fixture::review_version",
        )?;

        // Toggle version comparison diff view and verify hunks render!
        cdp.eval_json("document.querySelector('button.compare').click()")?;
        wait_until(
            cdp,
            "document.body.innerText.includes('Release immediately.') && document.body.innerText.includes('Run the validation checklist before release.')",
            "plan-review version diff comparison did not render",
        )?;
        cdp.eval_json("document.querySelector('button.compare').click()")?;

        // Add an overall comment in CommentComposer!
        cdp.eval_json(
            "const ta = document.querySelector('.review-comments textarea'); ta.focus(); true",
        )?;
        for ch in "Checklist verified in WASM".chars() {
            cdp.dispatch_char(ch)?;
        }
        cdp.eval_json(
            "document.querySelector('.review-comments .ui-comment-composer button').click()",
        )?;
        wait_until(
            cdp,
            "document.body.innerText.includes('Checklist verified in WASM') && document.body.innerText.includes('Comment saved')",
            "comment was not saved in plan-review",
        )?;

        // Click Approve!
        cdp.eval_json("document.querySelector('button.approve').click()")?;
        wait_until(
            cdp,
            "(document.querySelector('output.decision')?.textContent || '').includes('Version 2: approved')",
            "Approve decision did not update",
        )?;

        assert_zero_js_and_zero_errors(cdp)?;
        assert_eq!(srv.unauthorized_hits.load(Ordering::SeqCst), 0);

        save_screenshot(cdp, &shot_path)?;
        println!(
            "Screenshot: {} | Plan review running via WASM DocumentReaderView + document_fixture",
            shot_path.display()
        );
        Ok(())
    });

    let _ = fs::remove_dir_all(&out_dir);
}

#[test]
#[ignore = "requires real Chromium and freshly built actor_wasm_runtime.wasm + fetch_broker_wasm.wasm"]
fn chromium_uix_presentation_bundled_assets_wasm_parity() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let actor_wasm = fs::read(locate_or_build_wasm(
        &repo_root,
        "WODGET_ACTOR_WASM",
        "crates/actor-wasm-runtime",
        "actor_wasm_runtime.wasm",
    ))
    .unwrap();
    let broker_wasm = fs::read(locate_or_build_wasm(
        &repo_root,
        "WODGET_STAGED_BROKER_WASM",
        "crates/fetch-broker-wasm",
        "fetch_broker_wasm.wasm",
    ))
    .unwrap();

    let rt_dir = stage_runtime_dir("cdp-presentation-rt", &actor_wasm, &broker_wasm);
    let out_dir = unique_temp_dir("cdp-presentation-bundle");
    compile_linked_example("uix-presentation", &rt_dir, &out_dir);
    let _ = fs::remove_dir_all(&rt_dir);

    let mut files = BTreeMap::new();
    load_dir_into_static(&out_dir, "", &mut files);
    files.insert(
        "/actor_wasm_runtime.wasm".to_owned(),
        ("application/wasm".to_owned(), actor_wasm),
    );
    files.insert(
        "/fetch_broker_wasm.wasm".to_owned(),
        ("application/wasm".to_owned(), broker_wasm),
    );

    let srv = ParityServer::start(files, Box::new(|_, _, _, _| false));
    let shot_path = screenshot_dir().join("uix-presentation-wasm-parity.png");
    let origin = srv.origin();

    with_chromium("cdp-uix-presentation", |cdp| {
        cdp.call("Page.navigate", json!({ "url": format!("{origin}/") }))?;
        wait_until(
            cdp,
            "document.documentElement?.dataset?.ready === 'true' && document.querySelectorAll('img.company-image').length === 2",
            "uix-presentation did not render company cards",
        )?;

        // Verify all bundled <img> elements finished loading with real dimensions AND @font-face loaded!
        let asset_check = cdp.eval_promise(
            r#"(async () => {
              await document.fonts.ready;
              const imgs = Array.from(document.querySelectorAll('img.company-image'));
              for (const img of imgs) {
                if (!img.complete) {
                  await new Promise((res) => { img.addEventListener('load', res, { once: true }); img.addEventListener('error', res, { once: true }); });
                }
              }
              const loadedFonts = Array.from(document.fonts).filter(f => f.status === 'loaded').map(f => f.family);
              return {
                imgCount: imgs.length,
                allComplete: imgs.every(i => i.complete && i.naturalWidth > 0 && i.naturalHeight > 0),
                widths: imgs.map(i => i.naturalWidth),
                loadedFonts,
              };
            })()"#,
        )?;
        assert_eq!(
            asset_check["allComplete"].as_bool(),
            Some(true),
            "bundled images failed to load: {asset_check}"
        );
        assert!(
            !asset_check["loadedFonts"]
                .as_array()
                .unwrap_or(&vec![])
                .is_empty(),
            "expected bundled @font-face to load: {asset_check}"
        );

        // Exercise interactive state updates.
        cdp.eval_json("document.querySelector('button.update').click()")?;
        wait_until(
            cdp,
            "document.body.innerText.includes('Synthetic amount updated') && document.body.innerText.includes('24,000.00')",
            "amount update did not render",
        )?;

        assert_zero_js_and_zero_errors(cdp)?;
        assert_eq!(srv.unauthorized_hits.load(Ordering::SeqCst), 0);

        save_screenshot(cdp, &shot_path)?;
        println!(
            "Screenshot: {} | Presentation app with bundled WebP images and TTF font",
            shot_path.display()
        );
        Ok(())
    });

    let _ = fs::remove_dir_all(&out_dir);
}

#[test]
#[ignore = "requires real Chromium and freshly built actor_wasm_runtime.wasm + fetch_broker_wasm.wasm + doc_markdown_v1.wasm"]
fn chromium_document_editor_codecs_wasm_parity() {
    use wodget::providers::neutral::doc_markdown;
    use wodget::wasm::compile_wasm_neutral;

    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let actor_wasm = fs::read(locate_or_build_wasm(
        &repo_root,
        "WODGET_ACTOR_WASM",
        "crates/actor-wasm-runtime",
        "actor_wasm_runtime.wasm",
    ))
    .unwrap();
    let broker_wasm = fs::read(locate_or_build_wasm(
        &repo_root,
        "WODGET_BROKER_WASM",
        "crates/fetch-broker-wasm",
        "fetch_broker_wasm.wasm",
    ))
    .unwrap();
    let doc_md_wasm = fs::read(locate_or_build_doc_markdown_wasm(&repo_root)).unwrap();
    let doc_md_digest = sha256_hex(&doc_md_wasm);

    let source = fs::read_to_string(repo_root.join("examples/uix-document-editor.wodget")).unwrap();
    let policy_text =
        fs::read_to_string(repo_root.join("examples/uix-document-editor-policy.json")).unwrap();
    let policy = WodgetPolicy::from_json(&policy_text).expect("parse editor policy");
    let (inputs, approval) = doc_markdown::admission_for_policy(&policy, &doc_md_digest)
        .expect("doc_markdown admission");
    let op_ids = doc_markdown::op_ids_for_policy(&policy);

    let rt_dir = stage_runtime_dir("cdp-doc-editor-rt", &actor_wasm, &broker_wasm);
    let bundle = compile_wasm_neutral(
        &source,
        &policy,
        Profile::Uix1,
        &inputs,
        &approval,
        &WasmEmitOptions {
            embed: true,
            runtime_dir: Some(rt_dir.clone()),
            runtime_catalog: wasm_host::catalog(&rt_dir),
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile uix-document-editor with confined doc_markdown_v1.wasm");
    let _ = fs::remove_dir_all(&rt_dir);

    let out_dir = unique_temp_dir("cdp-doc-editor-bundle");
    bundle.write_to(&out_dir).unwrap();

    let mut files = BTreeMap::new();
    load_dir_into_static(&out_dir, "", &mut files);
    files.insert(
        "/actor_wasm_runtime.wasm".to_owned(),
        ("application/wasm".to_owned(), actor_wasm),
    );
    files.insert(
        "/fetch_broker_wasm.wasm".to_owned(),
        ("application/wasm".to_owned(), broker_wasm),
    );
    files.insert(
        "/platform-caps/doc-markdown-v1.wasm".to_owned(),
        ("application/wasm".to_owned(), doc_md_wasm),
    );
    let host_html = r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; connect-src 'self'; img-src 'self'; font-src 'none'; base-uri 'none'; form-action 'none'; object-src 'none'">
<title>Visual document editor (ConfinedWasm)</title>
<link rel="stylesheet" href="/app.css">
</head>
<body>
<main id="app" class="workspace"></main>
<script type="module" src="/host-mount.mjs"></script>
</body>
</html>"#;
    let host_mount = format!(
        r#"import {{ mount }} from '/dom-shell.mjs';
const handle = await mount(document.getElementById('app'), {{
  config: '/manifest.json',
  disableAmbientFetch: true,
  capabilities: {{
    '{binding}': {{
      kind: 'wasm',
      url: '/platform-caps/doc-markdown-v1.wasm',
      opIds: {op_ids_json},
    }},
  }},
}});
globalThis.__WODGET_WASM__ = handle;
document.documentElement.dataset.ready = 'true';
"#,
        binding = doc_markdown::BINDING_ID,
        op_ids_json = serde_json::to_string(&op_ids).unwrap(),
    );
    files.insert(
        "/index.html".to_owned(),
        (
            "text/html; charset=utf-8".to_owned(),
            host_html.as_bytes().to_vec(),
        ),
    );
    files.insert(
        "/host-mount.mjs".to_owned(),
        (
            "text/javascript; charset=utf-8".to_owned(),
            host_mount.into_bytes(),
        ),
    );

    let fixture = Arc::new(wodget::fixture::Fixture::default());
    let srv = ParityServer::start(
        files,
        Box::new(move |method, path, body, stream| {
            if method == "POST" && path == "/demo-api/document_load" {
                match fixture.query_readonly(path, body) {
                    Ok(val) => {
                        let payload = serde_json::to_vec(&val).unwrap();
                        write_http(stream, 200, "application/json", &payload);
                        return true;
                    }
                    Err(code) => {
                        write_http(stream, code, "application/json", br#"{"error":"fixture"}"#);
                        return true;
                    }
                }
            }
            false
        }),
    );

    let shot_path = screenshot_dir().join("doc-editor-wasm-parity.png");
    let origin = srv.origin();

    with_chromium("cdp-doc-editor", |cdp| {
        cdp.call("Page.navigate", json!({ "url": format!("{origin}/") }))?;
        wait_until(
            cdp,
            "document.documentElement?.dataset?.ready === 'true' && document.querySelector('.editor-surface [role=\"textbox\"] .doc-root p[contenteditable=\"true\"]') !== null && document.querySelector('.editor-surface .doc-root strong')?.textContent === 'formatted' && (document.querySelector('.doc-outline')?.innerText || '').includes('Project notes')",
            "document_editor did not mount OP_SYNC_HOST record editor with formatted inline and outline",
        )?;

        // 1. Finding 7b: Typing inside <strong>formatted</strong> preserves bold mark and neighboring runs!
        cdp.eval_json(
            r#"(() => {
              const p = document.querySelector('.editor-surface .doc-root p');
              const strong = p.querySelector('strong');
              const tn = strong && strong.firstChild;
              p.focus();
              const sel = document.getSelection();
              sel.setBaseAndExtent(tn, tn.data.length, tn, tn.data.length);
              return true;
            })()"#,
        )?;
        for ch in " live".chars() {
            cdp.dispatch_char(ch)?;
        }
        wait_until(
            cdp,
            "document.querySelector('.editor-surface .doc-root p strong')?.textContent === 'formatted live' && document.querySelector('.editor-surface .doc-root p')?.textContent === 'A formatted live synthetic document.'",
            "typing inside <strong> did not preserve structured inline formatting",
        )?;

        // 2. Finding 7a: Editing heading preserves & updates `outline` in emitted Changed doc!
        cdp.eval_json(
            r#"(() => {
              const h1 = document.querySelector('.editor-surface .doc-root h1');
              const tn = h1 && h1.firstChild;
              h1.focus();
              const sel = document.getSelection();
              sel.setBaseAndExtent(tn, tn.data.length, tn, tn.data.length);
              return true;
            })()"#,
        )?;
        for ch in " v2".chars() {
            cdp.dispatch_char(ch)?;
        }
        wait_until(
            cdp,
            "(document.querySelector('.doc-outline')?.innerText || '').includes('Project notes v2')",
            "emitted Changed record did not preserve updated heading outline",
        )?;

        // 3. Finding 7c: Selection-aware plain-text paste replaces selected word & preserves <strong>!
        cdp.eval_json(
            r#"(() => {
              const p = document.querySelector('.editor-surface .doc-root p');
              p.focus();
              const lastText = Array.from(p.childNodes).find(n => n.nodeType === 3 && n.nodeValue.includes('synthetic'));
              const idx = lastText.nodeValue.indexOf('synthetic');
              const sel = document.getSelection();
              sel.setBaseAndExtent(lastText, idx, lastText, idx + 'synthetic'.length);
              const dt = new DataTransfer();
              dt.setData('text/plain', 'verified');
              p.dispatchEvent(new ClipboardEvent('paste', { clipboardData: dt, bubbles: true, cancelable: true }));
              return true;
            })()"#,
        )?;
        wait_until(
            cdp,
            "document.querySelector('.editor-surface .doc-root p')?.textContent === 'A formatted live verified document.' && document.querySelector('.editor-surface .doc-root p strong')?.textContent === 'formatted live'",
            "selection-aware plain-text paste did not replace selection while preserving <strong>",
        )?;

        // HTML paste must still be rejected cleanly!
        cdp.eval_json(
            r#"(() => {
              const p = document.querySelector('.editor-surface .doc-root p');
              const dt = new DataTransfer();
              dt.setData('text/plain', 'bad');
              dt.setData('text/html', '<b>bad</b>');
              p.dispatchEvent(new ClipboardEvent('paste', { clipboardData: dt, bubbles: true, cancelable: true }));
              return true;
            })()"#,
        )?;
        wait_until(
            cdp,
            "(document.querySelector('.status')?.textContent || '') === 'paste_rejected'",
            "HTML paste was not rejected with paste_rejected",
        )?;

        // 4. Finding 7e: Incremental Undo & Redo preserve formatting and revert/restore exact paste!
        cdp.eval_json("document.querySelector('button.undo').click()")?;
        wait_until(
            cdp,
            "document.querySelector('.editor-surface .doc-root p')?.textContent === 'A formatted live synthetic document.' && document.querySelector('.editor-surface .doc-root p strong')?.textContent === 'formatted live'",
            "incremental undo did not revert plain-text paste with formatting intact",
        )?;
        cdp.eval_json("document.querySelector('button.redo').click()")?;
        wait_until(
            cdp,
            "document.querySelector('.editor-surface .doc-root p')?.textContent === 'A formatted live verified document.'",
            "incremental redo did not restore plain-text paste",
        )?;

        // 5. Measure typing keystroke latency and retained byte-bounded incremental undo history!
        cdp.eval_json(
            r#"(() => {
              const p = document.querySelector('.editor-surface .doc-root p');
              p.focus();
              const lastText = Array.from(p.childNodes).reverse().find(n => n.nodeType === 3);
              const sel = document.getSelection();
              sel.setBaseAndExtent(lastText, lastText.nodeValue.length, lastText, lastText.nodeValue.length);
              return true;
            })()"#,
        )?;
        let mut latencies_ms: Vec<f64> = Vec::new();
        for ch in " Fast incremental typing check 1234567890.".chars() {
            let t0 = Instant::now();
            cdp.dispatch_char(ch)?;
            latencies_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        }
        wait_until(
            cdp,
            "document.querySelector('.editor-surface .doc-root p')?.textContent.includes('Fast incremental typing check 1234567890.')",
            "burst typing did not commit cleanly",
        )?;
        let metrics = cdp.eval_json(
            r#"(() => {
              const host = document.querySelector('.editor-surface [role="textbox"]');
              return {
                undoEntries: Number(host.dataset.undoEntries || -1),
                undoBytes: Number(host.dataset.undoBytes || -1),
                redoEntries: Number(host.dataset.redoEntries || -1),
                redoBytes: Number(host.dataset.redoBytes || -1),
                budgetBytes: Number(host.dataset.historyBudgetBytes || -1),
              };
            })()"#,
        )?;
        let undo_entries = metrics["undoEntries"].as_u64().unwrap();
        let undo_bytes = metrics["undoBytes"].as_u64().unwrap();
        let budget_bytes = metrics["budgetBytes"].as_u64().unwrap();
        assert!(
            (40..=64).contains(&undo_entries),
            "expected bounded incremental undo entries (40..=64), got {undo_entries}"
        );
        assert!(
            undo_bytes > 0 && undo_bytes <= budget_bytes && undo_bytes < 16_384,
            "expected compact incremental undo history (< 16 KiB, <= {budget_bytes} B), got {undo_bytes} B"
        );
        latencies_ms.sort_by(|a, b| a.total_cmp(b));
        let p50 = latencies_ms[latencies_ms.len() / 2];
        let p95 = latencies_ms[(latencies_ms.len() * 95) / 100];
        let max_ms = *latencies_ms.last().unwrap();
        println!(
            "Editor typing metrics (42 chars): p50={p50:.2}ms p95={p95:.2}ms max={max_ms:.2}ms | undoEntries={undo_entries} undoBytes={undo_bytes}B (budget={budget_bytes}B)"
        );

        // 6. Finding 2a: ConfinedWasm `export_doc` executes in doc_markdown_v1.wasm (opId=1)!
        cdp.eval_json("document.querySelector('button.export').click()")?;
        wait_until(
            cdp,
            "(document.querySelector('pre.exported')?.textContent || '').includes('# Project notes v2') && (document.querySelector('pre.exported')?.textContent || '').includes('**formatted live**') && (document.querySelector('pre.exported')?.textContent || '').includes('verified document.')",
            "ConfinedWasm doc_markdown_v1 export_doc did not produce expected Markdown with preserved bold marks",
        )?;

        // 7. Finding 2a + 7d: ConfinedWasm `normalize_cmd` (opId=2) bumps revision & resets undo/redo!
        cdp.eval_json("document.querySelector('button.heading').click()")?;
        wait_until(
            cdp,
            "document.querySelectorAll('.editor-surface .doc-root h2').length >= 1 && document.querySelector('.editor-surface [role=\"textbox\"]')?.dataset?.undoEntries === '0' && document.querySelector('.editor-surface [role=\"textbox\"]')?.dataset?.undoBytes === '0' && document.querySelector('button.undo')?.disabled === true",
            "normalize_cmd via doc_markdown_v1.wasm did not convert active block to H2 and reset undo/redo on revision change",
        )?;

        // 8. Finding 2a: ConfinedWasm `parse` executes in doc_markdown_v1.wasm (opId=0)!
        cdp.eval_json("document.querySelector('button.parse').click()")?;
        wait_until(
            cdp,
            "(document.querySelector('.status')?.textContent || '').includes('Parsed 3 blocks') && document.querySelector('.editor-surface .doc-root h1')?.textContent === 'Project notes' && document.querySelector('.editor-surface .doc-root strong')?.textContent === 'formatted'",
            "ConfinedWasm doc_markdown_v1 parse did not re-parse source Markdown cleanly",
        )?;

        // 9. Finding 7e: Verify explicit 256 KiB byte-budget eviction under large pastes!
        let budget_check = cdp.eval_json(
            r#"(() => {
              const p = document.querySelector('.editor-surface .doc-root p');
              const host = document.querySelector('.editor-surface [role="textbox"]');
              p.focus();
              const chunk = 'A'.repeat(40000); // ~80 KiB UTF-16 per text_splice entry
              for (let i = 0; i < 5; i++) {
                const dt = new DataTransfer();
                dt.setData('text/plain', chunk);
                p.dispatchEvent(new ClipboardEvent('paste', { clipboardData: dt, bubbles: true, cancelable: true }));
              }
              return {
                undoEntries: Number(host.dataset.undoEntries || -1),
                undoBytes: Number(host.dataset.undoBytes || -1),
                budgetBytes: Number(host.dataset.historyBudgetBytes || -1),
              };
            })()"#,
        )?;
        let evict_entries = budget_check["undoEntries"].as_u64().unwrap();
        let evict_bytes = budget_check["undoBytes"].as_u64().unwrap();
        let evict_budget = budget_check["budgetBytes"].as_u64().unwrap();
        assert!(
            evict_entries > 0 && evict_entries < 5 && evict_bytes <= evict_budget,
            "expected byte-budget eviction (<5 entries, <= {evict_budget} B), got entries={evict_entries} bytes={evict_bytes}"
        );
        println!(
            "Editor byte-budget eviction (5x 80KiB pastes): undoEntries={evict_entries} undoBytes={evict_bytes}B (budget={evict_budget}B)"
        );

        assert_zero_js_and_zero_errors(cdp)?;
        assert_eq!(srv.unauthorized_hits.load(Ordering::SeqCst), 0);

        save_screenshot(cdp, &shot_path)?;
        println!(
            "Screenshot: {} | Document editor with ConfinedWasm doc_markdown_v1 parse/export/normalize, inline preservation, outline, selection-aware paste, and incremental undo",
            shot_path.display()
        );
        Ok(())
    });

    let _ = fs::remove_dir_all(&out_dir);
}

#[test]
#[ignore = "requires real Chromium and freshly built actor_wasm_runtime.wasm + fetch_broker_wasm.wasm + gateway_capability_wasm.wasm"]
fn chromium_services_controls_and_ndjson_stream_wasm_parity() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let actor_wasm = fs::read(locate_or_build_wasm(
        &repo_root,
        "WODGET_ACTOR_WASM",
        "crates/actor-wasm-runtime",
        "actor_wasm_runtime.wasm",
    ))
    .unwrap();
    let broker_wasm = fs::read(locate_or_build_wasm(
        &repo_root,
        "WODGET_BROKER_WASM",
        "crates/fetch-broker-wasm",
        "fetch_broker_wasm.wasm",
    ))
    .unwrap();
    let cap_wasm = fs::read(locate_or_build_wasm(
        &repo_root,
        "WODGET_CAP_WASM",
        "crates/gateway-capability-wasm",
        "gateway_capability_wasm.wasm",
    ))
    .unwrap();
    let cap_digest = sha256_hex(&cap_wasm);

    // Compile standalone bundle (allows print_page!) and mount in our test harness page.
    let policy = WodgetPolicy::from_json(SERVICES_CONTROLS_STREAM_POLICY).unwrap();
    let rt_dir = stage_runtime_dir("cdp-services-rt", &actor_wasm, &broker_wasm);
    let bundle = compile_wasm(
        SERVICES_CONTROLS_STREAM_SOURCE,
        &policy,
        Profile::Uix1,
        &WasmEmitOptions {
            runtime_dir: Some(rt_dir.clone()),
            runtime_catalog: wasm_host::catalog(&rt_dir),
            ..Default::default()
        },
    )
    .expect("compile services/controls/stream bundle");

    let host_html = r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; connect-src 'self'; img-src 'self'; base-uri 'none'; form-action 'none'; object-src 'none'">
<title>WASM Parity Services, Controls &amp; NDJSON Stream</title>
<link rel="stylesheet" href="/bundle/app.css">
</head>
<body>
<main id="app" class="workspace"></main>
<script type="module" src="/harness.mjs"></script>
</body>
</html>
"#;

    let harness_mjs = format!(
        r#"import {{ mount }} from '/bundle/dom-shell.mjs';

const capResp = await fetch('/runtime/gateway_capability_wasm.wasm', {{ cache: 'no-store' }});
const capBytes = new Uint8Array(await capResp.arrayBuffer());

const streamPlan = {{
  version: 1,
  ops: [
    {{
      op_id: 0,
      kind: 'stream',
      origin_id: 1,
      method: 'POST',
      credentials: 0,
      path_template: '/api/events/stream',
      fixed_headers: [['content-type', 'application/json']],
      body_mode: 'json_arg',
      max_body_bytes: 65536,
      max_response_bytes: 262144,
    }},
  ],
}};

const hookLog = {{ copied: [], printed: 0, opened: [] }};

const handle = await mount(document.getElementById('app'), {{
  config: '/bundle/manifest.json',
  actorWasm: '/runtime/actor_wasm_runtime.wasm',
  brokerWasm: '/runtime/fetch_broker_wasm.wasm',
  disableAmbientFetch: true,
  clipboard: {{
    async writeText(text) {{ hookLog.copied.push(text); }},
  }},
  print() {{ hookLog.printed += 1; }},
  externalOpen(url) {{ hookLog.opened.push(url); }},
  capabilities: {{
    events: {{
      kind: 'wasm',
      stream: true,
      bytes: capBytes,
      plan: streamPlan,
      expectedDigest: {cap_digest_json},
      opId: 0,
    }},
  }},
}});

globalThis.__PARITY_HARNESS__ = Object.freeze({{ handle, hookLog }});
document.documentElement.dataset.ready = 'true';
"#,
        cap_digest_json = serde_json::to_string(&cap_digest).unwrap(),
    );

    let mut files: BTreeMap<String, (String, Vec<u8>)> = BTreeMap::new();
    files.insert(
        "/index.html".to_owned(),
        (
            "text/html; charset=utf-8".to_owned(),
            host_html.as_bytes().to_vec(),
        ),
    );
    files.insert(
        "/harness.mjs".to_owned(),
        (
            "text/javascript; charset=utf-8".to_owned(),
            harness_mjs.into_bytes(),
        ),
    );
    if let Some(app_wir) = bundle.app_wir {
        files.insert(
            "/bundle/app.wir".to_owned(),
            ("application/octet-stream".to_owned(), app_wir),
        );
    }
    for (name, bytes) in bundle.binary_files {
        if name.ends_with(".wir") {
            files.insert(
                format!("/bundle/{name}"),
                ("application/octet-stream".to_owned(), bytes),
            );
        }
    }
    files.insert(
        "/bundle/app.css".to_owned(),
        (
            "text/css; charset=utf-8".to_owned(),
            bundle.app_css.into_bytes(),
        ),
    );
    files.insert(
        "/bundle/dom-shell.mjs".to_owned(),
        (
            "text/javascript; charset=utf-8".to_owned(),
            bundle.dom_shell_mjs.into_bytes(),
        ),
    );
    files.insert(
        "/bundle/manifest.json".to_owned(),
        (
            "application/json".to_owned(),
            bundle.manifest_json.into_bytes(),
        ),
    );
    files.insert(
        "/runtime/actor_wasm_runtime.wasm".to_owned(),
        ("application/wasm".to_owned(), actor_wasm),
    );
    files.insert(
        "/runtime/fetch_broker_wasm.wasm".to_owned(),
        ("application/wasm".to_owned(), broker_wasm),
    );
    files.insert(
        "/runtime/gateway_capability_wasm.wasm".to_owned(),
        ("application/wasm".to_owned(), cap_wasm),
    );

    // Gate controlling chunk 2 of the NDJSON stream so we PROVE chunk 1 is delivered before EOF!
    let release_chunk2 = Arc::new(AtomicBool::new(false));
    let release_bg = release_chunk2.clone();
    let stream_hits = Arc::new(AtomicUsize::new(0));
    let stream_hits_bg = stream_hits.clone();

    let srv = ParityServer::start(
        files,
        Box::new(move |method, path, _body, stream| {
            if method == "POST" && path == "/api/events/stream" {
                stream_hits_bg.fetch_add(1, Ordering::SeqCst);
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\nTransfer-Encoding: chunked\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
                );
                let chunk1 = b"{\"seq\":1,\"msg\":\"chunk-one\"}\n";
                let frame1 = format!("{:x}\r\n", chunk1.len());
                let _ = stream.write_all(frame1.as_bytes());
                let _ = stream.write_all(chunk1);
                let _ = stream.write_all(b"\r\n");
                let _ = stream.flush();

                // Hold connection open until Chromium verifies chunk 1 rendered before EOF!
                let start = Instant::now();
                while !release_bg.load(Ordering::SeqCst)
                    && start.elapsed() < Duration::from_secs(10)
                {
                    thread::sleep(Duration::from_millis(20));
                }

                let chunk2 = b"{\"seq\":2,\"msg\":\"chunk-two\"}\n";
                let frame2 = format!("{:x}\r\n", chunk2.len());
                let _ = stream.write_all(frame2.as_bytes());
                let _ = stream.write_all(chunk2);
                let _ = stream.write_all(b"\r\n0\r\n\r\n");
                let _ = stream.flush();
                return true;
            }
            false
        }),
    );

    let origin = srv.origin();
    let release_client = release_chunk2.clone();
    with_chromium("cdp-services-stream", |cdp| {
        cdp.call("Page.navigate", json!({ "url": format!("{origin}/") }))?;
        wait_until(
            cdp,
            "document.documentElement?.dataset?.ready === 'true'",
            "services parity harness did not become ready",
        )?;

        // 1. NDJSON Kind::Stream incremental delivery BEFORE EOF!
        wait_until(
            cdp,
            "document.body.innerText.includes('1:chunk-one') && !document.body.innerText.includes('2:chunk-two')",
            "NDJSON chunk 1 did not render incrementally before EOF",
        )?;
        let mid_stream_status = cdp
            .eval_json("document.querySelector('.stream-status')?.textContent || ''")?
            .as_str()
            .unwrap_or("")
            .to_owned();
        assert_eq!(
            mid_stream_status, "streaming",
            "expected stream status='streaming' before EOF"
        );

        // Release chunk 2 + EOF now!
        release_client.store(true, Ordering::SeqCst);
        wait_until(
            cdp,
            "document.body.innerText.includes('2:chunk-two') && document.querySelector('.stream-status')?.textContent === 'ready'",
            "NDJSON chunk 2 + EOF completion did not arrive",
        )?;

        // 2. Visibility (IntersectionObserver): initially visible -> move offscreen -> hidden!
        wait_until(
            cdp,
            "document.querySelector('.vis-status')?.textContent === 'visible'",
            "IntersectionObserver did not report initial visible=true",
        )?;
        cdp.eval_json("document.querySelector('.vis-wrap').style.marginTop = '2400px'; true")?;
        wait_until(
            cdp,
            "document.querySelector('.vis-status')?.textContent === 'hidden'",
            "IntersectionObserver did not report offscreen visible=false",
        )?;
        cdp.eval_json("document.querySelector('.vis-wrap').style.marginTop = '0px'; true")?;

        // 3. clipboard_write: untrusted programmatic click -> activation_required; real trusted CDP click -> copied!
        cdp.eval_json("document.querySelector('.btn-copy').click()")?;
        wait_until(
            cdp,
            "document.querySelector('.copy-status')?.textContent === 'activation_required'",
            "untrusted clipboard_write click did not return activation_required",
        )?;
        cdp.click_selector(".btn-copy")?;
        wait_until(
            cdp,
            "document.querySelector('.copy-status')?.textContent === 'copied'",
            "trusted clipboard_write click did not return copied",
        )?;

        // 4. print_page: untrusted programmatic click -> activation_required; real trusted CDP click -> requested!
        cdp.eval_json("document.querySelector('.btn-print').click()")?;
        wait_until(
            cdp,
            "document.querySelector('.print-status')?.textContent === 'activation_required'",
            "untrusted print_page click did not return activation_required",
        )?;
        cdp.click_selector(".btn-print")?;
        wait_until(
            cdp,
            "document.querySelector('.print-status')?.textContent === 'requested'",
            "trusted print_page click did not return requested",
        )?;

        // 5. external_open: disallowed host rejected; allowlisted HTTPS host passes guard!
        cdp.eval_json("document.querySelector('.btn-ext-bad').click()")?;
        wait_until(
            cdp,
            "document.querySelector('.ext-status')?.textContent === 'rejected_bad'",
            "disallowed external_open host was not rejected",
        )?;
        cdp.eval_json("document.querySelector('.btn-ext-good').click()")?;
        wait_until(
            cdp,
            "document.querySelector('.ext-status')?.textContent === 'opened_good'",
            "allowlisted external_open host did not succeed",
        )?;

        let hooks = cdp.eval_json("window.__PARITY_HARNESS__.hookLog")?;
        assert_eq!(hooks["copied"], json!(["hello-wasm-clipboard"]));
        assert_eq!(hooks["printed"].as_u64(), Some(1));
        assert_eq!(hooks["opened"], json!(["https://docs.example.test/guide"]));

        // 6. range decimal snapping (`min="0" max="1" step="0.3"` -> 0.75 snaps to 0.9, no binary drift)!
        cdp.eval_json(
            r#"(() => {
              const r = document.querySelector('.range-input');
              r.value = '0.75';
              r.dispatchEvent(new Event('input', { bubbles: true }));
              return true;
            })()"#,
        )?;
        wait_until(
            cdp,
            "document.querySelector('.range-val')?.textContent === '0.9'",
            "range decimal snapping did not snap 0.75 to 0.9",
        )?;

        // 7. Form constraint validation (`on:invalid` on empty required input)!
        cdp.eval_json("document.querySelector('.btn-submit').click()")?;
        wait_until(
            cdp,
            "document.querySelector('.form-status')?.textContent === 'invalid:1'",
            "form constraint validation did not emit on:invalid",
        )?;

        // 8. scroll_to!
        cdp.eval_json("document.querySelector('.btn-scroll').click()")?;
        wait_until(
            cdp,
            "document.querySelector('.scroll-status')?.textContent === 'applied'",
            "scroll_to did not return applied",
        )?;

        let stats = cdp.eval_json("window.__PARITY_HARNESS__.handle.getStats()")?;
        assert!(
            stats["streamItems"].as_u64().unwrap_or(0) >= 2,
            "expected >= 2 stream items via gateway_capability_wasm.wasm: {stats}"
        );
        assert!(
            stats["blockedAttacks"].as_u64().unwrap_or(0) >= 1,
            "expected blockedAttacks >= 1 for disallowed external_open: {stats}"
        );

        assert_zero_js_and_zero_errors(cdp)?;
        assert_eq!(srv.unauthorized_hits.load(Ordering::SeqCst), 0);
        assert_eq!(stream_hits.load(Ordering::SeqCst), 1);

        println!(
            "WASM_PARITY_SERVICES_STREAM_PASS: streamItems={} blockedAttacks={} unauthorizedHits=0",
            stats["streamItems"], stats["blockedAttacks"]
        );
        Ok(())
    });
}

// ---- Minimal Loopback CDP Helpers (Zero External Dependencies) ----

fn wait_until(
    cdp: &mut CdpClient,
    expr: &str,
    msg: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let start = Instant::now();
    loop {
        if cdp.eval_json(expr)?.as_bool() == Some(true) {
            return Ok(());
        }
        if start.elapsed() > Duration::from_secs(12) {
            let diag = cdp
                .eval_json(
                    "({ ready: document.documentElement?.dataset?.ready, text: document.body?.innerText?.slice(0, 600), stats: window.__PARITY_HARNESS__?.handle?.getStats?.() || null })",
                )
                .unwrap_or_else(|e| json!({ "evalErr": e.to_string() }));
            return Err(format!(
                "{msg}; diag={diag}; console_errors={:?}",
                cdp.console_errors
            )
            .into());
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
    Ok(())
}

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
            let msg = self
                .recv_frame()
                .map_err(|e| format!("CDP {method}: {e}"))?;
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

    fn click_selector(&mut self, selector: &str) -> Result<(), Box<dyn std::error::Error>> {
        let expr = format!(
            r#"(() => {{
              const el = document.querySelector({sel});
              if (!el) return null;
              el.scrollIntoView({{ block: 'center' }});
              const r = el.getBoundingClientRect();
              return {{ x: r.left + r.width / 2, y: r.top + r.height / 2 }};
            }})()"#,
            sel = serde_json::to_string(selector)?
        );
        let pt = self.eval_json(&expr)?;
        let x = pt["x"].as_f64().ok_or("element not found for click")?;
        let y = pt["y"].as_f64().ok_or("element not found for click")?;
        self.call(
            "Input.dispatchMouseEvent",
            json!({ "type": "mousePressed", "x": x, "y": y, "button": "left", "clickCount": 1 }),
        )?;
        self.call(
            "Input.dispatchMouseEvent",
            json!({ "type": "mouseReleased", "x": x, "y": y, "button": "left", "clickCount": 1 }),
        )?;
        Ok(())
    }

    fn dispatch_char(&mut self, ch: char) -> Result<(), Box<dyn std::error::Error>> {
        let text = ch.to_string();
        let (code, vk) = if ch.is_ascii_alphabetic() {
            let upper = ch.to_ascii_uppercase();
            (format!("Key{upper}"), upper as u32)
        } else if ch == ' ' {
            ("Space".to_owned(), 32u32)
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

#[test]
#[ignore = "requires real Chromium and built target/ci-site (wodget-site build)"]
fn chromium_wodget_site_runs_on_wasm_with_interactive_playground() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let site_dir = repo_root.join("target/ci-site");
    assert!(
        site_dir.join("site-manifest.json").is_file(),
        "build site first into target/ci-site via wodget-site build"
    );
    let site_bin = repo_root.join(if cfg!(windows) {
        "site/target/debug/wodget-site.exe"
    } else {
        "site/target/debug/wodget-site"
    });
    assert!(
        site_bin.is_file(),
        "missing built wodget-site binary at {}",
        site_bin.display()
    );

    let probe = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    let port = probe.local_addr().unwrap().port();
    drop(probe);

    let mut server = ProcessCommand::new(&site_bin)
        .arg("serve")
        .arg(&site_dir)
        .arg(port.to_string())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn wodget-site serve");

    let ready_start = Instant::now();
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(
            ready_start.elapsed() < Duration::from_secs(10),
            "wodget-site serve failed to listen on port {port}"
        );
        thread::sleep(Duration::from_millis(50));
    }

    let origin = format!("http://127.0.0.1:{port}");
    let run_res = std::panic::catch_unwind(|| {
        with_chromium("wodget-site-wasm", |cdp| {
            // 1. Home page mounts in WASM with zero app.js / ses.js / unsafe-eval.
            cdp.call("Page.navigate", json!({ "url": format!("{origin}/") }))?;
            wait_until(
                cdp,
                "Boolean(document.querySelector('#app') && document.querySelector('#app').textContent.includes('Playground') && performance.getEntriesByType('resource').some(e => e.name.endsWith('/app/dom-shell.mjs')) && performance.getEntriesByType('resource').some(e => e.name.endsWith('/runtime/fetch_broker_wasm.wasm')))",
                "site home page mounts in WASM",
            )?;
            let csp = cdp
                .eval_json("document.querySelector('meta[http-equiv=\"Content-Security-Policy\"]')?.content || ''")?;
            let csp_str = csp.as_str().unwrap_or("");
            assert!(
                csp_str.contains("'wasm-unsafe-eval'") && !csp_str.contains("'unsafe-eval'"),
                "unexpected home CSP: {csp_str}"
            );
            let res_urls =
                cdp.eval_json("performance.getEntriesByType('resource').map(e => e.name)")?;
            let urls: Vec<&str> = res_urls
                .as_array()
                .ok_or("missing resources")?
                .iter()
                .filter_map(|v| v.as_str())
                .collect();
            assert!(
                urls.iter().any(|u| u.ends_with("/app/dom-shell.mjs")),
                "expected dom-shell.mjs in {urls:?}"
            );
            assert!(
                urls.iter().any(|u| u.ends_with("/app/actor-0.wir")),
                "expected actor-0.wir in {urls:?}"
            );
            assert!(
                urls.iter()
                    .any(|u| u.contains("/runtime/actor_wasm_runtime")),
                "expected actor runtime wasm in {urls:?}"
            );
            assert!(
                urls.iter()
                    .any(|u| u.ends_with("/runtime/fetch_broker_wasm.wasm")),
                "expected fetch_broker_wasm.wasm in {urls:?}"
            );
            assert!(
                !urls
                    .iter()
                    .any(|u| u.contains("app.mjs") || u.contains("app.js") || u.contains("ses.js")),
                "must not load classic JS or SES: {urls:?}"
            );
            assert_zero_js_and_zero_errors(cdp)?;

            // 2. Playground compiles Hello World in-browser via wodget.wasm -> WASM bundle and mounts preview without eval.
            cdp.call(
                "Page.navigate",
                json!({ "url": format!("{origin}/playground") }),
            )?;
            wait_until(
                cdp,
                "document.querySelector('.playground-title')?.textContent?.trim() === 'Playground' && !!document.querySelector('button.button-primary') && performance.getEntriesByType('resource').some(e => e.name.endsWith('/runtime/fetch_broker_wasm.wasm'))",
                "playground mounts in WASM",
            )?;
            thread::sleep(Duration::from_millis(500));
            cdp.click_selector("button.button-primary")?;
            wait_until(
                cdp,
                "(() => { const p = document.getElementById('preview-panel'); const t = document.getElementById('app')?.textContent || ''; return p && !p.hidden && !!p.querySelector('iframe.preview-frame') && t.includes('Admitted and running in the preview frame.'); })()",
                "playground compiles to WASM and opens preview frame",
            )?;
            let app_text = cdp.eval_json("document.getElementById('app').textContent")?;
            let app_text_str = app_text.as_str().unwrap_or("");
            assert!(
                app_text_str.contains("actor-0.wir") && app_text_str.contains("dom-shell.mjs"),
                "expected WASM output files in playground status: {app_text_str}"
            );
            assert!(
                !app_text_str.contains("ses.js"),
                "playground outputs should not include ses.js: {app_text_str}"
            );
            // Give the sandboxed preview iframe a moment to mount the compiled WASM bundle cleanly.
            thread::sleep(Duration::from_millis(800));
            assert_zero_js_and_zero_errors(cdp)?;

            // 3. Embedded play/hello-world/ demo runs in WASM and handles interaction.
            cdp.call(
                "Page.navigate",
                json!({ "url": format!("{origin}/play/hello-world/index.html") }),
            )?;
            wait_until(
                cdp,
                "document.querySelector('.greeting')?.textContent === 'Hello, World!' && document.querySelector('.count')?.textContent === '0'",
                "play/hello-world mounts in WASM",
            )?;
            cdp.click_selector(".increment")?;
            wait_until(
                cdp,
                "document.querySelector('.count')?.textContent === '1'",
                "play/hello-world increment updates count",
            )?;
            assert_zero_js_and_zero_errors(cdp)?;

            // 4. Developer guide page renders compile-wasm as primary.
            cdp.call(
                "Page.navigate",
                json!({ "url": format!("{origin}/docs/building.html") }),
            )?;
            wait_until(
                cdp,
                "Boolean(document.body?.textContent?.includes('compile-wasm') && document.body?.textContent?.includes('Legacy JavaScript + SES target'))",
                "developer guide renders compile-wasm primary path",
            )?;
            assert_zero_js_and_zero_errors(cdp)?;

            Ok(())
        });
    });

    let _ = server.kill();
    let _ = server.wait();
    if let Err(payload) = run_res {
        std::panic::resume_unwind(payload);
    }
}

const FINDING5_EDITOR_SOURCE: &str = r#"app "Editor Parity Harness" {
  layout workspace;
  style {
    .editor-surface { border: 1px solid #cbd5e1; padding: 12px; min-height: 180px; }
    .doc-root { line-height: 1.5; }
    .doc-paragraph { margin: 8px 0; white-space: pre-wrap; }
    .doc-heading { margin: 10px 0; }
    .doc-list { padding-left: 20px; }
    .doc-code { font-family: monospace; }
  }

  record DocMark { kind: text; href: text; }
  record DocInline { id: text; kind: text; text: text; marks: list<DocMark>; key: text; alt: text; }
  record DocListItem { id: text; text: text; checked: bool; }
  record DocTableRow { header: bool; cells: list<text>; }
  record DocBlock {
    id: text; kind: text; level: number; start: number; language: text; text: text;
    inlines: list<DocInline>; items: list<DocListItem>; rows: list<DocTableRow>;
  }
  record DocHeading { node: text; level: number; text: text; }
  record DocDocument { blocks: list<DocBlock>; outline: list<DocHeading>; }
  record DocEditCommand {
    kind: text; block_id: text; index: number; text: text;
    level: number; mark: text; href: text; language: text;
  }
  record DocumentStyle {
    root: text; paragraph: text; heading: text; list: text; table: text;
    cell: text; code: text; image: text; reference: text; selection: text;
  }
  record EditorInput {
    document: DocDocument; revision: number; editable: bool;
    style: DocumentStyle; command: option<DocEditCommand>; command_seq: number;
  }
  record EditorReady { revision: number; blocks: number; }
  record EditorChanged { revision: number; sequence: number; document: DocDocument; }
  record EditorSelection {
    block_id: text; block_kind: text; marks: list<text>; can_undo: bool; can_redo: bool;
  }
  record EditorCommandApplied { command_seq: number; changed: bool; sequence: number; }
  record EditorRejected { reason: text; }
  union EditorEvent {
    Ready(EditorReady);
    Changed(EditorChanged);
    SelectionChanged(EditorSelection);
    CommandApplied(EditorCommandApplied);
    Rejected(EditorRejected);
  }

  capability editor view(EditorInput) -> EditorEvent;

  fn default_style() -> DocumentStyle = DocumentStyle {
    root: "doc-root", paragraph: "doc-paragraph", heading: "doc-heading",
    list: "doc-list", table: "doc-table", cell: "doc-cell",
    code: "doc-code", image: "doc-image", reference: "doc-reference", selection: ""
  };

  fn replacement_doc() -> DocDocument = DocDocument {
    blocks: [
      DocBlock {
        id: "b1", kind: "paragraph", level: 0, start: 0, language: "", text: "Replaced revision body.",
        inlines: [DocInline { id: "b1-i1", kind: "text", text: "Replaced revision body.", marks: [], key: "", alt: "" }],
        items: [], rows: []
      }
    ],
    outline: []
  };

  actor main {
    uses editor;
    state current: DocDocument = {
      blocks: [
        {
          id: "b1", kind: "heading", level: 1, start: 0, language: "", text: "Parity Title",
          inlines: [{ id: "b1-i1", kind: "text", text: "Parity Title", marks: [], key: "", alt: "" }],
          items: [], rows: []
        },
        {
          id: "b2", kind: "paragraph", level: 0, start: 0, language: "", text: "A formatted synthetic document.",
          inlines: [
            { id: "b2-i1", kind: "text", text: "A ", marks: [], key: "", alt: "" },
            { id: "b2-i2", kind: "text", text: "formatted", marks: [{ kind: "strong", href: "" }], key: "", alt: "" },
            { id: "b2-i3", kind: "text", text: " synthetic document.", marks: [], key: "", alt: "" }
          ],
          items: [], rows: []
        },
        {
          id: "b3", kind: "task_list", level: 0, start: 0, language: "", text: "Verify parity",
          inlines: [],
          items: [{ id: "b3-t1", text: "Verify parity", checked: false }],
          rows: []
        }
      ],
      outline: [{ node: "b1", level: 1, text: "Parity Title" }]
    };
    state revision: number = 1;
    state editable: bool = true;
    state mounted: bool = true;
    state sequence: number = 0;
    state command: option<DocEditCommand> = null;
    state command_seq: number = 0;
    state last_cmd_seq: number = 0;
    state last_cmd_changed: bool = false;
    state ready_count: number = 0;
    state changed_count: number = 0;
    state selection_count: number = 0;
    state rejected_count: number = 0;
    state last_rejected: text = "";
    state active_block_id: text = "b2";
    state active_block_kind: text = "paragraph";
    state can_undo: bool = false;
    state can_redo: bool = false;

    action send_cmd(kind: text, block_id: text, level: number, mark: text, txt: text) {
      set command_seq = command_seq + 1;
      set command = DocEditCommand {
        kind: kind,
        block_id: block_id,
        index: 0,
        text: txt,
        level: level,
        mark: mark,
        href: "",
        language: ""
      };
    }

    action toggle_editable() {
      set editable = !editable;
    }

    action replace_revision() {
      set current = replacement_doc();
      set revision = revision + 1;
      set command = null;
    }

    action unmount_editor() {
      set mounted = false;
    }

    action on_editor(ev: EditorEvent) {
      match (ev) {
        Ready(info) => {
          set ready_count = ready_count + 1;
        }
        Changed(ch) => {
          set current = ch.document;
          set sequence = ch.sequence;
          set changed_count = changed_count + 1;
        }
        SelectionChanged(sel) => {
          set active_block_id = sel.block_id;
          set active_block_kind = sel.block_kind;
          set can_undo = sel.can_undo;
          set can_redo = sel.can_redo;
          set selection_count = selection_count + 1;
        }
        CommandApplied(res) => {
          set last_cmd_seq = res.command_seq;
          set last_cmd_changed = res.changed;
          set sequence = res.sequence;
        }
        Rejected(rej) => {
          set rejected_count = rejected_count + 1;
          set last_rejected = rej.reason;
        }
      }
    }

    view {
      <main>
        <div class="controls">
          <button type="button" class="btn-bold" on:click={send_cmd("toggle_mark", "b2", 0, "strong", "")}>Bold</button>
          <button type="button" class="btn-h2" on:click={send_cmd("set_heading", "b2", 2, "", "")}>H2</button>
          <button type="button" class="btn-para" on:click={send_cmd("set_paragraph", "b2", 0, "", "")}>Paragraph</button>
          <button type="button" class="btn-insert" on:click={send_cmd("insert_block", "b2", 0, "paragraph", "Inserted block")}>Insert</button>
          <button type="button" class="btn-task" on:click={send_cmd("toggle_task", "b3", 0, "", "")}>ToggleTask</button>
          <button type="button" class="btn-undo" disabled={!can_undo} on:click={send_cmd("undo", "", 0, "", "")}>Undo</button>
          <button type="button" class="btn-undo-force" on:click={send_cmd("undo", "", 0, "", "")}>UndoForce</button>
          <button type="button" class="btn-redo" disabled={!can_redo} on:click={send_cmd("redo", "", 0, "", "")}>Redo</button>
          <button type="button" class="btn-readonly" on:click={toggle_editable()}>ToggleReadonly</button>
          <button type="button" class="btn-replace" on:click={replace_revision()}>ReplaceRevision</button>
          <button type="button" class="btn-unmount" on:click={unmount_editor()}>Unmount</button>
        </div>
        <div class="telemetry">
          <span class="t-ready">{ready_count}</span>
          <span class="t-changed">{changed_count}</span>
          <span class="t-selection">{selection_count}</span>
          <span class="t-cmd-seq">{last_cmd_seq}</span>
          <span class="t-cmd-changed">{if last_cmd_changed then "true" else "false"}</span>
          <span class="t-rejected-count">{rejected_count}</span>
          <span class="t-rejected">{last_rejected}</span>
          <span class="t-active-id">{active_block_id}</span>
          <span class="t-active-kind">{active_block_kind}</span>
          <span class="t-can-undo">{if can_undo then "true" else "false"}</span>
          <span class="t-can-redo">{if can_redo then "true" else "false"}</span>
          <span class="t-blocks">{length(current.blocks)}</span>
          <span class="t-rev">{revision}</span>
        </div>
        <section class="editor-surface">
          {#if mounted}
            <host
              capability="editor"
              value={EditorInput {
                document: current,
                revision: revision,
                editable: editable,
                style: default_style(),
                command: command,
                command_seq: command_seq
              }}
              on:event={on_editor(event)}
              aria-label="Parity document editor"
            ></host>
          {/if}
        </section>
      </main>
    }
  }
}"#;

const FINDING5_EDITOR_POLICY: &str = r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "actors": { "main": { "reads": [], "uses": ["editor"] } },
  "records": {
    "DocMark": { "kind": "text", "href": "text" },
    "DocInline": { "id": "text", "kind": "text", "text": "text", "marks": { "list": { "record": "DocMark" } }, "key": "text", "alt": "text" },
    "DocListItem": { "id": "text", "text": "text", "checked": "bool" },
    "DocTableRow": { "header": "bool", "cells": { "list": "text" } },
    "DocBlock": {
      "id": "text", "kind": "text", "level": "number", "start": "number", "language": "text", "text": "text",
      "inlines": { "list": { "record": "DocInline" } },
      "items": { "list": { "record": "DocListItem" } },
      "rows": { "list": { "record": "DocTableRow" } }
    },
    "DocHeading": { "node": "text", "level": "number", "text": "text" },
    "DocDocument": { "blocks": { "list": { "record": "DocBlock" } }, "outline": { "list": { "record": "DocHeading" } } },
    "DocEditCommand": {
      "kind": "text", "block_id": "text", "index": "number", "text": "text",
      "level": "number", "mark": "text", "href": "text", "language": "text"
    },
    "DocumentStyle": {
      "root": "text", "paragraph": "text", "heading": "text", "list": "text", "table": "text",
      "cell": "text", "code": "text", "image": "text", "reference": "text", "selection": "text"
    },
    "EditorInput": {
      "document": { "record": "DocDocument" }, "revision": "number", "editable": "bool",
      "style": { "record": "DocumentStyle" }, "command": { "option": { "record": "DocEditCommand" } }, "command_seq": "number"
    },
    "EditorReady": { "revision": "number", "blocks": "number" },
    "EditorChanged": { "revision": "number", "sequence": "number", "document": { "record": "DocDocument" } },
    "EditorSelection": { "block_id": "text", "block_kind": "text", "marks": { "list": "text" }, "can_undo": "bool", "can_redo": "bool" },
    "EditorCommandApplied": { "command_seq": "number", "changed": "bool", "sequence": "number" },
    "EditorRejected": { "reason": "text" }
  },
  "unions": {
    "EditorEvent": {
      "Ready": { "record": "EditorReady" },
      "Changed": { "record": "EditorChanged" },
      "SelectionChanged": { "record": "EditorSelection" },
      "CommandApplied": { "record": "EditorCommandApplied" },
      "Rejected": { "record": "EditorRejected" }
    }
  },
  "operations": {
    "editor": { "kind": "view", "input": { "record": "EditorInput" }, "output": { "record": "EditorEvent" }, "binding": "editor" }
  },
  "providers": {
    "editor": { "transport": "host", "adapter": "document_editor" }
  }
}"#;

fn exercise_document_editor_in_chromium(
    cdp: &mut CdpClient,
    origin: &str,
    backend_label: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    cdp.call("Page.navigate", json!({ "url": format!("{origin}/") }))?;
    wait_until(
        cdp,
        "document.querySelector('.editor-surface [role=\"textbox\"] [data-block-id=\"b2\"][contenteditable=\"true\"]') !== null && Number(document.querySelector('.t-ready')?.textContent || 0) >= 1 && Number(document.querySelector('.t-selection')?.textContent || 0) >= 1",
        &format!(
            "{backend_label}: document_editor did not mount and emit Ready + SelectionChanged"
        ),
    )?;

    // 1. Multi-character typing without focus loss or DOM teardown on round-trip echo.
    cdp.eval_json(
        r#"(() => {
          const p = document.querySelector('.editor-surface [data-block-id="b2"]');
          const strong = p.querySelector('strong');
          const tn = strong && strong.firstChild;
          window.__origP = p;
          p.focus();
          const sel = document.getSelection();
          sel.setBaseAndExtent(tn, tn.data.length, tn, tn.data.length);
          return true;
        })()"#,
    )?;
    for ch in " live".chars() {
        cdp.dispatch_char(ch)?;
    }
    wait_until(
        cdp,
        "document.querySelector('.editor-surface [data-block-id=\"b2\"] strong')?.textContent === 'formatted live' && document.querySelector('.editor-surface [data-block-id=\"b2\"]')?.textContent === 'A formatted live synthetic document.'",
        &format!("{backend_label}: multi-char typing inside <strong> did not commit cleanly"),
    )?;
    let focus_and_node = cdp.eval_json(
        r#"(() => {
          const p = document.querySelector('.editor-surface [data-block-id="b2"]');
          const sel = document.getSelection();
          return {
            sameNode: p === window.__origP,
            stillFocused: document.activeElement === p,
            caretCollapsed: Boolean(sel && sel.isCollapsed),
            caretInStrong: Boolean(sel && sel.anchorNode && p.querySelector('strong')?.contains(sel.anchorNode)),
            caretOffset: sel ? sel.anchorOffset : -1,
            canUndo: document.querySelector('.t-can-undo')?.textContent === 'true',
          };
        })()"#,
    )?;
    assert_eq!(
        focus_and_node["sameNode"],
        json!(true),
        "{backend_label}: round-trip echo rebuilt DOM node (state={focus_and_node})"
    );
    assert_eq!(
        focus_and_node["stillFocused"],
        json!(true),
        "{backend_label}: multi-character typing lost focus (state={focus_and_node})"
    );
    assert_eq!(
        focus_and_node["caretInStrong"],
        json!(true),
        "{backend_label}: caret left <strong> across round trip (state={focus_and_node})"
    );
    assert_eq!(
        focus_and_node["caretOffset"],
        json!("formatted live".len()),
        "{backend_label}: caret offset drifted across round trip (state={focus_and_node})"
    );
    assert_eq!(
        focus_and_node["canUndo"],
        json!(true),
        "{backend_label}: can_undo was not updated after typing"
    );

    // 2. Formatting commands with accurate changed: true / changed: false flags.
    cdp.eval_json("document.querySelector('button.btn-bold').click()")?;
    wait_until(
        cdp,
        "document.querySelector('.t-cmd-seq')?.textContent === '1' && document.querySelector('.t-cmd-changed')?.textContent === 'true'",
        &format!("{backend_label}: toggle_mark strong did not report changed: true"),
    )?;

    cdp.eval_json("document.querySelector('button.btn-h2').click()")?;
    wait_until(
        cdp,
        "document.querySelector('.t-cmd-seq')?.textContent === '2' && document.querySelector('.t-cmd-changed')?.textContent === 'true' && document.querySelector('.editor-surface h2[data-block-id=\"b2\"]') !== null",
        &format!("{backend_label}: set_heading 2 did not convert b2 to h2 with changed: true"),
    )?;

    // Repeating set_heading 2 is a no-op -> must report changed: false!
    cdp.eval_json("document.querySelector('button.btn-h2').click()")?;
    wait_until(
        cdp,
        "document.querySelector('.t-cmd-seq')?.textContent === '3' && document.querySelector('.t-cmd-changed')?.textContent === 'false'",
        &format!("{backend_label}: no-op set_heading 2 did not report changed: false"),
    )?;

    cdp.eval_json("document.querySelector('button.btn-para').click()")?;
    wait_until(
        cdp,
        "document.querySelector('.t-cmd-seq')?.textContent === '4' && document.querySelector('.t-cmd-changed')?.textContent === 'true' && document.querySelector('.editor-surface p[data-block-id=\"b2\"]') !== null",
        &format!("{backend_label}: set_paragraph did not convert b2 back to p with changed: true"),
    )?;

    cdp.eval_json("document.querySelector('button.btn-insert').click()")?;
    wait_until(
        cdp,
        "document.querySelector('.t-cmd-seq')?.textContent === '5' && document.querySelector('.t-cmd-changed')?.textContent === 'true' && document.querySelector('.t-blocks')?.textContent === '4'",
        &format!("{backend_label}: insert_block did not insert block 4 with changed: true"),
    )?;

    cdp.eval_json("document.querySelector('button.btn-task').click()")?;
    wait_until(
        cdp,
        "document.querySelector('.t-cmd-seq')?.textContent === '6' && document.querySelector('.t-cmd-changed')?.textContent === 'true' && document.querySelector('.editor-surface [role=\"checkbox\"]')?.getAttribute('aria-checked') === 'true'",
        &format!("{backend_label}: toggle_task did not check task with changed: true"),
    )?;

    // 3. Undo and redo with bounded incremental history.
    cdp.eval_json("document.querySelector('button.btn-undo').click()")?;
    wait_until(
        cdp,
        "document.querySelector('.t-cmd-seq')?.textContent === '7' && document.querySelector('.t-cmd-changed')?.textContent === 'true' && document.querySelector('.editor-surface [role=\"checkbox\"]')?.getAttribute('aria-checked') === 'false'",
        &format!("{backend_label}: undo did not revert toggle_task"),
    )?;
    cdp.eval_json("document.querySelector('button.btn-redo').click()")?;
    wait_until(
        cdp,
        "document.querySelector('.t-cmd-seq')?.textContent === '8' && document.querySelector('.t-cmd-changed')?.textContent === 'true' && document.querySelector('.editor-surface [role=\"checkbox\"]')?.getAttribute('aria-checked') === 'true'",
        &format!("{backend_label}: redo did not restore toggle_task"),
    )?;
    let budget = cdp.eval_json(
        r#"(() => {
          const host = document.querySelector('.editor-surface [role="textbox"]');
          return {
            undoBytes: Number(host.dataset.undoBytes || -1),
            budgetBytes: Number(host.dataset.historyBudgetBytes || -1),
          };
        })()"#,
    )?;
    assert_eq!(budget["budgetBytes"], json!(262_144));
    assert!(
        budget["undoBytes"].as_u64().unwrap() > 0
            && budget["undoBytes"].as_u64().unwrap() <= 262_144,
        "{backend_label}: unexpected undoBytes={budget}"
    );

    // 4. Read-only rejection (Rejected event, zero mutation).
    cdp.eval_json("document.querySelector('button.btn-readonly').click()")?;
    wait_until(
        cdp,
        "document.querySelector('.editor-surface [role=\"textbox\"]')?.getAttribute('aria-readonly') === 'true'",
        &format!("{backend_label}: editor did not enter readonly mode"),
    )?;
    let before_ro_text =
        cdp.eval_json("document.querySelector('.editor-surface .doc-root')?.textContent || ''")?;
    cdp.eval_json("document.querySelector('button.btn-h2').click()")?;
    wait_until(
        cdp,
        "document.querySelector('.t-cmd-seq')?.textContent === '9' && document.querySelector('.t-cmd-changed')?.textContent === 'false' && document.querySelector('.t-rejected')?.textContent === 'readonly' && Number(document.querySelector('.t-rejected-count')?.textContent || 0) >= 1",
        &format!(
            "{backend_label}: readonly command did not emit Rejected(readonly) + changed: false"
        ),
    )?;
    let after_ro_text =
        cdp.eval_json("document.querySelector('.editor-surface .doc-root')?.textContent || ''")?;
    assert_eq!(
        before_ro_text, after_ro_text,
        "{backend_label}: readonly command mutated document"
    );
    assert_eq!(
        cdp.eval_json(
            "document.querySelector('.editor-surface h2[data-block-id=\"b2\"]') !== null"
        )?,
        json!(false),
        "{backend_label}: readonly set_heading mutated block kind"
    );
    cdp.eval_json("document.querySelector('button.btn-readonly').click()")?;
    wait_until(
        cdp,
        "document.querySelector('.editor-surface [role=\"textbox\"]')?.getAttribute('aria-readonly') === 'false'",
        &format!("{backend_label}: editor did not exit readonly mode"),
    )?;

    // 5. Revision replacement clears history; undo on empty stack reports changed: false.
    cdp.eval_json("document.querySelector('button.btn-replace').click()")?;
    wait_until(
        cdp,
        "document.querySelector('.t-rev')?.textContent === '2' && (document.querySelector('.editor-surface .doc-root')?.textContent || '').includes('Replaced revision body.') && document.querySelector('.editor-surface [role=\"textbox\"]')?.dataset?.undoEntries === '0' && document.querySelector('.t-can-undo')?.textContent === 'false'",
        &format!(
            "{backend_label}: revision replacement did not replace document and clear history"
        ),
    )?;
    cdp.eval_json("document.querySelector('button.btn-undo-force').click()")?;
    wait_until(
        cdp,
        "document.querySelector('.t-cmd-seq')?.textContent === '10' && document.querySelector('.t-cmd-changed')?.textContent === 'false'",
        &format!("{backend_label}: undo on empty stack did not report changed: false"),
    )?;

    // 6. Disposal cleanup removes host DOM cleanly.
    cdp.eval_json("document.querySelector('button.btn-unmount').click()")?;
    wait_until(
        cdp,
        "document.querySelector('.editor-surface [role=\"textbox\"]') === null",
        &format!("{backend_label}: unmounting editor did not dispose host cleanly"),
    )?;
    Ok(())
}

#[test]
#[ignore = "requires real Chromium"]
fn chromium_document_editor_web_backend_parity() {
    let program = wodget::parser::parse(FINDING5_EDITOR_SOURCE).expect("parse harness");
    let policy = WodgetPolicy::from_json(FINDING5_EDITOR_POLICY).expect("parse policy");
    let checked =
        wodget::check::check_profile(&program, &policy, Profile::Uix1).expect("check harness");
    let artifacts = wodget::web::emit(&checked);

    let mut files = BTreeMap::new();
    for (name, content) in artifacts.files {
        let mime = match Path::new(&name)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
        {
            "html" => "text/html; charset=utf-8",
            "css" => "text/css; charset=utf-8",
            "js" | "mjs" => "text/javascript; charset=utf-8",
            "json" => "application/json",
            _ => "application/octet-stream",
        };
        let path = if name == "index.html" {
            "/".to_owned()
        } else {
            format!("/{name}")
        };
        files.insert(path, (mime.to_owned(), content.into_bytes()));
    }
    if let Some((mime, bytes)) = files.get("/").cloned() {
        files.insert("/index.html".to_owned(), (mime, bytes));
    }

    let srv = ParityServer::start(files, Box::new(|_, _, _, _| false));
    let origin = srv.origin();
    with_chromium("cdp-doc-editor-web", |cdp| {
        exercise_document_editor_in_chromium(cdp, &origin, "web-backend")
    });
}

#[test]
#[ignore = "requires real Chromium and freshly built actor_wasm_runtime.wasm + fetch_broker_wasm.wasm"]
fn chromium_document_editor_wasm_backend_parity() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let actor_wasm = fs::read(locate_or_build_wasm(
        &repo_root,
        "WODGET_ACTOR_WASM",
        "crates/actor-wasm-runtime",
        "actor_wasm_runtime.wasm",
    ))
    .unwrap();
    let broker_wasm = fs::read(locate_or_build_wasm(
        &repo_root,
        "WODGET_BROKER_WASM",
        "crates/fetch-broker-wasm",
        "fetch_broker_wasm.wasm",
    ))
    .unwrap();
    let policy = WodgetPolicy::from_json(FINDING5_EDITOR_POLICY).expect("parse policy");
    if let Some(core) = std::env::var_os("WODGET_TEST_CORE_BROKER") {
        let small = stage_runtime_dir("editor-negative", &actor_wasm, &fs::read(core).unwrap());
        let err = compile_wasm(
            FINDING5_EDITOR_SOURCE,
            &policy,
            Profile::Uix1,
            &WasmEmitOptions {
                embed: true,
                runtime_dir: Some(small.clone()),
                runtime_catalog: wasm_host::catalog(&small),
                ..Default::default()
            },
        )
        .err()
        .expect("editor must require an editor-enabled broker");
        let _ = fs::remove_dir_all(small);
        assert!(
            format!("{err:?}").contains("broker_host_editor_version"),
            "{err:?}"
        );
    }
    let rt_dir = stage_runtime_dir("cdp-f5-wasm-rt", &actor_wasm, &broker_wasm);
    let bundle = compile_wasm(
        FINDING5_EDITOR_SOURCE,
        &policy,
        Profile::Uix1,
        &WasmEmitOptions {
            embed: true,
            runtime_dir: Some(rt_dir.clone()),
            runtime_catalog: wasm_host::catalog(&rt_dir),
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile Finding 5 harness to WASM");
    let _ = fs::remove_dir_all(&rt_dir);

    let out_dir = unique_temp_dir("cdp-f5-wasm-bundle");
    bundle.write_to(&out_dir).unwrap();
    let mut files = BTreeMap::new();
    load_dir_into_static(&out_dir, "", &mut files);
    files.insert(
        "/actor_wasm_runtime.wasm".to_owned(),
        ("application/wasm".to_owned(), actor_wasm),
    );
    files.insert(
        "/fetch_broker_wasm.wasm".to_owned(),
        ("application/wasm".to_owned(), broker_wasm),
    );
    let host_html = r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; connect-src 'self'; img-src 'self'; font-src 'none'; base-uri 'none'; form-action 'none'; object-src 'none'">
<title>Editor Parity Harness (WASM)</title>
<link rel="stylesheet" href="/app.css">
</head>
<body>
<main id="app" class="workspace"></main>
<script type="module" src="/host-mount.mjs"></script>
</body>
</html>"#;
    let host_mount = r#"import { mount } from '/dom-shell.mjs';
const handle = await mount(document.getElementById('app'), {
  config: '/manifest.json',
  disableAmbientFetch: true,
});
globalThis.__WODGET_WASM__ = handle;
document.documentElement.dataset.ready = 'true';
"#;
    files.insert(
        "/".to_owned(),
        (
            "text/html; charset=utf-8".to_owned(),
            host_html.as_bytes().to_vec(),
        ),
    );
    files.insert(
        "/index.html".to_owned(),
        (
            "text/html; charset=utf-8".to_owned(),
            host_html.as_bytes().to_vec(),
        ),
    );
    files.insert(
        "/host-mount.mjs".to_owned(),
        (
            "text/javascript; charset=utf-8".to_owned(),
            host_mount.as_bytes().to_vec(),
        ),
    );

    let srv = ParityServer::start(files, Box::new(|_, _, _, _| false));
    let origin = srv.origin();
    with_chromium("cdp-doc-editor-wasm", |cdp| {
        exercise_document_editor_in_chromium(cdp, &origin, "wasm-backend")?;
        assert_zero_js_and_zero_errors(cdp)?;
        Ok(())
    });
    let _ = fs::remove_dir_all(&out_dir);
}

#[test]
#[ignore = "requires real Chromium and freshly built actor_wasm_runtime.wasm + fetch_broker_wasm.wasm"]
fn chromium_standalone_document_editor_export() {
    use std::sync::atomic::AtomicUsize;
    use wodget::providers::document_fixture::markdown_to_doc_record;
    use wodget::values::documents::{self, Format, NoLinks, ParseOptions};

    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let actor_wasm = fs::read(locate_or_build_wasm(
        &repo_root,
        "WODGET_ACTOR_WASM",
        "crates/actor-wasm-runtime",
        "actor_wasm_runtime.wasm",
    ))
    .unwrap();
    let broker_wasm = fs::read(locate_or_build_wasm(
        &repo_root,
        "WODGET_BROKER_WASM",
        "crates/fetch-broker-wasm",
        "fetch_broker_wasm.wasm",
    ))
    .unwrap();

    let ed_dir = repo_root.join("examples/document-editor");
    let linked = wodget::source_files::load(&ed_dir.join("app.wodget"), Some(&repo_root)).unwrap();
    let policy =
        WodgetPolicy::from_json(&fs::read_to_string(ed_dir.join("policy.json")).unwrap()).unwrap();
    let rt_dir = stage_runtime_dir("cdp-standalone-ed-rt", &actor_wasm, &broker_wasm);
    let bundle = wodget::wasm::compile_wasm_linked(
        &linked,
        &policy,
        Profile::Uix1,
        None,
        &WasmEmitOptions {
            embed: true,
            runtime_dir: Some(rt_dir.clone()),
            runtime_catalog: wasm_host::catalog(&rt_dir),
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile standalone examples/document-editor to WASM");
    let _ = fs::remove_dir_all(&rt_dir);

    let out_dir = unique_temp_dir("cdp-standalone-ed-bundle");
    bundle.write_to(&out_dir).unwrap();

    let mut files = BTreeMap::new();
    load_dir_into_static(&out_dir, "", &mut files);
    files.insert(
        "/actor_wasm_runtime.wasm".to_owned(),
        ("application/wasm".to_owned(), actor_wasm),
    );
    files.insert(
        "/fetch_broker_wasm.wasm".to_owned(),
        ("application/wasm".to_owned(), broker_wasm),
    );
    let host_html = r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; connect-src 'self'; img-src 'self'; font-src 'none'; base-uri 'none'; form-action 'none'; object-src 'none'">
<title>Standalone Document Editor</title>
<link rel="stylesheet" href="/app.css">
</head>
<body>
<main id="app" class="workspace"></main>
<script type="module" src="/host-mount.mjs"></script>
</body>
</html>"#;
    let host_mount = r#"import { mount } from '/dom-shell.mjs';
const handle = await mount(document.getElementById('app'), {
  config: '/manifest.json',
  disableAmbientFetch: true,
});
globalThis.__WODGET_WASM__ = handle;
document.documentElement.dataset.ready = 'true';
"#;
    files.insert(
        "/".to_owned(),
        (
            "text/html; charset=utf-8".to_owned(),
            host_html.as_bytes().to_vec(),
        ),
    );
    files.insert(
        "/index.html".to_owned(),
        (
            "text/html; charset=utf-8".to_owned(),
            host_html.as_bytes().to_vec(),
        ),
    );
    files.insert(
        "/host-mount.mjs".to_owned(),
        (
            "text/javascript; charset=utf-8".to_owned(),
            host_mount.as_bytes().to_vec(),
        ),
    );

    let initial_md = fs::read_to_string(ed_dir.join("initial.md"))
        .unwrap()
        .replace("\r\n", "\n");
    let initial_doc = markdown_to_doc_record(&initial_md).expect("parse initial.md");

    // Second payload exercises all supported structured constructs (marks, links,
    // headings 1..6, ordered/unordered/task lists, code blocks, tables, references,
    // images, hard breaks, and unsafe-link sanitization).
    let rich_doc = json!({
        "blocks": [
            {
                "id": "b1", "kind": "heading", "level": 4, "start": 0, "language": "",
                "text": "Section Alpha",
                "inlines": [
                    { "id": "b1-i1", "kind": "text", "text": "Section ", "marks": [], "key": "", "alt": "" },
                    { "id": "b1-i2", "kind": "text", "text": "Alpha", "marks": [{ "kind": "strong", "href": "" }], "key": "", "alt": "" }
                ],
                "items": [], "rows": []
            },
            {
                "id": "b2", "kind": "paragraph", "level": 0, "start": 0, "language": "",
                "text": "Bold italic strike code docs unsafe\nRef",
                "inlines": [
                    { "id": "b2-i1", "kind": "text", "text": "Bold", "marks": [{ "kind": "strong", "href": "" }], "key": "", "alt": "" },
                    { "id": "b2-i2", "kind": "text", "text": " ", "marks": [], "key": "", "alt": "" },
                    { "id": "b2-i3", "kind": "text", "text": "italic", "marks": [{ "kind": "emphasis", "href": "" }], "key": "", "alt": "" },
                    { "id": "b2-i4", "kind": "text", "text": " ", "marks": [], "key": "", "alt": "" },
                    { "id": "b2-i5", "kind": "text", "text": "strike", "marks": [{ "kind": "strike", "href": "" }], "key": "", "alt": "" },
                    { "id": "b2-i6", "kind": "text", "text": " ", "marks": [], "key": "", "alt": "" },
                    { "id": "b2-i7", "kind": "text", "text": "code", "marks": [{ "kind": "code", "href": "" }], "key": "", "alt": "" },
                    { "id": "b2-i8", "kind": "text", "text": " ", "marks": [], "key": "", "alt": "" },
                    { "id": "b2-i9", "kind": "text", "text": "docs", "marks": [{ "kind": "link", "href": "https://example.com/docs" }], "key": "", "alt": "" },
                    { "id": "b2-i10", "kind": "text", "text": " ", "marks": [], "key": "", "alt": "" },
                    { "id": "b2-i11", "kind": "text", "text": "unsafe", "marks": [{ "kind": "link", "href": "javascript:alert(1)" }], "key": "", "alt": "" },
                    { "id": "b2-i12", "kind": "hard_break", "text": "", "marks": [], "key": "", "alt": "" },
                    { "id": "b2-i13", "kind": "reference", "text": "Doc Ref", "marks": [], "key": "doc-ref", "alt": "" }
                ],
                "items": [], "rows": []
            },
            {
                "id": "b3", "kind": "ordered_list", "level": 0, "start": 3, "language": "",
                "text": "Third\nFourth",
                "inlines": [],
                "items": [
                    { "id": "b3-o1", "text": "Third", "checked": false },
                    { "id": "b3-o2", "text": "Fourth", "checked": false }
                ],
                "rows": []
            },
            {
                "id": "b4", "kind": "bullet_list", "level": 0, "start": 0, "language": "",
                "text": "Item A\nItem B",
                "inlines": [],
                "items": [
                    { "id": "b4-l1", "text": "Item A", "checked": false },
                    { "id": "b4-l2", "text": "Item B", "checked": false }
                ],
                "rows": []
            },
            {
                "id": "b5", "kind": "task_list", "level": 0, "start": 0, "language": "",
                "text": "Done\nPending",
                "inlines": [],
                "items": [
                    { "id": "b5-t1", "text": "Done", "checked": true },
                    { "id": "b5-t2", "text": "Pending", "checked": false }
                ],
                "rows": []
            },
            {
                "id": "b6", "kind": "code_block", "level": 0, "start": 0, "language": "rust",
                "text": "fn main() {}",
                "inlines": [], "items": [], "rows": []
            },
            {
                "id": "b7", "kind": "blockquote", "level": 0, "start": 0, "language": "",
                "text": "Quoted line 1\nQuoted line 2",
                "inlines": [
                    { "id": "b7-i1", "kind": "text", "text": "Quoted ", "marks": [], "key": "", "alt": "" },
                    { "id": "b7-i2", "kind": "text", "text": "line 1", "marks": [{ "kind": "emphasis", "href": "" }], "key": "", "alt": "" },
                    { "id": "b7-i3", "kind": "hard_break", "text": "", "marks": [], "key": "", "alt": "" },
                    { "id": "b7-i4", "kind": "text", "text": "Quoted line 2", "marks": [], "key": "", "alt": "" }
                ],
                "items": [], "rows": []
            },
            {
                "id": "b8", "kind": "table", "level": 0, "start": 0, "language": "",
                "text": "Col A | Col B\n1 | 2",
                "inlines": [], "items": [],
                "rows": [
                    { "header": true, "cells": ["Col A", "Col B"] },
                    { "header": false, "cells": ["1", "2"] }
                ]
            },
            {
                "id": "b9", "kind": "horizontal_rule", "level": 0, "start": 0, "language": "",
                "text": "", "inlines": [], "items": [], "rows": []
            }
        ],
        "outline": [{ "node": "b1", "level": 4, "text": "Section Alpha" }]
    });

    let load_count = Arc::new(AtomicUsize::new(0));
    let initial_payload =
        serde_json::to_vec(&json!({ "document": initial_doc, "source": "" })).unwrap();
    let rich_payload = serde_json::to_vec(&json!({ "document": rich_doc, "source": "" })).unwrap();
    let load_count_srv = Arc::clone(&load_count);

    let srv = ParityServer::start(
        files,
        Box::new(move |method, path, _body, stream| {
            if method == "GET" && path == "/api/document-editor/initial" {
                let n = load_count_srv.fetch_add(1, Ordering::SeqCst);
                let payload = if n == 0 {
                    &initial_payload
                } else {
                    &rich_payload
                };
                write_http(stream, 200, "application/json", payload);
                return true;
            }
            false
        }),
    );

    let origin = srv.origin();
    with_chromium("cdp-standalone-doc-export", |cdp| {
        // 1. Load initial.md fixture and click the actual Export Markdown button!
        cdp.call("Page.navigate", json!({ "url": format!("{origin}/") }))?;
        wait_until(
            cdp,
            "document.documentElement?.dataset?.ready === 'true' && document.querySelector('.editor-surface .doc-root strong')?.textContent === 'structured'",
            "standalone document-editor did not mount initial fixture with <strong>structured</strong>",
        )?;
        cdp.eval_json(
            r#"Array.from(document.querySelectorAll('button')).find(b => b.textContent.trim() === 'Export Markdown').click()"#,
        )?;
        wait_until(
            cdp,
            "(document.querySelector('.status')?.textContent || '').includes('Exported Markdown (') && document.querySelector('pre.markdown-preview') !== null",
            "Export Markdown button did not populate markdown-preview",
        )?;
        let exported_initial = cdp
            .eval_json("document.querySelector('pre.markdown-preview').textContent")?
            .as_str()
            .unwrap()
            .to_owned();
        assert!(
            exported_initial.contains("## Project Notebook")
                && exported_initial.contains("**structured**")
                && exported_initial.contains("*inline*")
                && exported_initial.contains("`initial.json`")
                && exported_initial.contains("`document_editor`")
                && exported_initial.contains("- [x] ")
                && exported_initial.contains("- [ ] ")
                && exported_initial.contains("> All formatting commands")
                && exported_initial.contains("| Component | Role | Mode |\n| --- | --- | --- |"),
            "initial fixture export lost rich formatting or table structure:\n{exported_initial}"
        );
        let orig_parsed = documents::parse(
            &initial_md,
            Format::Markdown,
            ParseOptions { references: true },
            &NoLinks,
        )
        .unwrap()
        .document;
        let roundtrip_parsed = documents::parse(
            &exported_initial,
            Format::Markdown,
            ParseOptions { references: true },
            &NoLinks,
        )
        .unwrap()
        .document;
        assert_eq!(
            documents::semantic(&orig_parsed).unwrap(),
            documents::semantic(&roundtrip_parsed).unwrap(),
            "exported initial fixture is not semantically equivalent on reparse:\n{exported_initial}"
        );

        // 2. Edit text inside <strong>, toggle a task, apply Heading 2, re-export, and reparse!
        cdp.eval_json(
            r#"(() => {
              const p = document.querySelector('.editor-surface .doc-root p');
              const strong = p.querySelector('strong');
              const tn = strong.firstChild;
              p.focus();
              document.getSelection().setBaseAndExtent(tn, tn.data.length, tn, tn.data.length);
              return true;
            })()"#,
        )?;
        for ch in " live".chars() {
            cdp.dispatch_char(ch)?;
        }
        wait_until(
            cdp,
            "document.querySelector('.editor-surface .doc-root p strong')?.textContent === 'structured live'",
            "typing inside <strong> did not commit in standalone document-editor",
        )?;
        cdp.eval_json(
            r#"Array.from(document.querySelectorAll('button')).find(b => b.textContent.trim() === 'Heading 2').click()"#,
        )?;
        wait_until(
            cdp,
            "document.querySelectorAll('.editor-surface .doc-root h2').length === 2",
            "Heading 2 toolbar command did not convert active paragraph to h2",
        )?;
        cdp.eval_json(
            r#"document.querySelector('.editor-surface [role="checkbox"][aria-checked="false"]').click()"#,
        )?;
        wait_until(
            cdp,
            "document.querySelectorAll('.editor-surface [role=\"checkbox\"][aria-checked=\"true\"]').length === 2",
            "toggling task checkbox did not persist",
        )?;
        cdp.eval_json(
            r#"Array.from(document.querySelectorAll('button')).find(b => b.textContent.trim() === 'Export Markdown').click()"#,
        )?;
        wait_until(
            cdp,
            "(document.querySelector('pre.markdown-preview')?.textContent || '').includes('## Edit this **structured live**')",
            "re-exported Markdown did not include edited heading + preserved bold mark",
        )?;
        let exported_edited = cdp
            .eval_json("document.querySelector('pre.markdown-preview').textContent")?
            .as_str()
            .unwrap()
            .to_owned();
        let reparsed_edited = markdown_to_doc_record(&exported_edited)
            .expect("reparse edited Markdown into DocDocument");
        let reparsed_blocks = reparsed_edited["blocks"].as_array().unwrap();
        assert_eq!(reparsed_blocks[1]["kind"], json!("heading"));
        assert_eq!(reparsed_blocks[1]["level"], json!(2));
        assert!(
            reparsed_blocks[1]["inlines"]
                .as_array()
                .unwrap()
                .iter()
                .any(|i| i["text"] == "structured live"
                    && i["marks"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|m| m["kind"] == "strong")),
            "reparsed edited document lost bold mark on 'structured live': {reparsed_edited}"
        );
        assert_eq!(reparsed_blocks[2]["items"][1]["checked"], json!(true));

        // 3. Reload to receive the rich all-constructs document and verify full export!
        cdp.call(
            "Page.navigate",
            json!({ "url": format!("{origin}/?rich=1") }),
        )?;
        wait_until(
            cdp,
            "document.documentElement?.dataset?.ready === 'true' && document.querySelector('.editor-surface .doc-root h4')?.textContent === 'Section Alpha'",
            "rich constructs fixture did not mount",
        )?;
        cdp.eval_json(
            r#"Array.from(document.querySelectorAll('button')).find(b => b.textContent.trim() === 'Export Markdown').click()"#,
        )?;
        wait_until(
            cdp,
            "(document.querySelector('pre.markdown-preview')?.textContent || '').includes('#### Section **Alpha**')",
            "rich constructs Export Markdown did not render",
        )?;
        let exported_rich = cdp
            .eval_json("document.querySelector('pre.markdown-preview').textContent")?
            .as_str()
            .unwrap()
            .to_owned();
        for expected in [
            "#### Section **Alpha**",
            "**Bold** *italic* ~~strike~~ `code` [docs](https://example.com/docs) unsafe  \n[[doc-ref|Doc Ref]]",
            "3. Third\n4. Fourth",
            "- Item A\n- Item B",
            "- [x] Done\n- [ ] Pending",
            "```rust\nfn main() {}\n```",
            "> Quoted *line 1*  \n> Quoted line 2",
            "| Col A | Col B |\n| --- | --- |\n| 1 | 2 |",
            "---",
        ] {
            assert!(
                exported_rich.contains(expected),
                "rich export missing expected construct `{expected}`:\n{exported_rich}"
            );
        }
        assert!(
            !exported_rich.contains("javascript:"),
            "unsafe link must not be serialized as a Markdown link:\n{exported_rich}"
        );
        let reparsed_rich = markdown_to_doc_record(&exported_rich).expect("reparse rich Markdown");
        assert_eq!(reparsed_rich["blocks"].as_array().unwrap().len(), 9);
        assert_eq!(reparsed_rich["blocks"][0]["level"], json!(4));
        assert_eq!(reparsed_rich["blocks"][2]["start"], json!(3));
        assert_eq!(reparsed_rich["blocks"][5]["language"], json!("rust"));
        assert_eq!(reparsed_rich["blocks"][7]["kind"], json!("table"));

        assert_zero_js_and_zero_errors(cdp)?;
        Ok(())
    });

    let _ = fs::remove_dir_all(&out_dir);
}

#[test]
#[ignore = "requires real Chromium and freshly built actor_wasm_runtime.wasm + fetch_broker_wasm.wasm + doc_markdown_v1.wasm"]
fn chromium_document_editor_pr35_findings_2_3_4_web_and_wasm_parity() {
    use wodget::providers::neutral::doc_markdown;
    use wodget::wasm::compile_wasm_neutral;

    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let actor_wasm = fs::read(locate_or_build_wasm(
        &repo_root,
        "WODGET_ACTOR_WASM",
        "crates/actor-wasm-runtime",
        "actor_wasm_runtime.wasm",
    ))
    .unwrap();
    let broker_wasm = fs::read(locate_or_build_wasm(
        &repo_root,
        "WODGET_BROKER_WASM",
        "crates/fetch-broker-wasm",
        "fetch_broker_wasm.wasm",
    ))
    .unwrap();
    let doc_md_wasm = fs::read(locate_or_build_doc_markdown_wasm(&repo_root)).unwrap();
    let doc_md_digest = sha256_hex(&doc_md_wasm);

    // Extended editor app supporting:
    // - Finding 2: pasting beside & over an inline image
    // - Finding 3: insert_block for code_block / bullet_list / task_list + normalize_document + export
    // - Finding 4: export_doc with references: true AND references: false
    let app_src = r#"
app "DocEditorPR35Parity" {
  layout workspace;
  record DocMark { kind: text; href: text; }
  record DocInline { id: text; kind: text; text: text; marks: list<DocMark>; key: text; alt: text; }
  record DocListItem { id: text; text: text; checked: bool; }
  record DocTableRow { header: bool; cells: list<text>; }
  record DocBlock {
    id: text; kind: text; level: number; start: number; language: text; text: text;
    inlines: list<DocInline>; items: list<DocListItem>; rows: list<DocTableRow>;
  }
  record DocHeading { node: text; level: number; text: text; }
  record DocDocument { blocks: list<DocBlock>; outline: list<DocHeading>; }
  record DocWarning { code: text; line: number; column: number; }
  record ParseInput { source: text; format: text; references: bool; }
  record ParseOutput { document: DocDocument; warnings: list<DocWarning>; omitted_warnings: number; }
  record ExportInput { document: DocDocument; format: text; references: bool; }
  record ExportOutput { text: text; }
  record DocEditCommand {
    kind: text; block_id: text; index: number; text: text;
    level: number; mark: text; href: text; language: text;
  }
  record NormalizeInput { document: DocDocument; command: DocEditCommand; }
  record NormalizeOutput { document: DocDocument; changed: bool; normalized_kind: text; }
  record DocumentStyle {
    root: text; paragraph: text; heading: text; list: text; table: text;
    cell: text; code: text; image: text; reference: text; selection: text;
  }
  record EditorInput {
    document: DocDocument; revision: number; editable: bool;
    style: DocumentStyle; command: option<DocEditCommand>; command_seq: number;
  }
  record EditorReady { revision: number; blocks: number; }
  record EditorChanged { revision: number; sequence: number; document: DocDocument; }
  record EditorSelection {
    block_id: text; block_kind: text; marks: list<text>; can_undo: bool; can_redo: bool;
  }
  record EditorCommandApplied { command_seq: number; changed: bool; sequence: number; }
  record EditorRejected { reason: text; }
  union EditorEvent {
    Ready(EditorReady);
    Changed(EditorChanged);
    SelectionChanged(EditorSelection);
    CommandApplied(EditorCommandApplied);
    Rejected(EditorRejected);
  }
  record LoadInput { large: bool; }
  record Loaded { document: DocDocument; source: text; }

  capability load query(LoadInput) -> Loaded;
  capability parse query(ParseInput) -> ParseOutput;
  capability export_doc query(ExportInput) -> ExportOutput;
  capability normalize_cmd query(NormalizeInput) -> NormalizeOutput;
  capability editor view(EditorInput) -> EditorEvent;

  fn default_style() -> DocumentStyle = DocumentStyle {
    root: "doc-root", paragraph: "doc-paragraph", heading: "doc-heading",
    list: "doc-list", table: "doc-table", cell: "doc-cell", code: "doc-code",
    image: "doc-image", reference: "doc-reference", selection: ""
  };

  actor main {
    uses load, parse, export_doc, normalize_cmd, editor;
    ref edit: element_ref<editor>;
    state current: DocDocument = { blocks: [], outline: [] };
    state revision: number = 1;
    state sequence: number = 0;
    state command: option<DocEditCommand> = null;
    state command_seq: number = 0;
    state active_block_id: text = "";
    state exported_refs: text = "";
    state exported_plain_refs: text = "";

    resource initial: Loaded = load(LoadInput { large: false }) ready loaded;

    action loaded(v: Loaded) {
      set current = v.document;
      set revision = revision + 1;
    }

    action insert_code() {
      set command_seq = command_seq + 1;
      set command = DocEditCommand {
        kind: "insert_block", block_id: active_block_id, index: 0,
        text: "initial_code", level: 0, mark: "code_block", href: "", language: "rust"
      };
    }

    action insert_bullet() {
      set command_seq = command_seq + 1;
      set command = DocEditCommand {
        kind: "insert_block", block_id: active_block_id, index: 0,
        text: "initial_bullet", level: 0, mark: "bullet_list", href: "", language: ""
      };
    }

    action insert_task() {
      set command_seq = command_seq + 1;
      set command = DocEditCommand {
        kind: "insert_block", block_id: active_block_id, index: 0,
        text: "initial_task", level: 0, mark: "task_list", href: "", language: ""
      };
    }

    action normalize_and_export() {
      await settled nres = normalize_cmd(NormalizeInput {
        document: current,
        command: DocEditCommand {
          kind: "normalize_document", block_id: "", index: 0,
          text: "", level: 0, mark: "", href: "", language: ""
        }
      });
      match (nres) {
        Returned(nout) => {
          set current = nout.document;
          set revision = revision + 1;
          await settled eres1 = export_doc(ExportInput {
            document: nout.document, format: "markdown", references: true
          });
          match (eres1) {
            Returned(o1) => { set exported_refs = o1.text; }
            Failed(e) => {}
            Unknown(e) => {}
            Cancelled => {}
          }
          await settled eres2 = export_doc(ExportInput {
            document: nout.document, format: "markdown", references: false
          });
          match (eres2) {
            Returned(o2) => { set exported_plain_refs = o2.text; }
            Failed(e) => {}
            Unknown(e) => {}
            Cancelled => {}
          }
        }
        Failed(e) => {}
        Unknown(e) => {}
        Cancelled => {}
      }
    }

    action on_editor(ev: EditorEvent) {
      match (ev) {
        Ready(info) => {}
        Changed(ch) => {
          set current = ch.document;
          set sequence = ch.sequence;
        }
        SelectionChanged(sel) => { set active_block_id = sel.block_id; }
        CommandApplied(res) => { set sequence = res.sequence; }
        Rejected(rej) => {}
      }
    }

    view {
      <main class="editor-page">
        <div class="toolbar">
          <button type="button" class="ins-code" on:click={insert_code()}>Code</button>
          <button type="button" class="ins-bullet" on:click={insert_bullet()}>Bullet</button>
          <button type="button" class="ins-task" on:click={insert_task()}>Task</button>
          <button type="button" class="norm-export" on:click={normalize_and_export()}>NormalizeExport</button>
        </div>
        <section class="editor-surface">
          <host
            ref={edit}
            capability="editor"
            value={EditorInput {
              document: current, revision: revision, editable: true,
              style: default_style(), command: command, command_seq: command_seq
            }}
            on:event={on_editor(event)}
          ></host>
        </section>
        <pre class="doc-summary">{#each current.blocks as b key b.id}{b.id}:{b.kind}|inlines={#each b.inlines as i key i.id}{i.id},{/each}|items={#each b.items as it key it.id}{it.id},{/each};{/each}</pre>
        <pre class="exported-refs">{exported_refs}</pre>
        <pre class="exported-no-refs">{exported_plain_refs}</pre>
      </main>
    }
  }
}
"#;
    let policy_text =
        fs::read_to_string(repo_root.join("examples/uix-document-editor-policy.json")).unwrap();
    let policy = WodgetPolicy::from_json(&policy_text).expect("parse editor policy");
    let (inputs, approval) = doc_markdown::admission_for_policy(&policy, &doc_md_digest)
        .expect("doc_markdown admission");
    let op_ids = doc_markdown::op_ids_for_policy(&policy);

    // 1. Compile BOTH WASM bundle (with ConfinedWasm doc_markdown_v1.wasm) AND legacy web bundle!
    let rt_dir = stage_runtime_dir("cdp-pr35-doc-rt", &actor_wasm, &broker_wasm);
    let wasm_bundle = compile_wasm_neutral(
        app_src,
        &policy,
        Profile::Uix1,
        &inputs,
        &approval,
        &WasmEmitOptions {
            embed: true,
            runtime_dir: Some(rt_dir.clone()),
            runtime_catalog: wasm_host::catalog(&rt_dir),
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile PR35 doc parity WASM bundle");
    let _ = fs::remove_dir_all(&rt_dir);

    let web_app_src = app_src
        .replace(
            "capability parse query(ParseInput) -> ParseOutput;\n  capability export_doc query(ExportInput) -> ExportOutput;\n  capability normalize_cmd query(NormalizeInput) -> NormalizeOutput;\n",
            "",
        )
        .replace("uses load, parse, export_doc, normalize_cmd, editor;", "uses load, editor;")
        .replace(
            "    action normalize_and_export() {\n      await settled nres = normalize_cmd(NormalizeInput {\n        document: current,\n        command: DocEditCommand {\n          kind: \"normalize_document\", block_id: \"\", index: 0,\n          text: \"\", level: 0, mark: \"\", href: \"\", language: \"\"\n        }\n      });\n      match (nres) {\n        Returned(nout) => {\n          set current = nout.document;\n          set revision = revision + 1;\n          await settled eres1 = export_doc(ExportInput {\n            document: nout.document, format: \"markdown\", references: true\n          });\n          match (eres1) {\n            Returned(o1) => { set exported_refs = o1.text; }\n            Failed(e) => {}\n            Unknown(e) => {}\n            Cancelled => {}\n          }\n          await settled eres2 = export_doc(ExportInput {\n            document: nout.document, format: \"markdown\", references: false\n          });\n          match (eres2) {\n            Returned(o2) => { set exported_plain_refs = o2.text; }\n            Failed(e) => {}\n            Unknown(e) => {}\n            Cancelled => {}\n          }\n        }\n        Failed(e) => {}\n        Unknown(e) => {}\n        Cancelled => {}\n      }\n    }\n",
            "",
        )
        .replace(
            r#"          <button type="button" class="norm-export" on:click={normalize_and_export()}>NormalizeExport</button>"#,
            "",
        );
    let mut web_pol_val: Value = serde_json::from_str(&policy_text).unwrap();
    web_pol_val["actors"]["main"]["uses"] = json!(["load", "editor"]);
    for k in ["parse", "export_doc", "normalize_cmd"] {
        web_pol_val["operations"].as_object_mut().unwrap().remove(k);
        web_pol_val["providers"].as_object_mut().unwrap().remove(k);
    }
    let web_policy: WodgetPolicy = serde_json::from_value(web_pol_val).unwrap();
    let web_program = wodget::parser::parse(&web_app_src).expect("parse web parity app");
    let web_checked = wodget::check::check_profile(&web_program, &web_policy, Profile::Uix1)
        .expect("check web parity app");
    let web_artifacts = wodget::web::emit(&web_checked);

    let wasm_dir = unique_temp_dir("cdp-pr35-doc-wasm");
    wasm_bundle.write_to(&wasm_dir).unwrap();

    let mut web_files = BTreeMap::new();
    for (name, content) in web_artifacts.files {
        let mime = match Path::new(&name)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
        {
            "html" => "text/html; charset=utf-8",
            "css" => "text/css; charset=utf-8",
            "js" | "mjs" => "text/javascript; charset=utf-8",
            "json" => "application/json",
            _ => "application/octet-stream",
        };
        let path = if name == "index.html" {
            "/".to_owned()
        } else {
            format!("/{name}")
        };
        web_files.insert(path, (mime.to_owned(), content.into_bytes()));
    }
    if let Some((mime, bytes)) = web_files.get("/").cloned() {
        web_files.insert("/index.html".to_owned(), (mime, bytes));
    }

    let mut wasm_files = BTreeMap::new();
    load_dir_into_static(&wasm_dir, "", &mut wasm_files);
    wasm_files.insert(
        "/actor_wasm_runtime.wasm".to_owned(),
        ("application/wasm".to_owned(), actor_wasm),
    );
    wasm_files.insert(
        "/fetch_broker_wasm.wasm".to_owned(),
        ("application/wasm".to_owned(), broker_wasm),
    );
    wasm_files.insert(
        "/platform-caps/doc-markdown-v1.wasm".to_owned(),
        ("application/wasm".to_owned(), doc_md_wasm),
    );
    let wasm_html = r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>PR35 Doc Parity (WASM)</title>
</head>
<body>
<main id="app" class="workspace"></main>
<script type="module" src="/host-mount.mjs"></script>
</body>
</html>"#;
    let wasm_mount = format!(
        r#"import {{ mount }} from '/dom-shell.mjs';
const handle = await mount(document.getElementById('app'), {{
  config: '/manifest.json',
  disableAmbientFetch: true,
  capabilities: {{
    '{binding}': {{
      kind: 'wasm',
      url: '/platform-caps/doc-markdown-v1.wasm',
      opIds: {op_ids_json},
    }},
  }},
}});
globalThis.__WODGET_WASM__ = handle;
document.documentElement.dataset.ready = 'true';
"#,
        binding = doc_markdown::BINDING_ID,
        op_ids_json = serde_json::to_string(&op_ids).unwrap(),
    );
    wasm_files.insert(
        "/".to_owned(),
        (
            "text/html; charset=utf-8".to_owned(),
            wasm_html.as_bytes().to_vec(),
        ),
    );
    wasm_files.insert(
        "/index.html".to_owned(),
        (
            "text/html; charset=utf-8".to_owned(),
            wasm_html.as_bytes().to_vec(),
        ),
    );
    wasm_files.insert(
        "/host-mount.mjs".to_owned(),
        (
            "text/javascript; charset=utf-8".to_owned(),
            wasm_mount.into_bytes(),
        ),
    );

    let initial_payload = serde_json::to_vec(&json!({
        "source": "Before ![Diagram](img-1) after [[customer-42|Acme]]",
        "document": {
            "blocks": [
                {
                    "id": "b1",
                    "kind": "paragraph",
                    "level": 0,
                    "start": 0,
                    "language": "",
                    "text": "Before  after Acme",
                    "inlines": [
                        { "id": "b1-i1", "kind": "text", "text": "Before ", "marks": [], "key": "", "alt": "" },
                        { "id": "b1-i2", "kind": "image", "text": "", "marks": [], "key": "img-1", "alt": "Diagram" },
                        { "id": "b1-i3", "kind": "text", "text": " after ", "marks": [], "key": "", "alt": "" },
                        { "id": "b1-i4", "kind": "reference", "text": "Acme", "marks": [], "key": "customer-42", "alt": "" }
                    ],
                    "items": [],
                    "rows": []
                }
            ],
            "outline": []
        }
    }))
    .unwrap();

    let payload_web = Arc::new(initial_payload.clone());
    let web_srv = ParityServer::start(
        web_files,
        Box::new(move |method, path, _body, stream| {
            if method == "POST" && path == "/demo-api/document_load" {
                write_http(stream, 200, "application/json", &payload_web);
                return true;
            }
            false
        }),
    );
    let payload_wasm = Arc::new(initial_payload);
    let wasm_srv = ParityServer::start(
        wasm_files,
        Box::new(move |method, path, _body, stream| {
            if method == "POST" && path == "/demo-api/document_load" {
                write_http(stream, 200, "application/json", &payload_wasm);
                return true;
            }
            false
        }),
    );

    let web_origin = web_srv.origin();
    let wasm_origin = wasm_srv.origin();
    with_chromium("cdp-pr35-doc-parity", |cdp| {
        for (mode, url) in [
            ("web", format!("{web_origin}/")),
            ("wasm", format!("{wasm_origin}/")),
        ] {
            cdp.call("Page.navigate", json!({ "url": url }))?;
            wait_until(
                cdp,
                "document.querySelector('.editor-surface .doc-root p [data-inline-kind=\"image\"]') !== null && document.querySelector('.editor-surface .doc-root p [data-inline-kind=\"reference\"]') !== null",
                &format!("{mode}: editor with inline image and reference did not mount"),
            )?;

            // --- Finding 2A: Collapsed paste immediately BEFORE inline image -> image MUST survive! ---
            let before_paste = cdp.eval_json(
                r#"(() => {
                  const p = document.querySelector('.editor-surface .doc-root p');
                  const img = p.querySelector('[data-inline-kind="image"]');
                  p.focus();
                  const idx = Array.prototype.indexOf.call(p.childNodes, img);
                  const sel = document.getSelection();
                  const r = document.createRange();
                  r.setStart(p, idx);
                  r.setEnd(p, idx);
                  sel.removeAllRanges();
                  sel.addRange(r);
                  const dt = new DataTransfer();
                  dt.setData('text/plain', 'PRE ');
                  p.dispatchEvent(new ClipboardEvent('paste', { clipboardData: dt, bubbles: true, cancelable: true }));
                  return {
                    imgCount: p.querySelectorAll('[data-inline-kind="image"]').length,
                    refCount: p.querySelectorAll('[data-inline-kind="reference"]').length,
                    text: p.textContent,
                  };
                })()"#,
            )?;
            assert_eq!(
                before_paste["imgCount"],
                json!(1),
                "{mode}: pasting immediately BEFORE image must NOT delete it: {before_paste}"
            );
            assert_eq!(before_paste["refCount"], json!(1), "{mode}");
            assert_eq!(
                before_paste["text"],
                json!("Before PRE Diagram after Acme"),
                "{mode}: text after pre-image paste"
            );

            // --- Finding 2B: Collapsed paste immediately AFTER inline image -> image MUST survive! ---
            let after_paste = cdp.eval_json(
                r#"(() => {
                  const p = document.querySelector('.editor-surface .doc-root p');
                  const img = p.querySelector('[data-inline-kind="image"]');
                  p.focus();
                  const idx = Array.prototype.indexOf.call(p.childNodes, img);
                  const sel = document.getSelection();
                  const r = document.createRange();
                  r.setStart(p, idx + 1);
                  r.setEnd(p, idx + 1);
                  sel.removeAllRanges();
                  sel.addRange(r);
                  const dt = new DataTransfer();
                  dt.setData('text/plain', ' POST');
                  p.dispatchEvent(new ClipboardEvent('paste', { clipboardData: dt, bubbles: true, cancelable: true }));
                  return {
                    imgCount: p.querySelectorAll('[data-inline-kind="image"]').length,
                    refCount: p.querySelectorAll('[data-inline-kind="reference"]').length,
                    text: p.textContent,
                  };
                })()"#,
            )?;
            assert_eq!(
                after_paste["imgCount"],
                json!(1),
                "{mode}: pasting immediately AFTER image must NOT delete it: {after_paste}"
            );
            assert_eq!(after_paste["refCount"], json!(1), "{mode}");
            assert_eq!(
                after_paste["text"],
                json!("Before PRE Diagram POST after Acme"),
                "{mode}: text after post-image paste"
            );

            // --- Finding 2C: Non-collapsed paste covering the inline image -> image MUST be replaced! ---
            let cover_paste = cdp.eval_json(
                r#"(() => {
                  const p = document.querySelector('.editor-surface .doc-root p');
                  const img = p.querySelector('[data-inline-kind="image"]');
                  p.focus();
                  const idx = Array.prototype.indexOf.call(p.childNodes, img);
                  const sel = document.getSelection();
                  const r = document.createRange();
                  r.setStart(p, idx);
                  r.setEnd(p, idx + 1);
                  sel.removeAllRanges();
                  sel.addRange(r);
                  const dt = new DataTransfer();
                  dt.setData('text/plain', 'REPLACED');
                  p.dispatchEvent(new ClipboardEvent('paste', { clipboardData: dt, bubbles: true, cancelable: true }));
                  return {
                    imgCount: p.querySelectorAll('[data-inline-kind="image"]').length,
                    refCount: p.querySelectorAll('[data-inline-kind="reference"]').length,
                    text: p.textContent,
                  };
                })()"#,
            )?;
            assert_eq!(
                cover_paste["imgCount"],
                json!(0),
                "{mode}: non-collapsed selection covering image must replace it: {cover_paste}"
            );
            assert_eq!(cover_paste["refCount"], json!(1), "{mode}");
            assert_eq!(
                cover_paste["text"],
                json!("Before PRE REPLACED POST after Acme"),
                "{mode}: text after replacing image"
            );

            // --- Finding 3: Insert code_block, bullet_list, task_list; edit them; verify zero stale inlines / duplicate IDs ---
            cdp.eval_json("document.querySelector('button.ins-code').click()")?;
            wait_until(
                cdp,
                "document.querySelector('.editor-surface .doc-root pre code') !== null",
                &format!("{mode}: code_block not inserted"),
            )?;
            cdp.eval_json(
                r#"(() => {
                  const code = document.querySelector('.editor-surface .doc-root pre code');
                  code.focus();
                  code.textContent = 'fn updated_rust() {}';
                  code.dispatchEvent(new Event('input', { bubbles: true }));
                  return true;
                })()"#,
            )?;
            cdp.eval_json("document.querySelector('button.ins-bullet').click()")?;
            wait_until(
                cdp,
                "document.querySelector('.editor-surface .doc-root ul:not([aria-label]) li span') !== null",
                &format!("{mode}: bullet_list not inserted"),
            )?;
            cdp.eval_json(
                r#"(() => {
                  const sp = document.querySelector('.editor-surface .doc-root ul:not([aria-label]) li span');
                  sp.focus();
                  sp.textContent = 'updated_bullet_item';
                  sp.dispatchEvent(new Event('input', { bubbles: true }));
                  return true;
                })()"#,
            )?;
            cdp.eval_json("document.querySelector('button.ins-task').click()")?;
            wait_until(
                cdp,
                "document.querySelector('.editor-surface .doc-root ul[aria-label=\"Tasks\"] li span') !== null",
                &format!("{mode}: task_list not inserted"),
            )?;
            cdp.eval_json(
                r#"(() => {
                  const sp = document.querySelector('.editor-surface .doc-root ul[aria-label="Tasks"] li span');
                  sp.focus();
                  sp.textContent = 'updated_task_item';
                  sp.dispatchEvent(new Event('input', { bubbles: true }));
                  return true;
                })()"#,
            )?;
            wait_until(
                cdp,
                "(document.querySelector('pre.doc-summary')?.textContent || '').includes(':task_list|inlines=|items=')",
                &format!(
                    "{mode}: doc-summary did not reflect structured blocks with empty inlines"
                ),
            )?;
            let summary = cdp
                .eval_json("document.querySelector('pre.doc-summary').textContent")?
                .as_str()
                .unwrap()
                .to_owned();
            // Verify zero inlines on code_block / bullet_list / task_list and zero duplicate IDs!
            let mut all_ids = Vec::new();
            for part in summary.split(';').filter(|s| !s.is_empty()) {
                let segs: Vec<&str> = part.split('|').collect();
                let (bid, bkind) = segs[0].split_once(':').unwrap();
                all_ids.push(bid.to_owned());
                let inl = segs[1].strip_prefix("inlines=").unwrap();
                let itm = segs[2].strip_prefix("items=").unwrap();
                if matches!(bkind, "code_block" | "bullet_list" | "task_list") {
                    assert!(
                        inl.is_empty(),
                        "{mode}: structured block {bid} ({bkind}) must have empty inlines, got `{inl}`"
                    );
                }
                for id in inl
                    .split(',')
                    .chain(itm.split(','))
                    .filter(|s| !s.is_empty())
                {
                    assert!(
                        !all_ids.contains(&id.to_owned()),
                        "{mode}: duplicate node ID `{id}` in summary `{summary}`"
                    );
                    all_ids.push(id.to_owned());
                }
            }

            if mode == "wasm" {
                // --- Finding 3 + Finding 4 via real ConfinedWasm doc_markdown_v1.wasm ---
                cdp.eval_json("document.querySelector('button.norm-export').click()")?;
                wait_until(
                    cdp,
                    "(document.querySelector('pre.exported-refs')?.textContent || '').includes('updated_task_item') && (document.querySelector('pre.exported-no-refs')?.textContent || '').includes('updated_task_item')",
                    "doc_markdown_v1.wasm normalize + export did not complete",
                )?;
                let exported_refs = cdp
                    .eval_json("document.querySelector('pre.exported-refs').textContent")?
                    .as_str()
                    .unwrap()
                    .to_owned();
                let exported_no_refs = cdp
                    .eval_json("document.querySelector('pre.exported-no-refs').textContent")?
                    .as_str()
                    .unwrap()
                    .to_owned();

                // Finding 3: edited code_block, bullet_list, task_list survive normalize + export!
                assert!(
                    exported_refs.contains("```rust\nfn updated_rust() {}\n```"),
                    "code_block edit reverted or lost:\n{exported_refs}"
                );
                assert!(
                    exported_refs.contains("- updated_bullet_item"),
                    "bullet_list edit reverted or lost:\n{exported_refs}"
                );
                assert!(
                    exported_refs.contains("- [ ] updated_task_item"),
                    "task_list edit reverted or lost:\n{exported_refs}"
                );
                assert!(
                    !exported_refs.contains("initial_code")
                        && !exported_refs.contains("initial_bullet")
                        && !exported_refs.contains("initial_task"),
                    "stale initial text leaked after normalize/export:\n{exported_refs}"
                );

                // Finding 4: references: true preserves `[[customer-42|Acme]]`, references: false strips to `Acme`!
                assert!(
                    exported_refs.contains("[[customer-42|Acme]]"),
                    "export with references: true lost reference syntax:\n{exported_refs}"
                );
                assert!(
                    exported_no_refs.contains("Acme")
                        && !exported_no_refs.contains("[[customer-42|Acme]]"),
                    "export with references: false did not strip reference syntax:\n{exported_no_refs}"
                );
            }
        }
        assert_zero_js_and_zero_errors(cdp)?;
        Ok(())
    });

    let _ = fs::remove_dir_all(&wasm_dir);
}
