//! End-to-end deterministic Rust tests and real headless Chromium CDP tests for
//! WebAssembly as a first-class Wodget compilation target (`src/backends/wasm/`).
//!
//! Deterministic checks:
//!   cargo test --locked --test wasm_target
//!
//! Real headless Chromium CDP test (intermixed injected WASM capability +
//! injected JS capability in the same WASM-compiled Wodget actor, ZERO app.js,
//! ZERO ses.js, plus security rejection suite):
//!   cargo test --locked --test wasm_target -- --ignored --nocapture

use fetch_boundary_checked::{
    authority::{Atom, Owner},
    dispatch::{Field, Request},
    mediation::{Command, Frame, Observation, execute},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    env, fs,
    io::{Read, Write},
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Command as ProcessCommand, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use wodget::{
    boundary::admission as boundary,
    check::Policy as WodgetPolicy,
    flow_contract::Contract,
    providers::neutral::{
        abi::{Delivery, Trust},
        admission::{
            self as neutral_admission, Inputs as NeutralInputs, Package as NeutralPackage,
        },
        binding::{self as neutral_binding, Manifest as NeutralManifest},
        contract::{
            self as neutral_contract, Contract as NeutralContract, Limits as NeutralLimits,
        },
        fetch_profile::{
            Execution as FetchProfileExecution, Reason as FetchProfileReason,
            Status as FetchProfileStatus, build_wasm_report,
        },
        plans as neutral_plans,
    },
    wasm::{
        NeutralStreamLimits, QueryParamSpec, WIR_MAGIC, WIR_VERSION, WasmEmitOptions, WasmManifest,
        compile_wasm, compile_wasm_embed, compile_wasm_neutral, dom_shell,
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

/// Emit options for white-box source-audit tests that assert on exact readable
/// internal JS variable/function declarations prior to Oxc minification.
fn unminified_options() -> WasmEmitOptions {
    WasmEmitOptions {
        minify_js: false,
        ..WasmEmitOptions::default()
    }
}

// Always validate and bind the exact local bytes served by the CDP fixture.
// Select the experimental pair before publishing any URLs to the browser.
fn attach_browser_runtime(bundle: &mut wodget::wasm::WasmBundle, dir: &Path) {
    let features = bundle.manifest.dom_shell_features;
    if features.has_per_actor_isolation && std::env::var_os("WODGET_TEST_STAGED_HOST").is_some() {
        if features.has_hydration {
            bundle.attach_staged_ssr(dir, true).unwrap();
        } else {
            bundle.attach_staged_csr(dir, true).unwrap();
        }
    } else {
        bundle.attach_runtime_dir(dir).unwrap();
    }
}

fn unique_temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = env::temp_dir().join(format!(
        "wodget-wasm-target-{label}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

const DUAL_CAP_SOURCE: &str = r#"
app "Wodget WASM Target - Dual Capabilities" {
  layout shell;

  record CatalogQuery { filter: text; }
  record CatalogItem { id: text; name: text; kind: text; }
  record CatalogResult { items: list<CatalogItem>; source: text; }
  record AddRequest { name: text; kind: text; }
  record AddResult { ok: bool; added: text; total: number; }

  capability list_items query(CatalogQuery)->CatalogResult;
  capability add_item mutation(AddRequest)->AddResult;

  style {
    body { font-family: system-ui, sans-serif; background: #f3f7f5; color: #12231c; margin: 0; }
    .shell { max-width: 1120px; margin: 0 auto; padding: 20px 24px; display: grid; gap: 16px; }
    .hero { background: #0f2c23; color: #f2fbf7; border-radius: 14px; padding: 20px 24px; display: flex; justify-content: space-between; align-items: center; }
    .hero h1 { margin: 0 0 6px 0; font-size: 21px; }
    .hero p { margin: 0; color: #b7d7c8; font-size: 13px; }
    .badge-row { display: flex; gap: 8px; }
    .badge { background: #1d4d3d; color: #d8f5e6; border: 1px solid #32705b; border-radius: 999px; padding: 5px 12px; font-size: 12px; font-weight: 600; }
    .grid { display: grid; grid-template-columns: 1.35fr 1fr; gap: 16px; }
    .card { background: #ffffff; border: 1px solid #d4e2da; border-radius: 12px; padding: 16px 18px; }
    .card h2 { margin: 0 0 10px 0; font-size: 15px; color: #123328; }
    .row { display: flex; gap: 10px; margin-bottom: 12px; }
    .row input { flex: 1; padding: 8px 12px; border: 1px solid #b6cbc0; border-radius: 8px; font-size: 14px; }
    .btn { background: #146348; color: #ffffff; border: 0; border-radius: 8px; padding: 8px 16px; font-weight: 600; cursor: pointer; }
    .btn-secondary { background: #e8f1ec; color: #123328; border: 1px solid #c3d7cc; border-radius: 8px; padding: 7px 13px; font-weight: 600; cursor: pointer; }
    .list { list-style: none; padding: 0; margin: 0; display: grid; gap: 8px; }
    .item { display: flex; justify-content: space-between; align-items: center; padding: 9px 12px; border-radius: 8px; background: #f6faf8; border: 1px solid #dce9e2; }
    .item-name { font-weight: 600; }
    .item-tag { font-size: 12px; color: #1c5b44; background: #e2f2ea; padding: 2px 8px; border-radius: 999px; }
    .source-meta { margin: 0 0 10px 0; font-size: 12px; color: #36594b; }
    .status { margin-top: 10px; padding: 9px 12px; border-radius: 8px; background: #eef6f2; color: #144434; font-size: 13px; }
  }

  actor catalog {
    uses list_items, add_item;
    state filter: text = "";
    state draft_name: text = "";
    state status_msg: text = "Waiting for mutation";
    resource items: CatalogResult = list_items(CatalogQuery { filter: filter });

    action create_entry() {
      if (length(draft_name) > 0) {
        let res = await add_item(AddRequest { name: draft_name, kind: "js-capability" });
        set draft_name = "";
        set status_msg = "Added via JS capability: " + res.added;
        refresh items;
      }
    }

    action reload_catalog() {
      refresh items;
    }

    view {
      <section class="hero">
        <div>
          <h1>Wodget WASM Target - Dual Capabilities</h1>
          <p>First-class app.wir actor + injected WASM capability + injected JS capability (0 B app.js, 0 B ses.js)</p>
        </div>
        <div class="badge-row">
          <span class="badge">WASM Actor</span>
          <span class="badge">WASM Cap + JS Cap</span>
          <span class="badge">Zero SES</span>
        </div>
      </section>
      <div class="grid">
        <section class="card">
          <h2>Catalog Query (Injected WASM Capability)</h2>
          <div class="row">
            <button class="btn-secondary refresh-btn" on:click={reload_catalog()}>Refresh via WASM Cap</button>
          </div>
          {#if has_value(items.data)}
            <p class="source-meta">Source: {value_or(items.data, CatalogResult { items: [], source: "" }).source}</p>
            <ul class="list">
              {#each value_or(items.data, CatalogResult { items: [], source: "" }).items as item key item.id}
                <li class="item">
                  <span class="item-name">{item.name}</span>
                  <span class="item-tag">{item.kind}</span>
                </li>
              {/each}
            </ul>
          {/if}
        </section>
        <section class="card">
          <h2>Create Mutation (Injected JS Capability)</h2>
          <div class="row">
            <input class="draft-input" type="text" placeholder="Enter new station name" bind:value={draft_name}>
            <button class="btn add-btn" on:click={create_entry()}>Add Item</button>
          </div>
          <p class="status">{status_msg}</p>
        </section>
      </div>
    }
  }
}
"#;

const DUAL_CAP_POLICY: &str = r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {
    "CatalogQuery": { "filter": "text" },
    "CatalogItem": { "id": "text", "name": "text", "kind": "text" },
    "CatalogResult": { "items": { "list": { "record": "CatalogItem" } }, "source": "text" },
    "AddRequest": { "name": "text", "kind": "text" },
    "AddResult": { "ok": "bool", "added": "text", "total": "number" }
  },
  "providers": {
    "catalog_wasm": { "transport": "json", "path": "/api/catalog/list" },
    "mutator_js": { "transport": "json", "path": "/api/catalog/add" }
  },
  "operations": {
    "list_items": {
      "kind": "query",
      "input": { "record": "CatalogQuery" },
      "output": { "record": "CatalogResult" },
      "binding": "catalog_wasm"
    },
    "add_item": {
      "kind": "mutation",
      "input": { "record": "AddRequest" },
      "output": { "record": "AddResult" },
      "binding": "mutator_js"
    }
  },
  "actors": {
    "catalog": {
      "reads": [],
      "uses": ["list_items", "add_item"]
    }
  }
}"#;

const DRAG_BOARD_SOURCE: &str = r#"
app "Wodget WASM Drag Highlight Parity" {
  layout board;
  style {
    .board { display: grid; grid-template-columns: 1fr 1fr; gap: 16px; padding: 16px; }
    .column { background: #f1f1f1; padding: 12px; min-height: 160px; }
    .card { background: white; border: 1px solid #ddd; padding: 10px; }
  }
  actor board {
    state stage: text = "todo";
    interaction move_card {
      source text;
      target text;
      placement container;
      accept(card, to) = stage != to;
      drop relocate;
    }
    action relocate(card: text, to: text) {
      set stage = to;
    }
    view {
      <div class="board" drag:surface={move_card}>
        <section class="column col-todo" drag:target={move_card} drag:key="todo" drag:value="todo" drag:label="Todo column">
          <h3>Todo</h3>
          {#if stage == "todo"}
            <article class="card" drag:preview="clone">
              <button class="handle" drag:source={move_card} drag:key="c1" drag:value="c1" drag:label="Card 1">Move Card 1</button>
            </article>
          {/if}
        </section>
        <section class="column col-done" drag:target={move_card} drag:key="done" drag:value="done" drag:label="Done column">
          <h3>Done</h3>
          {#if stage == "done"}
            <article class="card" drag:preview="clone">
              <button class="handle" drag:source={move_card} drag:key="c1" drag:value="c1" drag:label="Card 1">Move Card 1</button>
            </article>
          {/if}
        </section>
      </div>
    }
  }
}
"#;

const DRAG_BOARD_POLICY: &str = r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {},
  "providers": {},
  "operations": {},
  "actors": {
    "board": { "reads": [], "uses": [] }
  }
}"#;

// ============================================================================
// DETERMINISTIC RUST UNIT / CLI TESTS
// ============================================================================

#[test]
fn wasm_cli_value_profile_is_explicit_and_versioned() {
    let out = unique_temp_dir("value-profile");
    // examples/hello-world declares a store capability (`capability post writes board.message`),
    // so it emits WIR v10 carrying the capability table plus the explicit value-profile byte.
    let slice_v = wodget::wasm::ir_encode::WIR_STORE_SCHEMA_VERSION;
    let cap_v = wodget::wasm::ir_encode::WIR_CAP_TABLE_VERSION;
    for (flags, expected) in [
        (vec![], Some(("bounded", slice_v, 0u8, "actor-0.wir"))),
        (
            vec!["--value-profile=bounded"],
            Some(("bounded", slice_v, 0u8, "actor-0.wir")),
        ),
        (
            vec!["--value-profile=complete"],
            Some(("complete", slice_v, 1u8, "actor-0.wir")),
        ),
        (
            vec!["--no-per-actor-isolation", "--value-profile=complete"],
            Some(("complete", cap_v, 1u8, "app.wir")),
        ),
        (vec!["--value-profile=other"], None),
        (
            vec!["--value-profile=complete", "--value-profile=bounded"],
            None,
        ),
    ] {
        let result = std::process::Command::new(env!("CARGO_BIN_EXE_wodget"))
            .args(flags)
            .args([
                "compile-wasm-embed",
                "examples/hello-world/app.wodget",
                "examples/hello-world/policy.json",
            ])
            .arg(&out)
            .output()
            .unwrap();
        assert_eq!(
            result.status.success(),
            expected.is_some(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        if let Some((profile, version, profile_byte, wir_file)) = expected {
            let manifest: Value =
                serde_json::from_slice(&fs::read(out.join("manifest.json")).unwrap()).unwrap();
            let wir = fs::read(out.join(wir_file)).unwrap();
            assert_eq!(manifest["value_profile"], profile);
            assert_eq!(manifest["wir_version"], version);
            assert_eq!(u32::from_le_bytes(wir[4..8].try_into().unwrap()), version);
            assert_eq!(wir[8], profile_byte);
        }
    }
    let wrong_target = std::process::Command::new(env!("CARGO_BIN_EXE_wodget"))
        .args(["--value-profile=complete", "registry-check"])
        .output()
        .unwrap();
    assert!(!wrong_target.status.success());
    assert!(
        String::from_utf8_lossy(&wrong_target.stderr).contains("requires a WASM compile target")
    );
    fs::remove_dir_all(out).unwrap();
}

#[test]
fn compile_wasm_cli_compiles_real_apps_with_zero_app_js_and_zero_ses_js() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let wodget_bin = PathBuf::from(env!("CARGO_BIN_EXE_wodget"));
    let out_base = unique_temp_dir("cli-apps");

    let cases: [(&str, &str, &str, Option<&str>, bool); 4] = [
        (
            "crm",
            "examples/crm/app.wodget",
            "examples/crm/policy.json",
            None,
            false,
        ),
        (
            "crm-board",
            "examples/crm-board/app.wodget",
            "examples/crm-board/policy.json",
            None,
            false,
        ),
        (
            "ui-controls",
            "examples/ui-controls/app.wodget",
            "examples/ui-controls/policy.json",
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
    ];

    for (name, source, policy, profile, use_repo_root) in cases {
        let out_dir = out_base.join(name);
        let mut cmd = ProcessCommand::new(&wodget_bin);
        cmd.current_dir(&repo_root);
        if let Some(p) = profile {
            cmd.arg(format!("--profile={p}"));
        }
        if use_repo_root {
            cmd.arg("--root").arg(&repo_root);
        }
        cmd.arg("compile-wasm")
            .arg(repo_root.join(source))
            .arg(repo_root.join(policy))
            .arg(&out_dir);

        let output = cmd.output().expect("run wodget compile-wasm");
        assert!(
            output.status.success(),
            "{name}: compile-wasm failed:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );

        // ZERO app.js and ZERO ses.js!
        assert!(
            !out_dir.join("app.js").exists(),
            "{name}: app.js must not be emitted"
        );
        assert!(
            !out_dir.join("ses.js").exists(),
            "{name}: ses.js must not be emitted"
        );

        // Default per-actor mode emits ZERO app.wir and valid WIR1 v12 slices.
        assert!(
            !out_dir.join("app.wir").exists(),
            "{name}: default per-actor compile-wasm must not emit app.wir"
        );

        // Compiled CSS present.
        let css = fs::read_to_string(out_dir.join("app.css")).expect("app.css");
        assert!(!css.is_empty(), "{name}: app.css empty");

        // manifest.json SHA-256 digests match files on disk.
        let manifest_text =
            fs::read_to_string(out_dir.join("manifest.json")).expect("manifest.json");
        let manifest: WasmManifest =
            serde_json::from_str(&manifest_text).expect("valid WasmManifest");
        assert_eq!(manifest.schema_version, 1);
        assert_eq!(manifest.target, "wasm-standalone");
        assert_eq!(manifest.host_abi_version, Some(1), "{name}: isolated CLI");
        let staged = wodget::wasm::RuntimeCatalog::staged().broker.unwrap();
        let pin = &manifest.artifacts["fetch_broker_wasm.wasm"];
        assert_eq!(pin.sha256, staged.sha256);
        assert_eq!(pin.bytes, staged.bytes);
        assert_eq!(
            manifest.actor_isolation,
            Some(wodget::wasm::ActorIsolationMode::PerActor)
        );
        assert_eq!(
            manifest.wir_version,
            wodget::wasm::ir_encode::WIR_STORE_SCHEMA_VERSION
        );
        assert!(!manifest.ses_required);
        for idx in 0..manifest.actor_count {
            let wir = fs::read(out_dir.join(format!("actor-{idx}.wir")))
                .unwrap_or_else(|e| panic!("{name}: missing actor-{idx}.wir: {e}"));
            assert!(wir.len() > 32, "{name}: actor-{idx}.wir too small");
            assert_eq!(&wir[..4], WIR_MAGIC, "{name}: bad WIR1 magic");
            let wir_ver = u32::from_le_bytes(wir[4..8].try_into().unwrap());
            assert_eq!(
                wir_ver,
                wodget::wasm::ir_encode::WIR_STORE_SCHEMA_VERSION,
                "{name}: expected WIR v12 slice"
            );
        }

        // Clean ES module dom-shell.mjs without eval/Function/innerHTML/SES.
        let shell = fs::read_to_string(out_dir.join("dom-shell.mjs")).expect("dom-shell.mjs");
        let shell_code = strip_js_comments(&shell);
        assert!(shell_code.contains("export async function mount("));
        assert!(
            !shell_code.contains("lab-drag-overlay"),
            "{name}: dom-shell.mjs must keep drag overlay code out of the fixed kernel"
        );
        if manifest.dom_shell_features.has_drag {
            let drag_ref = manifest
                .runtime
                .adapters
                .get("drag")
                .expect("has_drag bundle must declare runtime.adapters.drag");
            assert_eq!(drag_ref.module, "./adapters/drag.mjs");
            let drag_js =
                fs::read_to_string(out_dir.join("adapters/drag.mjs")).expect("adapters/drag.mjs");
            assert!(drag_js.contains("data-drag-over"));
            assert!(drag_js.contains("data-dragging"));
            assert!(drag_js.contains("lab-drag-overlay"));
            assert!(drag_js.contains("setPointerCapture"));
        } else {
            assert!(
                !manifest.runtime.adapters.contains_key("drag")
                    && !out_dir.join("adapters/drag.mjs").exists(),
                "{name}: bundle without drag must emit 0 drag adapter files"
            );
        }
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

        // Standalone index.html has CSP 'wasm-unsafe-eval' and NO ses.js / app.js / unsafe-eval.
        let html = fs::read_to_string(out_dir.join("index.html")).expect("index.html");
        assert!(
            html.contains("script-src 'self' 'wasm-unsafe-eval'"),
            "{name}: missing wasm-unsafe-eval CSP"
        );
        assert!(
            !html.contains("'unsafe-eval'"),
            "{name}: must not use unsafe-eval"
        );
        assert!(
            !html.contains("ses.js"),
            "{name}: index.html must not reference ses.js"
        );
        assert!(
            !html.contains("app.js"),
            "{name}: index.html must not reference app.js"
        );
        assert!(
            html.contains("dom-shell.mjs"),
            "{name}: index.html must load dom-shell.mjs"
        );

        for (rel, digest_entry) in &manifest.artifacts {
            assert_eq!(
                digest_entry.sha256.len(),
                64,
                "{name}: {rel} must have a valid 64-hex sha256 digest"
            );
            // Externally hosted runtime `.wasm` entries are catalog-pinned in
            // `manifest.artifacts` without `--runtime-dir` copying bytes to disk.
            if rel.ends_with(".wasm") && !out_dir.join(rel).exists() {
                assert!(digest_entry.bytes > 0, "{name}: {rel} catalog bytes");
                continue;
            }
            let disk_bytes = fs::read(out_dir.join(rel))
                .unwrap_or_else(|e| panic!("{name}: missing manifest artifact {rel}: {e}"));
            assert_eq!(
                disk_bytes.len(),
                digest_entry.bytes,
                "{name}: {rel} size mismatch"
            );
            assert_eq!(
                sha256_hex(&disk_bytes),
                digest_entry.sha256,
                "{name}: {rel} sha256 mismatch"
            );
        }
    }

    // Verify compile-wasm-embed omits index.html and is deterministic byte-for-byte.
    let embed_a = out_base.join("embed-a");
    let embed_b = out_base.join("embed-b");
    for (dir, args) in [
        (&embed_a, vec!["compile-wasm-embed"]),
        (&embed_b, vec!["--target=wasm", "--embed", "compile"]),
    ] {
        let output = ProcessCommand::new(&wodget_bin)
            .current_dir(&repo_root)
            .args(&args)
            .arg(repo_root.join("examples/crm-board/app.wodget"))
            .arg(repo_root.join("examples/crm-board/policy.json"))
            .arg(dir)
            .output()
            .expect("run embed compile");
        assert!(
            output.status.success(),
            "embed compile failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(!dir.join("index.html").exists());
        assert!(!dir.join("app.wir").exists());
        assert!(!dir.join("app.js").exists());
        assert!(!dir.join("ses.js").exists());
    }
    for file in ["actor-0.wir", "app.css", "dom-shell.mjs", "manifest.json"] {
        assert_eq!(
            fs::read(embed_a.join(file)).unwrap(),
            fs::read(embed_b.join(file)).unwrap(),
            "non-deterministic WASM embed output for {file}"
        );
    }

    let _ = fs::remove_dir_all(&out_base);
}

#[test]
fn dom_shell_tree_shaking_runtime_profile_and_wir_v4_string_table() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let wodget_bin = PathBuf::from(env!("CARGO_BIN_EXE_wodget"));
    let out_base = unique_temp_dir("tree-shake-wir-v4");

    let compile_app = |name: &str, src: &str, pol: &str, profile: Option<&str>, use_root: bool| {
        let out_dir = out_base.join(name);
        let mut cmd = ProcessCommand::new(&wodget_bin);
        // This test compares the CLI byte-for-byte with the immediate
        // emitter below. Keep that rollback path independently exercised.
        cmd.arg("--immediate-shell");
        cmd.current_dir(&repo_root);
        if let Some(p) = profile {
            cmd.arg(format!("--profile={p}"));
        }
        if use_root {
            cmd.arg("--root").arg(&repo_root);
        }
        cmd.arg("compile-wasm")
            .arg(repo_root.join(src))
            .arg(repo_root.join(pol))
            .arg(&out_dir);
        let output = cmd.output().expect("run compile-wasm");
        assert!(
            output.status.success(),
            "{name}: compile-wasm failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let manifest: WasmManifest =
            serde_json::from_str(&fs::read_to_string(out_dir.join("manifest.json")).unwrap())
                .expect("valid WasmManifest");
        assert_eq!(manifest.host_abi_version, None);
        let wir = fs::read(out_dir.join("actor-0.wir")).expect("actor-0.wir");
        let total_wir_bytes: usize = (0..manifest.actor_count)
            .map(|i| {
                fs::metadata(out_dir.join(format!("actor-{i}.wir")))
                    .unwrap()
                    .len() as usize
            })
            .sum();
        let shell = fs::read_to_string(out_dir.join("dom-shell.mjs")).expect("dom-shell.mjs");
        (wir, total_wir_bytes, shell, manifest)
    };

    let (ui_wir, _ui_total, ui_shell, ui_manifest) = compile_app(
        "ui-controls",
        "examples/ui-controls/app.wodget",
        "examples/ui-controls/policy.json",
        Some("web-uix-1"),
        true,
    );
    let (map_wir, _map_total, map_shell, map_manifest) = compile_app(
        "interactive-map",
        "examples/wasm-actor-prototype/apps/interactive-map/app.wodget",
        "examples/wasm-actor-prototype/apps/interactive-map/policy.json",
        None,
        false,
    );
    let (board_wir, _board_total, board_shell, board_manifest) = compile_app(
        "crm-board",
        "examples/crm-board/app.wodget",
        "examples/crm-board/policy.json",
        None,
        false,
    );
    let (crm_wir, crm_total_wir, crm_shell, crm_manifest) = compile_app(
        "crm",
        "examples/crm/app.wodget",
        "examples/crm/policy.json",
        None,
        false,
    );
    let (pr_wir, _pr_total, pr_shell, pr_manifest) = compile_app(
        "plan-review",
        "examples/plan-review/app.wodget",
        "examples/plan-review/policy.json",
        Some("web-uix-1"),
        true,
    );

    // 1. WIR1 v12 magic, non-empty StringTable, and compact total .wir size on CRM.
    assert_eq!(WIR_VERSION, 7);
    for (name, wir) in [
        ("ui-controls", &ui_wir),
        ("interactive-map", &map_wir),
        ("crm-board", &board_wir),
        ("crm", &crm_wir),
        ("plan-review", &pr_wir),
    ] {
        assert_eq!(&wir[..4], WIR_MAGIC, "{name}: bad WIR1 magic");
        let wir_ver = u32::from_le_bytes(wir[4..8].try_into().unwrap());
        assert_eq!(
            wir_ver,
            wodget::wasm::ir_encode::WIR_STORE_SCHEMA_VERSION,
            "{name}: expected WIR1 v12 slice, got v{wir_ver}"
        );
        let str_offset = if wir_ver >= 8 { 9 } else { 8 };
        let str_count = u32::from_le_bytes(wir[str_offset..str_offset + 4].try_into().unwrap());
        assert!(str_count > 0, "{name}: expected non-empty StringTable");
    }
    // WIR1 v3 baseline for crm was 380,758 B; StringTable interning keeps total per-actor slices well below v3.
    assert!(
        crm_total_wir < 310_000,
        "expected WIR1 StringTable to shrink crm total per-actor .wir well below v3 (380,758 B), got {crm_total_wir} B"
    );

    // 2. Unified actor runtime (`runtime_profile == "core"` for all bundles, including plan-review).
    for (name, m) in [
        ("ui-controls", &ui_manifest),
        ("interactive-map", &map_manifest),
        ("crm-board", &board_manifest),
        ("crm", &crm_manifest),
        ("plan-review", &pr_manifest),
    ] {
        assert_eq!(
            m.runtime_profile, "core",
            "{name}: runtime_profile must be core"
        );
        assert_eq!(
            m.runtime.actor_wasm, "./actor_wasm_runtime.wasm",
            "{name}: must select unified actor_wasm_runtime.wasm"
        );
    }

    // 3. Tree-shaking & lazy-adapter assertions on emitted `dom-shell.mjs`.
    let full_shell = wodget::wasm::dom_shell::emit_all();
    let all_lazy_bytes: usize = wodget::wasm::dom_shell::emit_adapter_modules(
        wodget::wasm::dom_shell::DomShellFeatures::all(),
        true,
    )
    .iter()
    .map(|a| a.source.len())
    .sum();
    assert!(
        ui_shell.len() * 10 < (full_shell.len() + all_lazy_bytes) * 4,
        "ui-controls per-actor dom-shell.mjs ({} B) should be <40% of full shell + lazy adapters ({} B)",
        ui_shell.len(),
        full_shell.len() + all_lazy_bytes
    );
    assert!(
        ui_manifest.runtime.adapters.is_empty(),
        "ui-controls must declare 0 lazy adapters"
    );
    for omitted in [
        "document_reader",
        "actor_doc_call",
        "lab-drag-overlay",
        "history_watch",
        "verifyWasmCapability",
        "runJsCapability",
    ] {
        assert!(
            !ui_shell.contains(omitted),
            "ui-controls dom-shell.mjs must omit `{omitted}`"
        );
    }

    assert!(map_manifest.dom_shell_features.has_canvas);
    assert!(map_manifest.runtime.adapters.contains_key("canvas_points"));
    assert!(
        !map_manifest
            .runtime
            .adapters
            .contains_key("document_editor")
    );
    assert!(!map_manifest.runtime.adapters.contains_key("drag"));
    assert_eq!(
        map_shell,
        wodget::wasm::dom_shell::emit_for(map_manifest.dom_shell_features.without_lazy_adapters()),
        "rich canvas_points app must pay 0 extra bytes in dom-shell.mjs"
    );

    assert!(board_manifest.dom_shell_features.has_drag);
    assert!(board_manifest.runtime.adapters.contains_key("drag"));
    assert!(
        !board_manifest
            .runtime
            .adapters
            .contains_key("document_editor")
    );
    assert!(
        !board_manifest
            .runtime
            .adapters
            .contains_key("canvas_points")
    );
    assert!(!board_shell.contains("lab-drag-overlay"));
    let board_drag = fs::read_to_string(out_base.join("crm-board/adapters/drag.mjs"))
        .expect("crm-board adapters/drag.mjs");
    assert!(board_drag.contains("lab-drag-overlay"));

    assert!(crm_manifest.dom_shell_features.has_history);
    assert!(crm_shell.contains("history_watch"));
    assert!(
        !crm_manifest
            .runtime
            .adapters
            .contains_key("document_editor")
    );
    assert!(!crm_manifest.runtime.adapters.contains_key("canvas_points"));

    assert!(!pr_manifest.dom_shell_features.has_document_editor);
    assert!(!pr_shell.contains("document_reader"));
    assert!(!pr_manifest.runtime.adapters.contains_key("document_editor"));
    assert!(!pr_manifest.runtime.adapters.contains_key("canvas_points"));
    assert!(!pr_shell.contains("lab-drag-overlay"));

    let _ = fs::remove_dir_all(&out_base);
}

#[test]
fn compile_wasm_enforces_flow_contract_and_records_canonical_digest() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let wodget_bin = PathBuf::from(env!("CARGO_BIN_EXE_wodget"));
    let out_base = unique_temp_dir("flow-contract");

    // 1. Violating flow contract MUST fail with FLOW_CONTRACT_VIOLATION and emit no bundle.
    let fail_out = out_base.join("violated");
    let fail_output = ProcessCommand::new(&wodget_bin)
        .current_dir(&repo_root)
        .arg(format!(
            "--flow-contract={}",
            repo_root
                .join("examples/invalid-control-flow.contract.json")
                .display()
        ))
        .arg("compile-wasm")
        .arg(repo_root.join("examples/invalid-control-flow.wodget"))
        .arg(repo_root.join("examples/policy.json"))
        .arg(&fail_out)
        .output()
        .expect("run violating compile-wasm");
    assert!(
        !fail_output.status.success(),
        "violating flow contract must fail"
    );
    let fail_stderr = String::from_utf8_lossy(&fail_output.stderr);
    assert!(
        fail_stderr.contains("FLOW_CONTRACT_VIOLATION"),
        "expected FLOW_CONTRACT_VIOLATION in stderr, got:\n{fail_stderr}"
    );
    assert!(
        !fail_out.join("app.wir").exists(),
        "failed compilation must not emit app.wir"
    );

    // 2. Passing flow contract (examples/pii-flow) MUST pass and record canonical identity digest!
    let pass_contract_path = repo_root.join("examples/pii-flow/flow.contract.json");
    let pass_contract =
        Contract::from_boundary(Some(&fs::read_to_string(&pass_contract_path).unwrap())).unwrap();
    let pass_out = out_base.join("passed");
    let pass_output = ProcessCommand::new(&wodget_bin)
        .current_dir(&repo_root)
        .arg(format!("--flow-contract={}", pass_contract_path.display()))
        .arg("compile-wasm")
        .arg(repo_root.join("examples/pii-flow/app.wodget"))
        .arg(repo_root.join("examples/pii-flow/policy.json"))
        .arg(&pass_out)
        .output()
        .expect("run passing compile-wasm");
    assert!(
        pass_output.status.success(),
        "passing flow contract failed:\n{}",
        String::from_utf8_lossy(&pass_output.stderr)
    );
    let manifest: WasmManifest =
        serde_json::from_str(&fs::read_to_string(pass_out.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest.flow_contract.status, "checked");
    assert_eq!(manifest.flow_contract.rule_count, 1);
    assert_eq!(
        manifest.flow_contract.contract_identity,
        pass_contract.identity()
    );
    assert!(!pass_out.join("app.js").exists());
    assert!(!pass_out.join("ses.js").exists());

    let _ = fs::remove_dir_all(&out_base);
}

#[test]
fn dual_capability_app_compiles_with_verified_broker_policy_and_distinct_bindings() {
    let policy = WodgetPolicy::from_json(DUAL_CAP_POLICY).expect("parse dual cap policy");
    let bundle = compile_wasm_embed(DUAL_CAP_SOURCE, &policy, Profile::Legacy)
        .expect("compile dual cap app to WASM embed");

    assert!(bundle.index_html.is_none());
    assert!(bundle.app_wir.is_none());
    assert_eq!(
        bundle.manifest.actor_isolation,
        Some(wodget::wasm::ActorIsolationMode::PerActor)
    );
    let slice0 = bundle
        .binary_files
        .get("actor-0.wir")
        .expect("per-actor slice actor-0.wir");
    assert_eq!(&slice0[..4], WIR_MAGIC);
    assert_eq!(
        u32::from_le_bytes(slice0[4..8].try_into().unwrap()),
        wodget::wasm::ir_encode::WIR_STORE_SCHEMA_VERSION
    );
    assert_eq!(
        bundle
            .manifest
            .op_to_binding
            .get("list_items")
            .map(String::as_str),
        Some("catalog_wasm")
    );
    assert_eq!(
        bundle
            .manifest
            .op_to_binding
            .get("add_item")
            .map(String::as_str),
        Some("mutator_js")
    );
    assert_eq!(bundle.broker_plans.len(), 2);

    // Verify broker allows declared route and rejects unauthorized path & replay.
    let ag0 = &bundle.manifest.actor_grants[0];
    let grant0 = bundle.broker_policy.declared[ag0.declared_slot];
    let plan0 = &bundle.broker_plans[grant0.plan];
    let make_ok_req = || Request {
        origin: plan0.origin,
        method: plan0.method,
        credentials: plan0.credentials,
        fields: plan0
            .fields
            .iter()
            .map(|r| Field {
                name: r.name,
                channel: r.channel,
                value: r.fixed.clone().unwrap_or_else(|| b"ok".to_vec()),
            })
            .collect(),
        has_body: true,
        body: b"{}".to_vec(),
    };
    let bad_req = Request {
        origin: plan0.origin,
        method: 0,
        credentials: 0,
        fields: vec![
            Field {
                name: 0,
                channel: 0,
                value: b"admin".to_vec(),
            },
            Field {
                name: 1,
                channel: 0,
                value: b"secret".to_vec(),
            },
        ],
        has_body: false,
        body: vec![],
    };
    let actor = Owner::Actor {
        actor: grant0.actor,
        instance: 1,
        generation: 0,
    };
    let adapter0 = Owner::Adapter {
        grant: grant0,
        instance: 1,
        generation: 0,
        invocation: 0,
    };
    let adapter1 = Owner::Adapter {
        grant: grant0,
        instance: 1,
        generation: 0,
        invocation: 1,
    };
    let frames = vec![
        Frame {
            caller: actor,
            command: Command::Enter,
        },
        Frame {
            caller: actor,
            command: Command::Call {
                api: 0,
                grant: grant0,
                declared_slot: ag0.declared_slot,
                approved_slot: ag0.approved_slot,
                arguments: vec![Atom::Data],
            },
        },
        Frame {
            caller: adapter0,
            command: Command::Issue {
                handle: 1,
                invocation: 0,
                declared_slot: ag0.declared_slot,
                approved_slot: ag0.approved_slot,
                request: make_ok_req(),
            },
        },
        // One-shot replay must be Denied.
        Frame {
            caller: adapter0,
            command: Command::Issue {
                handle: 1,
                invocation: 0,
                declared_slot: ag0.declared_slot,
                approved_slot: ag0.approved_slot,
                request: make_ok_req(),
            },
        },
        Frame {
            caller: adapter0,
            command: Command::Return {
                invocation: 0,
                value: vec![Atom::Data],
            },
        },
        Frame {
            caller: actor,
            command: Command::Call {
                api: 0,
                grant: grant0,
                declared_slot: ag0.declared_slot,
                approved_slot: ag0.approved_slot,
                arguments: vec![Atom::Data],
            },
        },
        Frame {
            caller: adapter1,
            command: Command::Issue {
                handle: 2,
                invocation: 1,
                declared_slot: ag0.declared_slot,
                approved_slot: ag0.approved_slot,
                request: bad_req,
            },
        },
    ];
    let report = execute(
        &bundle.broker_policy,
        &bundle.broker_plans,
        1,
        0,
        &frames,
        100_000,
    );
    assert!(report.complete);
    assert!(matches!(
        report.observations[2],
        Observation::Dispatch { .. }
    ));
    assert_eq!(report.observations[3], Observation::Denied);
    assert_eq!(report.observations[6], Observation::Denied);
}

// ============================================================================
// REMEDIATION REGRESSION TESTS (FINDINGS #1, #2, #3, #4, #5, #6, #8, #10)
// ============================================================================

#[test]
fn finding_1_canonical_request_binds_header_names_and_enforces_redirect_error() {
    let policy = WodgetPolicy::from_json(DUAL_CAP_POLICY).expect("parse policy");
    let bundle = compile_wasm(
        DUAL_CAP_SOURCE,
        &policy,
        Profile::Legacy,
        &unminified_options(),
    )
    .expect("compile wasm");

    // 1. Header rules must emit TWO consecutive channel=2 fields: lowercase header name THEN value.
    let ag0 = &bundle.manifest.actor_grants[0];
    let grant0 = bundle.broker_policy.declared[ag0.declared_slot];
    let plan0 = &bundle.broker_plans[grant0.plan];
    let header_rules: Vec<_> = plan0.fields.iter().filter(|f| f.channel == 2).collect();
    assert_eq!(
        header_rules.len(),
        2,
        "expected 2 consecutive CHANNEL_HEADER rules (name + value), got {}",
        header_rules.len()
    );
    assert_eq!(
        header_rules[0].fixed.as_deref(),
        Some(b"content-type".as_slice())
    );
    assert_eq!(header_rules[0].max_bytes, "content-type".len());
    assert_eq!(
        header_rules[1].fixed.as_deref(),
        Some(b"application/json".as_slice())
    );
    assert_eq!(header_rules[1].name, header_rules[0].name + 1);

    // 2. Broker rejects a spoofed header name (`x-evil: application/json`) even with valid value!
    let make_req_with_header = |hdr_name: &[u8], hdr_val: &[u8]| {
        let mut fields: Vec<Field> = plan0
            .fields
            .iter()
            .map(|r| Field {
                name: r.name,
                channel: r.channel,
                value: r.fixed.clone().unwrap_or_else(|| b"ok".to_vec()),
            })
            .collect();
        let first_hdr = fields.iter().position(|f| f.channel == 2).unwrap();
        fields[first_hdr].value = hdr_name.to_vec();
        fields[first_hdr + 1].value = hdr_val.to_vec();
        Request {
            origin: plan0.origin,
            method: plan0.method,
            credentials: plan0.credentials,
            fields,
            has_body: true,
            body: b"{}".to_vec(),
        }
    };
    let actor = Owner::Actor {
        actor: grant0.actor,
        instance: 1,
        generation: 0,
    };
    let adapter0 = Owner::Adapter {
        grant: grant0,
        instance: 1,
        generation: 0,
        invocation: 0,
    };
    let adapter1 = Owner::Adapter {
        grant: grant0,
        instance: 1,
        generation: 0,
        invocation: 1,
    };
    let frames = vec![
        Frame {
            caller: actor,
            command: Command::Enter,
        },
        Frame {
            caller: actor,
            command: Command::Call {
                api: 0,
                grant: grant0,
                declared_slot: ag0.declared_slot,
                approved_slot: ag0.approved_slot,
                arguments: vec![Atom::Data],
            },
        },
        // Spoofed header name must be Denied.
        Frame {
            caller: adapter0,
            command: Command::Issue {
                handle: 1,
                invocation: 0,
                declared_slot: ag0.declared_slot,
                approved_slot: ag0.approved_slot,
                request: make_req_with_header(b"x-evil", b"application/json"),
            },
        },
        Frame {
            caller: Owner::Host,
            command: Command::Cancel { invocation: 0 },
        },
        Frame {
            caller: actor,
            command: Command::Call {
                api: 0,
                grant: grant0,
                declared_slot: ag0.declared_slot,
                approved_slot: ag0.approved_slot,
                arguments: vec![Atom::Data],
            },
        },
        // Exact bound header name + value must Dispatch.
        Frame {
            caller: adapter1,
            command: Command::Issue {
                handle: 2,
                invocation: 1,
                declared_slot: ag0.declared_slot,
                approved_slot: ag0.approved_slot,
                request: make_req_with_header(b"content-type", b"application/json"),
            },
        },
    ];
    let report = execute(
        &bundle.broker_policy,
        &bundle.broker_plans,
        1,
        0,
        &frames,
        100_000,
    );
    assert!(report.complete);
    assert_eq!(
        report.observations[2],
        Observation::Denied,
        "spoofed header name must be rejected by broker"
    );
    assert!(matches!(
        report.observations[5],
        Observation::Dispatch { .. }
    ));

    // 3. Emitted dom-shell.mjs derives method strictly from numeric `METHOD_NAMES[...]`
    //    (NEVER `capReq.method_name`), sets `redirect: 'error'` on EVERY fetch call,
    //    and encodes two channel=2 fields per header.
    let shell_code = strip_js_comments(&bundle.dom_shell_mjs);
    assert!(
        !shell_code.contains("method_name"),
        "dom-shell.mjs must never read unchecked capReq.method_name"
    );
    assert!(
        shell_code.contains("buildCanonicalCapRequest("),
        "dom-shell.mjs must build one canonical request for WASM caps"
    );
    assert!(
        shell_code.contains("buildCanonicalFetchRequest("),
        "dom-shell.mjs must build one canonical request for JS/direct fetch"
    );
    assert!(
        shell_code.matches("redirect: 'error'").count() >= 5,
        "every fetch/fetcher path in dom-shell.mjs must specify redirect: 'error'"
    );
}

#[test]
fn finding_2_two_actor_grants_preserve_actor_identity_and_separate_declared_from_approved() {
    let source = r#"
app "Two Actor Policy Isolation" {
  layout main;
  record Key { id: text; }
  record Doc { id: text; title: text; }
  record SaveReq { id: text; title: text; }
  record SaveOk { ok: bool; }

  capability read_doc query(Key) -> Doc;
  capability write_doc mutation(SaveReq) -> SaveOk;

  actor reader {
    uses read_doc;
    resource doc: Doc = read_doc(Key { id: "d1" });
    view {
      <section><h1>{value_or(doc.data, Doc { id: "", title: "Loading" }).title}</h1></section>
    }
  }

  actor editor {
    uses read_doc, write_doc;
    state title: text = "Updated";
    action save() {
      let _r = await write_doc(SaveReq { id: "d1", title: title });
    }
    view {
      <section><button on:click={save()}>Save</button></section>
    }
  }
}
"#;
    // Notice: operator policy ALSO approves `write_doc` on `reader` in one test case
    // (extra unused approval) to prove `approved` is derived independently of `declared`!
    let strict_policy = WodgetPolicy::from_json(
        r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {
    "Key": { "id": "text" },
    "Doc": { "id": "text", "title": "text" },
    "SaveReq": { "id": "text", "title": "text" },
    "SaveOk": { "ok": "bool" }
  },
  "providers": {
    "docs_read": { "transport": "json", "path": "/api/docs/read" },
    "docs_write": { "transport": "json", "path": "/api/docs/write" }
  },
  "operations": {
    "read_doc": { "kind": "query", "input": { "record": "Key" }, "output": { "record": "Doc" }, "binding": "docs_read" },
    "write_doc": { "kind": "mutation", "input": { "record": "SaveReq" }, "output": { "record": "SaveOk" }, "binding": "docs_write" }
  },
  "actors": {
    "reader": { "reads": [], "uses": ["read_doc"] },
    "editor": { "reads": [], "uses": ["read_doc", "write_doc"] }
  }
}"#,
    )
    .expect("parse strict two-actor policy");

    let bundle = compile_wasm(
        source,
        &strict_policy,
        Profile::Legacy,
        &unminified_options(),
    )
    .expect("compile two-actor app");

    assert_eq!(bundle.manifest.actor_count, 2);
    // reader is actor 1 (`actor_idx=0 + 1`), editor is actor 2 (`actor_idx=1 + 1`).
    let reader_grants: Vec<_> = bundle
        .manifest
        .actor_grants
        .iter()
        .filter(|g| g.actor_name == "reader")
        .collect();
    let editor_grants: Vec<_> = bundle
        .manifest
        .actor_grants
        .iter()
        .filter(|g| g.actor_name == "editor")
        .collect();
    assert_eq!(reader_grants.len(), 1);
    assert_eq!(reader_grants[0].actor, 1);
    assert_eq!(reader_grants[0].operation, "read_doc");
    assert_eq!(editor_grants.len(), 2);
    assert!(editor_grants.iter().all(|g| g.actor == 2));
    assert!(editor_grants.iter().any(|g| g.operation == "read_doc"));
    assert!(editor_grants.iter().any(|g| g.operation == "write_doc"));

    let editor_write = editor_grants
        .iter()
        .find(|g| g.operation == "write_doc")
        .unwrap();
    let editor_write_grant = bundle.broker_policy.declared[editor_write.declared_slot];
    let reader_read_grant = bundle.broker_policy.declared[reader_grants[0].declared_slot];

    // Verify broker rejects cross-actor calls: actor 1 (reader) CANNOT invoke editor's write_doc!
    let reader_owner = Owner::Actor {
        actor: 1,
        instance: 1,
        generation: 0,
    };
    let editor_owner = Owner::Actor {
        actor: 2,
        instance: 1,
        generation: 0,
    };
    let forged_reader_write = fetch_boundary_checked::effect_plan::Grant {
        actor: 1,
        ..editor_write_grant
    };
    let frames = vec![
        Frame {
            caller: reader_owner,
            command: Command::Enter,
        },
        Frame {
            caller: editor_owner,
            command: Command::Enter,
        },
        // 2: reader calling its own read_doc -> Opened!
        Frame {
            caller: reader_owner,
            command: Command::Call {
                api: 0,
                grant: reader_read_grant,
                declared_slot: reader_grants[0].declared_slot,
                approved_slot: reader_grants[0].approved_slot,
                arguments: vec![Atom::Data],
            },
        },
        // 3: reader attempting to use editor's write_doc grant -> Denied!
        Frame {
            caller: reader_owner,
            command: Command::Call {
                api: 0,
                grant: editor_write_grant,
                declared_slot: editor_write.declared_slot,
                approved_slot: editor_write.approved_slot,
                arguments: vec![Atom::Data],
            },
        },
        // 4: reader attempting a forged write_doc grant with actor=1 -> Denied!
        Frame {
            caller: reader_owner,
            command: Command::Call {
                api: 0,
                grant: forged_reader_write,
                declared_slot: editor_write.declared_slot,
                approved_slot: editor_write.approved_slot,
                arguments: vec![Atom::Data],
            },
        },
        // 5: editor calling write_doc with its own api slot -> Opened!
        Frame {
            caller: editor_owner,
            command: Command::Call {
                api: 1,
                grant: editor_write_grant,
                declared_slot: editor_write.declared_slot,
                approved_slot: editor_write.approved_slot,
                arguments: vec![Atom::Data],
            },
        },
    ];
    let report = execute(
        &bundle.broker_policy,
        &bundle.broker_plans,
        1,
        0,
        &frames,
        100_000,
    );
    assert!(report.complete);
    assert!(matches!(report.observations[2], Observation::Opened { .. }));
    assert_eq!(
        report.observations[3],
        Observation::Denied,
        "reader actor must be denied editor's grant"
    );
    assert_eq!(
        report.observations[4],
        Observation::Denied,
        "reader actor must be denied forged actor=1 write grant"
    );
    assert!(matches!(report.observations[5], Observation::Opened { .. }));

    // Now test that `approved` is derived independently from operator policy (not copied from `declared`):
    let wider_policy = WodgetPolicy::from_json(
        r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {
    "Key": { "id": "text" },
    "Doc": { "id": "text", "title": "text" },
    "SaveReq": { "id": "text", "title": "text" },
    "SaveOk": { "ok": "bool" }
  },
  "providers": {
    "docs_read": { "transport": "json", "path": "/api/docs/read" },
    "docs_write": { "transport": "json", "path": "/api/docs/write" }
  },
  "operations": {
    "read_doc": { "kind": "query", "input": { "record": "Key" }, "output": { "record": "Doc" }, "binding": "docs_read" },
    "write_doc": { "kind": "mutation", "input": { "record": "SaveReq" }, "output": { "record": "SaveOk" }, "binding": "docs_write" }
  },
  "actors": {
    "reader": { "reads": [], "uses": ["read_doc", "write_doc"] },
    "editor": { "reads": [], "uses": ["read_doc", "write_doc"] }
  }
}"#,
    )
    .expect("parse wider policy");
    let wider_bundle = compile_wasm(
        source,
        &wider_policy,
        Profile::Legacy,
        &unminified_options(),
    )
    .expect("compile with wider operator policy");
    assert_eq!(wider_bundle.broker_policy.declared.len(), 3);
    assert_eq!(
        wider_bundle.broker_policy.approved.len(),
        4,
        "approved must be derived independently from operator Policy, not blindly copied from declared"
    );
    assert_eq!(wider_bundle.manifest.broker_declared.len(), 3);
    assert_eq!(wider_bundle.manifest.broker_approved.len(), 4);

    // Verify dom-shell.mjs passes actual `(ef.actor ?? 0) + 1` to brokerOpenCall.
    let shell_code = strip_js_comments(&bundle.dom_shell_mjs);
    assert!(shell_code.contains("const actorId = (ef.actor ?? 0) + 1;"));
    assert!(shell_code.contains("brokerOpenCall(actorId,"));
}

#[test]
fn finding_3_wire_get_empty_body_and_full_wire_plan_lowering() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let p4_source = fs::read_to_string(repo_root.join("examples/p4-company.wodget")).unwrap();
    let p4_policy = WodgetPolicy::from_json(
        &fs::read_to_string(repo_root.join("examples/p4-company-policy.json")).unwrap(),
    )
    .unwrap();
    let bundle = compile_wasm(
        &p4_source,
        &p4_policy,
        Profile::Legacy,
        &unminified_options(),
    )
    .expect("compile p4-company with Wire GET + Wire PATCH");

    // 1. Inspect lowered Wire GET (`read_company`: GET /api/companies/{id})
    let read_slot = bundle.manifest.op_to_slot["read_company"];
    let read_route = &bundle.manifest.routes[read_slot];
    assert_eq!(read_route.method, "GET");
    assert_eq!(read_route.method_code, 0);
    assert_eq!(read_route.path, "/api/companies/{id}");
    assert!(
        !read_route.plan.fields.iter().any(|f| f.channel == 2),
        "Wire GET must NOT require content-type header rule"
    );
    assert_eq!(read_route.plan.fields.len(), 3);
    assert_eq!(read_route.plan.fields[0].fixed.as_deref(), Some("api"));
    assert_eq!(
        read_route.plan.fields[1].fixed.as_deref(),
        Some("companies")
    );
    assert_eq!(read_route.plan.fields[2].fixed, None);
    let read_wire = read_route
        .wire_plan
        .as_ref()
        .expect("lowered Wire GET plan");
    assert_eq!(read_wire.schema_version, 1);
    assert_eq!(read_wire.path_template, "/api/companies/{id}");
    assert_eq!(read_wire.parameters.len(), 1);
    assert_eq!(read_wire.parameters[0].location, "path");
    assert_eq!(read_wire.parameters[0].field, "id");
    assert_eq!(read_wire.parameters[0].name, "id");
    assert!(read_wire.body.is_none());

    // Broker must REJECT a GET with `has_body: true` (the old `enc.encode('{}')` bug)
    // and REJECT path traversal `..`, while ACCEPTING empty-body GET with valid UUID!
    let read_ag = bundle
        .manifest
        .actor_grants
        .iter()
        .find(|g| g.operation == "read_company")
        .unwrap();
    let read_grant = bundle.broker_policy.declared[read_ag.declared_slot];
    let actor = Owner::Actor {
        actor: read_grant.actor,
        instance: 1,
        generation: 0,
    };
    let make_get_req = |id_seg: &[u8], has_body: bool, body: Vec<u8>| Request {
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
                value: b"companies".to_vec(),
            },
            Field {
                name: 2,
                channel: 0,
                value: id_seg.to_vec(),
            },
        ],
        has_body,
        body,
    };
    let frames = vec![
        Frame {
            caller: actor,
            command: Command::Enter,
        },
        Frame {
            caller: actor,
            command: Command::Call {
                api: 0,
                grant: read_grant,
                declared_slot: read_ag.declared_slot,
                approved_slot: read_ag.approved_slot,
                arguments: vec![Atom::Data],
            },
        },
        // 2: GET with body `{}` must be Denied!
        Frame {
            caller: Owner::Adapter {
                grant: read_grant,
                instance: 1,
                generation: 0,
                invocation: 0,
            },
            command: Command::Issue {
                handle: 1,
                invocation: 0,
                declared_slot: read_ag.declared_slot,
                approved_slot: read_ag.approved_slot,
                request: make_get_req(
                    b"00000000-0000-4000-8000-000000000001",
                    true,
                    b"{}".to_vec(),
                ),
            },
        },
        Frame {
            caller: Owner::Host,
            command: Command::Cancel { invocation: 0 },
        },
        Frame {
            caller: actor,
            command: Command::Call {
                api: 0,
                grant: read_grant,
                declared_slot: read_ag.declared_slot,
                approved_slot: read_ag.approved_slot,
                arguments: vec![Atom::Data],
            },
        },
        // 5: GET with path traversal `..` must be Denied!
        Frame {
            caller: Owner::Adapter {
                grant: read_grant,
                instance: 1,
                generation: 0,
                invocation: 1,
            },
            command: Command::Issue {
                handle: 2,
                invocation: 1,
                declared_slot: read_ag.declared_slot,
                approved_slot: read_ag.approved_slot,
                request: make_get_req(b"..", false, vec![]),
            },
        },
        Frame {
            caller: Owner::Host,
            command: Command::Cancel { invocation: 1 },
        },
        Frame {
            caller: actor,
            command: Command::Call {
                api: 0,
                grant: read_grant,
                declared_slot: read_ag.declared_slot,
                approved_slot: read_ag.approved_slot,
                arguments: vec![Atom::Data],
            },
        },
        // 8: GET with empty body and valid UUID segment must Dispatch!
        Frame {
            caller: Owner::Adapter {
                grant: read_grant,
                instance: 1,
                generation: 0,
                invocation: 2,
            },
            command: Command::Issue {
                handle: 3,
                invocation: 2,
                declared_slot: read_ag.declared_slot,
                approved_slot: read_ag.approved_slot,
                request: make_get_req(b"00000000-0000-4000-8000-000000000001", false, vec![]),
            },
        },
    ];
    let report = execute(
        &bundle.broker_policy,
        &bundle.broker_plans,
        1,
        0,
        &frames,
        100_000,
    );
    assert!(report.complete);
    assert_eq!(report.observations[2], Observation::Denied);
    assert_eq!(report.observations[5], Observation::Denied);
    assert!(matches!(
        report.observations[8],
        Observation::Dispatch { .. }
    ));

    // 2. Inspect lowered Wire PATCH (`update_company`: PATCH /api/companies/{id} with body: "changes")
    let patch_slot = bundle.manifest.op_to_slot["update_company"];
    let patch_route = &bundle.manifest.routes[patch_slot];
    assert_eq!(patch_route.method, "PATCH");
    assert_eq!(patch_route.method_code, 3);
    let patch_wire = patch_route
        .wire_plan
        .as_ref()
        .expect("lowered Wire PATCH plan");
    assert_eq!(patch_wire.schema_version, 2);
    let body_plan = patch_wire.body.as_ref().expect("PATCH body plan");
    assert_eq!(body_plan.field.as_deref(), Some("changes"));
    assert!(body_plan.nonempty);
    assert_eq!(patch_wire.responses.len(), 4);
    assert!(
        patch_wire
            .responses
            .iter()
            .any(|r| r.status == 200 && r.variant == "Saved" && r.effect == "applied")
    );
    assert!(
        patch_wire
            .responses
            .iter()
            .any(|r| r.status == 404 && r.variant == "Missing" && r.effect == "not_applied")
    );

    // 3. Also test Wire GET with query parameter lowering.
    let wire_query_src = r#"
app "Wire Query Param" {
  layout main;
  record SearchReq { id: text; filter: option<text>; }
  record SearchResp { name: text; }
  capability search query(SearchReq) -> SearchResp;
  actor main {
    uses search;
    resource res: SearchResp = search(SearchReq { id: "a1", filter: "ok" });
    view { <p>{value_or(res.data, SearchResp { name: "" }).name}</p> }
  }
}
"#;
    let wire_query_pol = WodgetPolicy::from_json(
        r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {
    "SearchReq": { "id": "text", "filter": { "option": "text" } },
    "SearchResp": { "name": "text" }
  },
  "providers": {
    "search": {
      "transport": "wire",
      "path": "/api/items/{id}",
      "configuration": {
        "schema_version": 1,
        "operation_id": "items.search",
        "method": "GET",
        "parameters": [
          { "field": "id", "location": "path", "name": "id" },
          { "field": "filter", "location": "query", "name": "q" }
        ],
        "request_bytes": 4096,
        "response_bytes": 4096
      }
    }
  },
  "operations": {
    "search": { "kind": "query", "input": { "record": "SearchReq" }, "output": { "record": "SearchResp" }, "binding": "search" }
  },
  "actors": { "main": { "reads": [], "uses": ["search"] } }
}"#,
    )
    .unwrap();
    let q_bundle = compile_wasm(
        wire_query_src,
        &wire_query_pol,
        Profile::Legacy,
        &unminified_options(),
    )
    .expect("compile wire query param");
    let q_route = &q_bundle.manifest.routes[0];
    let q_fields: Vec<_> = q_route
        .plan
        .fields
        .iter()
        .filter(|f| f.channel == 1)
        .collect();
    assert_eq!(
        q_fields.len(),
        2,
        "query parameter must emit 2 consecutive CHANNEL_QUERY fields (name + value)"
    );
    assert_eq!(q_fields[0].fixed.as_deref(), Some("q"));
    assert_eq!(q_fields[0].max_bytes, 1);
    assert_eq!(q_fields[1].fixed, None);
    assert_eq!(q_fields[1].name, q_fields[0].name + 1);
    let q_wire = q_route.wire_plan.as_ref().unwrap();
    assert!(
        q_wire
            .parameters
            .iter()
            .any(|p| p.location == "query" && p.field == "filter" && p.name == "q")
    );

    // 4. Verify dom-shell.mjs delegates Wire lowering to fetch-broker-wasm without sending `{}` on GET.
    let shell_code = strip_js_comments(&bundle.dom_shell_mjs);
    assert!(shell_code.contains("buildDirectCanonicalRequest("));
    assert!(shell_code.contains("broker_lower_transport_request"));
    assert!(shell_code.contains("wirePlan.body.field"));
    assert!(shell_code.contains("new Uint8Array(0)"));
}

#[test]
fn finding_4_and_8_dispatched_mutation_unknown_outcome_and_unhandled_rejection_guards() {
    let policy = WodgetPolicy::from_json(DUAL_CAP_POLICY).expect("parse policy");
    let bundle = compile_wasm(
        DUAL_CAP_SOURCE,
        &policy,
        Profile::Legacy,
        &unminified_options(),
    )
    .expect("compile wasm");
    let shell_code = strip_js_comments(&bundle.dom_shell_mjs);

    // Finding #4: dispatched mutation failures without refusal evidence deliver `unknown_completion`.
    assert!(
        shell_code.contains("'unknown_completion'"),
        "dom-shell.mjs must deliver 'unknown_completion' for dispatched mutations without refusal evidence"
    );
    assert!(
        shell_code.contains("let dispatched = false;"),
        "dom-shell.mjs must track dispatched evidence before baseFetch"
    );
    assert!(
        shell_code.contains("dispatched = true;"),
        "dom-shell.mjs must mark dispatched right before baseFetch"
    );
    assert!(
        shell_code.contains("httpRefusalCode("),
        "dom-shell.mjs must distinguish HTTP refusal statuses from unknown completion"
    );

    // Finding #8: applyFrame attaches .catch(...) to every async effect dispatch.
    assert!(
        shell_code.contains("Promise.resolve(runEffect(ef, triggerEvent)).catch("),
        "applyFrame must attach .catch(...) to every async runEffect dispatch"
    );
}

#[test]
fn finding_5_provider_neutral_confined_wasm_end_to_end_and_authoritative_manifest_pins() {
    let source = r#"
app "Neutral Confined WASM" {
  layout main;
  record Note { id: text; body: text; }
  record SaveInput { body: text; }
  capability list_notes query(text) -> list<Note>;
  capability save_note mutation(SaveInput) -> Note;
  actor notes {
    uses list_notes, save_note;
    state draft: text = "";
    resource all_notes: list<Note> = list_notes("");
    action save() {
      let _n = await save_note(SaveInput { body: draft });
    }
    view {
      <section>
        <input bind:value={draft}>
        <button on:click={save()}>Save</button>
      </section>
    }
  }
}
"#;
    let origin = "http://127.0.0.1:43210";
    let invocation_plan = json!({"schema_version":1,"family":"invocation","audience":"current_invocation","destination":"host:invocation"});
    let invocation_digest = sha256_hex(&serde_json::to_vec(&invocation_plan).unwrap());

    let mut checked_plans = BTreeMap::new();
    let mut plan_json_strings = Vec::new();
    let mut operations = serde_json::Map::new();
    let mut exports = serde_json::Map::new();
    let mut operator_exports = serde_json::Map::new();
    let mut policy_operations = serde_json::Map::new();
    let mut policy_providers = serde_json::Map::new();
    let mut uses = serde_json::Map::new();

    for (name, kind, method, input, output, lang_in, lang_out, query_map, header_map) in [
        (
            "list_notes",
            "query",
            "GET",
            json!({"kind":"text"}),
            json!({"kind":"list","item":{"kind":"named","name":"Note"}}),
            json!("text"),
            json!({"list":{"record":"Note"}}),
            json!({"prefix": 128}),
            json!({}),
        ),
        (
            "save_note",
            "mutation",
            "POST",
            json!({"kind":"named","name":"SaveInput"}),
            json!({"kind":"named","name":"Note"}),
            json!({"record":"SaveInput"}),
            json!({"record":"Note"}),
            json!({}),
            json!({"content-type": {"kind":"fixed","value":"application/json"}}),
        ),
    ] {
        let transport_json = json!({
            "schema_version": 1,
            "family": "transport",
            "audience": "notes-api",
            "destination": origin,
            "transport": {
                "origin": origin,
                "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"notes"}],
                "query": query_map,
                "method": method,
                "headers": header_map,
                "credential_headers": {},
                "credentials": "omit",
                "request_bytes": 65536,
                "response_bytes": 65536,
                "deadline_ms": 10000,
                "evaluator": {
                    "schema_version": 1,
                    "rules": [
                        {"status":200,"body_sha256":null,"headers":{},"verdict":"applied","completion":{"tag":"ok","variant":null}}
                    ]
                }
            }
        });
        let transport_json_str = transport_json.to_string();
        let checked_plan = neutral_plans::parse(&transport_json_str).unwrap();
        let plan_digest = checked_plan.digest().to_owned();
        plan_json_strings.push((name, transport_json_str));
        checked_plans.insert(plan_digest.clone(), checked_plan);

        let ports = vec![
            json!({"id":"pn.identity","direction":"ingress","family":"identity","schema":{"kind":"text"}}),
            json!({"id":"pn.completion","direction":"ingress","family":"completion","schema":{"kind":"bool"}}),
            json!({"id":"request","direction":"egress","family":"transport","schema":{"kind":"text"}}),
            json!({"id":"response","direction":"ingress","family":"transport","schema":{"kind":"text"}}),
        ];
        let grants = json!({
            "pn.identity": {"direction":"ingress","family":"identity","audience":"current_invocation","destination":"host:invocation","plan_digest":&invocation_digest},
            "pn.completion": {"direction":"ingress","family":"completion","audience":"current_invocation","destination":"host:invocation","plan_digest":&invocation_digest},
            "request": {"direction":"egress","family":"transport","audience":"notes-api","destination":origin,"plan_digest":&plan_digest},
            "response": {"direction":"ingress","family":"transport","audience":"notes-api","destination":origin,"plan_digest":&plan_digest}
        });
        operations.insert(
            name.into(),
            json!({"kind":kind,"input":input,"output":output,"ports":ports,"limits":NeutralLimits::default(),"errors":"host_failure1","retry":"no_automatic_retry"}),
        );
        exports.insert(
            name.into(),
            json!({"contract_digest":"","operation":name,"ports":grants}),
        );
        operator_exports.insert(
            name.into(),
            json!({"contract_digest":"","operation":name,"kind":kind,"limits":NeutralLimits::default(),"ports":grants}),
        );
        policy_operations.insert(
            name.into(),
            json!({"kind":kind,"input":lang_in,"output":lang_out,"binding":name}),
        );
        policy_providers.insert(
            name.into(),
            json!({"transport":"neutral","configuration":{"binding":"notes.wasm_cap","export":name}}),
        );
        uses.insert(
            name.into(),
            json!({"binding":"notes.wasm_cap","export":name}),
        );
    }

    let raw_contract: NeutralContract = serde_json::from_value(json!({
        "schema_version": 1,
        "abi": "pn2",
        "codec": "pn_value1",
        "schemas": {
            "Note": {"kind":"record","fields":{"id":{"kind":"text"},"body":{"kind":"text"}}},
            "SaveInput": {"kind":"record","fields":{"body":{"kind":"text"}}}
        },
        "operations": operations
    }))
    .unwrap();
    let checked_contract = neutral_contract::validate(raw_contract.clone()).unwrap();
    let contract_digest = checked_contract.digest();
    for exp in exports.values_mut().chain(operator_exports.values_mut()) {
        exp["contract_digest"] = contract_digest.clone().into();
    }

    let wasm_digest = sha256_hex(b"\0asm\x01\0\0\0synthetic-confined-wasm-cap");
    let allowed_imports = vec![
        "wasi_snapshot_preview1.fd_write".to_owned(),
        "wasi_snapshot_preview1.proc_exit".to_owned(),
    ];
    let manifest: NeutralManifest = serde_json::from_value(json!({
        "schema_version": 1,
        "id": "notes.wasm_cap",
        "abi": "pn2",
        "codec": "pn_value1",
        "delivery": Delivery::Runtime,
        "trust": Trust::ConfinedWasm,
        "instance_scope": "invocation",
        "implementation_digest": &wasm_digest,
        "source_digest": &wasm_digest,
        "allowed_imports": &allowed_imports,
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
        bindings: BTreeMap::from([("notes.wasm_cap".into(), manifest)]),
    };
    let inputs = NeutralInputs::validate(package).expect("validate neutral package");
    let approval: boundary::Policy = serde_json::from_value(json!({
        "schema_version": 2,
        "bindings": {
            "notes.wasm_cap": {
                "digest": checked_binding.digest(),
                "delivery": Delivery::Runtime,
                "trust": Trust::ConfinedWasm,
                "exports": operator_exports
            }
        },
        "actors": { "notes": uses }
    }))
    .unwrap();
    let policy = WodgetPolicy::from_value(json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "records": {
            "Note": {"id":"text","body":"text"},
            "SaveInput": {"body":"text"}
        },
        "actors": { "notes": { "reads": [], "uses": ["list_notes", "save_note"] } },
        "operations": policy_operations,
        "providers": policy_providers
    }))
    .unwrap();

    let options = WasmEmitOptions {
        neutral_plans: checked_plans,
        ..unminified_options()
    };
    let bundle = compile_wasm_neutral(
        source,
        &policy,
        Profile::Legacy,
        &inputs,
        &approval,
        &options,
    )
    .expect("compile admitted Transport::Neutral ConfinedWasm app");

    // 1. Fetch profile must match the checked `build_wasm_report` builder (either
    //    ApplicableConditional when pins are current, or Incomplete with only
    //    SourceInventory when source pins are stale; never Ineligible).
    let expected_report = {
        let prog = wodget::parser::parse(source).expect("parse source");
        let pc = neutral_admission::check(&prog, &policy, Profile::Legacy, &inputs, &approval)
            .expect("neutral admission");
        let empty_artifacts = wodget::artifacts::Artifacts {
            limits: wodget::limits::CompilerLimits::default(),
            files: BTreeMap::new(),
            binary_files: BTreeMap::new(),
            warnings: Vec::new(),
        };
        build_wasm_report(
            &pc,
            FetchProfileExecution::WasmStandalone,
            &empty_artifacts,
            None,
        )
        .expect("build_wasm_report")
    };
    assert_eq!(bundle.manifest.fetch_profile.status, expected_report.status);
    assert_eq!(
        bundle.manifest.fetch_profile.reasons,
        expected_report.reasons
    );
    assert!(matches!(
        bundle.manifest.fetch_profile.status,
        FetchProfileStatus::ApplicableConditional | FetchProfileStatus::Incomplete
    ));
    assert!(bundle.manifest.approval_digest.is_some());

    // 2. Transport::Neutral routes MUST exist in broker manifest (never "no broker route").
    assert_eq!(bundle.manifest.routes.len(), 2);
    assert_eq!(bundle.broker_plans.len(), 2);
    assert_eq!(bundle.manifest.actor_grants.len(), 2);
    let list_slot = bundle.manifest.op_to_slot["list_notes"];
    let save_slot = bundle.manifest.op_to_slot["save_note"];
    assert_eq!(bundle.manifest.routes[list_slot].method, "GET");
    assert_eq!(bundle.manifest.routes[list_slot].path, "/api/notes");
    assert_eq!(
        bundle.manifest.routes[list_slot].transport.as_deref(),
        Some("neutral")
    );
    assert_eq!(
        bundle.manifest.routes[list_slot].destination.as_deref(),
        Some(origin)
    );
    assert_eq!(
        bundle.manifest.routes[list_slot].origin.as_deref(),
        Some(origin)
    );
    let approved_origin_id = bundle
        .manifest
        .origins
        .get(origin)
        .copied()
        .expect("approved third-party origin in manifest.origins");
    assert!(
        approved_origin_id >= 2,
        "third-party origin must not collapse to ORIGIN_SAME (1)"
    );
    assert_eq!(
        bundle.manifest.routes[list_slot].plan.origin,
        approved_origin_id
    );
    assert!(bundle.manifest.routes[list_slot].plan_digest.is_some());
    let list_q_fields: Vec<_> = bundle.manifest.routes[list_slot]
        .plan
        .fields
        .iter()
        .filter(|f| f.channel == 1)
        .collect();
    assert_eq!(
        list_q_fields.len(),
        2,
        "lowered neutral plan must bind query parameter name + value via 2 CHANNEL_QUERY fields"
    );
    assert_eq!(list_q_fields[0].fixed.as_deref(), Some("prefix"));
    assert_eq!(list_q_fields[0].max_bytes, "prefix".len());
    assert_eq!(list_q_fields[1].fixed, None);
    assert_eq!(list_q_fields[1].max_bytes, 128);
    assert_eq!(bundle.manifest.routes[save_slot].method, "POST");
    assert_eq!(
        bundle.manifest.routes[save_slot].plan.origin,
        approved_origin_id
    );
    assert_eq!(
        bundle.manifest.routes[save_slot]
            .plan
            .fields
            .iter()
            .filter(|f| f.channel == 2)
            .count(),
        2,
        "lowered neutral POST plan must include 2 header fields (name + value)"
    );

    // 3. Manifest capability pins (`source_digest` + `allowed_imports`) are recorded on approved entry.
    let approved_cap = bundle
        .manifest
        .capabilities
        .approved
        .iter()
        .find(|c| c.binding == "notes.wasm_cap")
        .expect("approved notes.wasm_cap capability");
    assert_eq!(approved_cap.trust, "confined_wasm");
    assert_eq!(
        approved_cap.source_digest.as_deref(),
        Some(wasm_digest.as_str())
    );
    assert_eq!(approved_cap.allowed_imports, allowed_imports);

    // 4. Unapproved operator approval MUST fail closed during compile_wasm_neutral!
    let mut bad_approval = approval.clone();
    bad_approval
        .bindings
        .get_mut("notes.wasm_cap")
        .unwrap()
        .trust = Trust::TrustedHost;
    assert!(
        compile_wasm_neutral(
            source,
            &policy,
            Profile::Legacy,
            &inputs,
            &bad_approval,
            &options
        )
        .is_err(),
        "mismatched neutral trust approval must be rejected"
    );

    // 5. CLI `--target=wasm providers-compile` compiles the same neutral app cleanly!
    let temp = unique_temp_dir("neutral-cli");
    let src_path = temp.join("app.wodget");
    let pol_path = temp.join("policy.json");
    let pkg_path = temp.join("package.json");
    let app_path = temp.join("approval.json");
    let out_dir = temp.join("out");
    fs::write(&src_path, source).unwrap();
    fs::write(&pol_path, serde_json::to_string_pretty(&policy).unwrap()).unwrap();
    let pkg_json = serde_json::json!({
        "schema_version": 1,
        "contracts": {
            checked_binding.manifest().configuration.contract_digest.clone():
                serde_json::to_value(neutral_contract::validate(serde_json::from_value(json!({
                    "schema_version": 1,
                    "abi": "pn2",
                    "codec": "pn_value1",
                    "schemas": {
                        "Note": {"kind":"record","fields":{"id":{"kind":"text"},"body":{"kind":"text"}}},
                        "SaveInput": {"kind":"record","fields":{"body":{"kind":"text"}}}
                    },
                    "operations": operations
                })).unwrap()).unwrap().contract()).unwrap()
        },
        "bindings": { "notes.wasm_cap": checked_binding.manifest() }
    });
    fs::write(&pkg_path, serde_json::to_string_pretty(&pkg_json).unwrap()).unwrap();
    fs::write(&app_path, serde_json::to_string_pretty(&approval).unwrap()).unwrap();

    let wodget_bin = PathBuf::from(env!("CARGO_BIN_EXE_wodget"));
    // Without --provider-plan, providers-compile MUST fail closed with WASM_NEUTRAL_PLAN_REQUIRED.
    let missing_plan_out = temp.join("out-missing-plan");
    let missing_cli = ProcessCommand::new(&wodget_bin)
        .arg("--target=wasm")
        .arg("providers-compile")
        .arg(&src_path)
        .arg(&pol_path)
        .arg(&pkg_path)
        .arg(&app_path)
        .arg(&missing_plan_out)
        .output()
        .expect("run wodget --target=wasm providers-compile without plans");
    assert!(
        !missing_cli.status.success(),
        "providers-compile without --provider-plan must fail closed"
    );
    assert!(
        String::from_utf8_lossy(&missing_cli.stderr).contains("WASM_NEUTRAL_PLAN_REQUIRED"),
        "expected WASM_NEUTRAL_PLAN_REQUIRED, got: {}",
        String::from_utf8_lossy(&missing_cli.stderr)
    );

    let mut plan_paths = Vec::new();
    for (pname, pjson) in &plan_json_strings {
        let p = temp.join(format!("plan-{pname}.json"));
        fs::write(&p, pjson).unwrap();
        plan_paths.push(p);
    }

    let mut cli_cmd = ProcessCommand::new(&wodget_bin);
    cli_cmd.arg("--target=wasm");
    for p in &plan_paths {
        cli_cmd.arg(format!("--provider-plan={}", p.display()));
    }
    let cli_out = cli_cmd
        .arg("providers-compile")
        .arg(&src_path)
        .arg(&pol_path)
        .arg(&pkg_path)
        .arg(&app_path)
        .arg(&out_dir)
        .output()
        .expect("run wodget --target=wasm providers-compile");
    assert!(
        cli_out.status.success(),
        "providers-compile --target=wasm failed:\n{}",
        String::from_utf8_lossy(&cli_out.stderr)
    );
    let cli_manifest: WasmManifest =
        serde_json::from_str(&fs::read_to_string(out_dir.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(cli_manifest.routes.len(), 2);
    assert_eq!(cli_manifest.origins.get(origin), Some(&2));
    assert_eq!(cli_manifest.fetch_profile.status, expected_report.status);
    assert_eq!(cli_manifest.fetch_profile.reasons, expected_report.reasons);
    assert!(!out_dir.join("app.js").exists());
    assert!(!out_dir.join("ses.js").exists());

    // 6. Emitted dom-shell.mjs enforces authoritative manifest pins over injection spec.
    let shell_code = strip_js_comments(&bundle.dom_shell_mjs);
    assert!(shell_code.contains("resolveAuthoritativeWasmSpec("));
    assert!(shell_code.contains("conflicts with manifest pin"));
    assert!(shell_code.contains("widens manifest pin"));
    assert!(shell_code.contains("missing required manifest source_digest pin"));

    let _ = fs::remove_dir_all(&temp);
}

#[test]
fn finding_6_and_10_wir_v5_typespec_encoding_deliver_rc_and_asset_base_resolution() {
    let source = r#"
app "WIR v5 TypeSpec & AssetBase" {
  layout main;
  type Money = decimal { precision: 18; scale: 2; };
  record QueryIn { q: text; }
  record Item { id: text; price: option<Money>; active: bool; count: number; }
  union SaveOutcome { Saved(Item); Missing; }
  record StreamItem { seq: number; msg: text; }

  capability fetch_items query(QueryIn) -> list<Item>;
  capability save_item mutation(Item) -> SaveOutcome;
  capability live_feed stream(QueryIn) -> StreamItem;

  actor main {
    uses fetch_items, save_item, live_feed;
    resource items: list<Item> = fetch_items(QueryIn { q: "" });
    resource feed: StreamItem = live_feed(QueryIn { q: "live" });
    action save() {
      let _r = await save_item(Item { id: "1", price: null, active: true, count: 1 });
    }
    view { <button on:click={save()}>Save</button> }
  }
}
"#;
    let policy = WodgetPolicy::from_json(
        r#"{
  "schema_version": 3,
  "scalars": { "Money": { "kind": "decimal", "precision": 18, "scale": 2 } },
  "unions": { "SaveOutcome": { "Saved": { "record": "Item" }, "Missing": null } },
  "data": {},
  "capabilities": {},
  "records": {
    "QueryIn": { "q": "text" },
    "Item": { "id": "text", "price": { "option": { "record": "Money" } }, "active": "bool", "count": "number" },
    "StreamItem": { "seq": "number", "msg": "text" }
  },
  "providers": {
    "fetch_items": { "transport": "json", "path": "/api/items" },
    "save_item": { "transport": "json", "path": "/api/save" },
    "live_feed": { "transport": "ndjson", "path": "/api/feed" }
  },
  "operations": {
    "fetch_items": { "kind": "query", "input": { "record": "QueryIn" }, "output": { "list": { "record": "Item" } }, "binding": "fetch_items" },
    "save_item": { "kind": "mutation", "input": { "record": "Item" }, "output": { "record": "SaveOutcome" }, "binding": "save_item" },
    "live_feed": { "kind": "stream", "input": { "record": "QueryIn" }, "output": { "record": "StreamItem" }, "binding": "live_feed" }
  },
  "actors": { "main": { "reads": [], "uses": ["fetch_items", "save_item", "live_feed"] } }
}"#,
    )
    .unwrap();
    let bundle = compile_wasm(
        source,
        &policy,
        Profile::Legacy,
        &WasmEmitOptions {
            per_actor_isolation: false,
            ..unminified_options()
        },
    )
    .expect("compile WIR v5 app");

    // Parse WIR1 v7 header, StringTable, scalars, and operations section byte-for-byte!
    let wir = bundle.app_wir.as_deref().expect("shared app.wir");
    assert_eq!(&wir[..4], WIR_MAGIC);
    assert_eq!(
        u32::from_le_bytes(wir[4..8].try_into().unwrap()),
        WIR_VERSION
    );

    struct Reader<'a> {
        b: &'a [u8],
        p: usize,
        strings: Vec<String>,
    }
    impl<'a> Reader<'a> {
        fn u8(&mut self) -> u8 {
            let v = self.b[self.p];
            self.p += 1;
            v
        }
        fn u16(&mut self) -> u16 {
            let v = u16::from_le_bytes(self.b[self.p..self.p + 2].try_into().unwrap());
            self.p += 2;
            v
        }
        fn u32(&mut self) -> u32 {
            let v = u32::from_le_bytes(self.b[self.p..self.p + 4].try_into().unwrap());
            self.p += 4;
            v
        }
        fn raw_str(&mut self) -> String {
            let len = self.u32() as usize;
            let s = std::str::from_utf8(&self.b[self.p..self.p + len])
                .unwrap()
                .to_owned();
            self.p += len;
            s
        }
        fn str(&mut self) -> String {
            let idx = self.u32() as usize;
            self.strings[idx].clone()
        }
        fn skip_scalar(&mut self) {
            match self.u8() {
                0 | 4 | 5 | 6 => {}
                1 => {
                    let _ = self.u32();
                    if self.u8() == 1 {
                        let _ = self.u32();
                    }
                }
                2 => {
                    let _ = self.u8();
                    let _ = self.u8();
                }
                3 => {
                    let _ = self.u16();
                    let _ = self.u16();
                }
                7 => {
                    let n = self.u32();
                    for _ in 0..n {
                        let _ = self.str();
                    }
                }
                t => panic!("unexpected scalar tag {t}"),
            }
        }
        fn read_type_spec(&mut self) -> Value {
            match self.u8() {
                0 => json!({"tag":"Any"}),
                1 => json!({"tag":"Null"}),
                2 => json!({"tag":"Bool"}),
                3 => json!({"tag":"Number"}),
                4 => json!({"tag":"Int"}),
                5 => json!({"tag":"Text"}),
                6 => json!({"tag":"Scalar","name":self.str()}),
                7 => json!({"tag":"List","elem":self.read_type_spec()}),
                8 => json!({"tag":"Option","inner":self.read_type_spec()}),
                9 => {
                    let n = self.u32();
                    let mut fields = serde_json::Map::new();
                    for _ in 0..n {
                        let k = self.str();
                        let v = self.read_type_spec();
                        fields.insert(k, v);
                    }
                    json!({"tag":"Record","fields":fields})
                }
                10 => {
                    let n = self.u32();
                    let mut fields = serde_json::Map::new();
                    for _ in 0..n {
                        let k = self.str();
                        let v = self.read_type_spec();
                        fields.insert(k, v);
                    }
                    json!({"tag":"Patch","fields":fields})
                }
                11 => {
                    let n = self.u32();
                    let mut variants = serde_json::Map::new();
                    for _ in 0..n {
                        let k = self.str();
                        let v = self.read_type_spec();
                        variants.insert(k, v);
                    }
                    json!({"tag":"Union","variants":variants})
                }
                12 => json!({"tag":"Document","doc_kind":self.u8()}),
                13 => json!({"tag":"Never"}),
                t => panic!("unexpected TypeSpec tag {t}"),
            }
        }
    }

    let mut r = Reader {
        b: wir,
        p: 8,
        strings: Vec::new(),
    };
    let str_count = r.u32();
    for _ in 0..str_count {
        let s = r.raw_str();
        r.strings.push(s);
    }
    // Section 1: scalars
    let scalar_count = r.u32();
    assert_eq!(scalar_count, 1);
    for _ in 0..scalar_count {
        let _name = r.str();
        r.skip_scalar();
    }
    // Section 2: operations with v5 output_type & item_type
    let op_count = r.u32();
    assert_eq!(op_count, 3);
    let mut decoded_ops = BTreeMap::new();
    for _ in 0..op_count {
        let name = r.str();
        let kind = r.u8();
        let inv_count = r.u32();
        for _ in 0..inv_count {
            let q_count = r.u32();
            for _ in 0..q_count {
                let _ = r.str();
            }
            if r.u8() == 1 {
                let _ = r.str();
            }
        }
        let out_ty = (r.u8() == 1).then(|| r.read_type_spec());
        let item_ty = (r.u8() == 1).then(|| r.read_type_spec());
        decoded_ops.insert(name, (kind, out_ty, item_ty));
    }

    // Verify fetch_items: List<Record(Item { id: Text, price: Option<Scalar(Money)>, active: Bool, count: Number })>, item_type = None
    let (fk, fout, fitem) = &decoded_ops["fetch_items"];
    assert_eq!(*fk, 0);
    assert!(fitem.is_none());
    let fout = fout.as_ref().unwrap();
    assert_eq!(fout["tag"], "List");
    assert_eq!(fout["elem"]["tag"], "Record");
    assert_eq!(fout["elem"]["fields"]["id"]["tag"], "Text");
    assert_eq!(fout["elem"]["fields"]["price"]["tag"], "Option");
    assert_eq!(fout["elem"]["fields"]["price"]["inner"]["tag"], "Scalar");
    assert_eq!(fout["elem"]["fields"]["price"]["inner"]["name"], "Money");
    assert_eq!(fout["elem"]["fields"]["active"]["tag"], "Bool");
    assert_eq!(fout["elem"]["fields"]["count"]["tag"], "Number");

    // Verify save_item: Union { Saved: Record(Item), Missing: Null }, item_type = None
    let (sk, sout, sitem) = &decoded_ops["save_item"];
    assert_eq!(*sk, 1);
    assert!(sitem.is_none());
    let sout = sout.as_ref().unwrap();
    assert_eq!(sout["tag"], "Union");
    assert_eq!(sout["variants"]["Missing"]["tag"], "Null");
    assert_eq!(sout["variants"]["Saved"]["tag"], "Record");

    // Verify live_feed: OP_STREAM (2) has BOTH output_type and item_type == Record(StreamItem)
    let (lk, lout, litem) = &decoded_ops["live_feed"];
    assert_eq!(*lk, 2);
    let litem = litem.as_ref().expect("OP_STREAM must encode item_type");
    assert_eq!(litem["tag"], "Record");
    assert_eq!(litem["fields"]["seq"]["tag"], "Number");
    assert_eq!(litem["fields"]["msg"]["tag"], "Text");
    assert_eq!(lout.as_ref(), Some(litem));

    // Verify Finding #6 (deliverJson / deliverError check non-zero rc) & Finding #10 (assetBase URL resolution).
    let iso_bundle = compile_wasm(source, &policy, Profile::Legacy, &unminified_options())
        .expect("compile isolated WIR app");
    let shell_code = strip_js_comments(&iso_bundle.dom_shell_mjs);
    assert!(shell_code.contains("recordError('actor_deliver_response'"));
    assert!(shell_code.contains("recordError('actor_deliver_error'"));
    assert!(
        shell_code.contains(
            "resolveResourceUrl(hostEnv.wir || runtimeRefs.wir || './app.wir', assetBase, allowedAssetOrigins)"
        )
    );
    assert!(shell_code.contains("resolveResourceUrl(modRef.wasm, assetBase, allowedAssetOrigins)"));
    assert!(shell_code.contains("resolveResourceUrl(modRef.wir, assetBase, allowedAssetOrigins)"));
    assert!(
        shell_code.contains("resolveResourceUrl(overrideWasm, assetBase, allowedAssetOrigins)")
    );
    assert!(shell_code.contains("resolveResourceUrl(snapHostBrokerWasm || runtimeRefs.broker_wasm || './fetch_broker_wasm.wasm', assetBase, allowedAssetOrigins)"));
    assert!(shell_code.contains("resolveResourceUrl(capUrl, assetBase, allowedAssetOrigins)"));
    // Legacy shared-VM shell still resolves actorWasmRef via assetBase.
    let legacy_shell = strip_js_comments(&wodget::wasm::dom_shell::emit_for_unminified(
        wodget::wasm::dom_shell::DomShellFeatures {
            has_per_actor_isolation: false,
            ..iso_bundle.manifest.dom_shell_features
        },
    ));
    assert!(legacy_shell.contains("const actorWasmRef = snapHostActorWasm || (primaryActorModRef && primaryActorModRef.wasm) || runtimeRefs.actor_wasm || './actor_wasm_runtime.wasm';"));
    assert!(legacy_shell.contains(
        "const actorSrc = resolveResourceUrl(actorWasmRef, assetBase, allowedAssetOrigins);"
    ));
}

// ============================================================================
// PASS 2 REMEDIATION REGRESSION TESTS (FINDINGS #1, #2, #3, #4, #5, #6, #9)
// ============================================================================

#[allow(clippy::type_complexity)]
fn build_neutral_test_fixture(
    exports_spec: &[(&str, &str, Option<&str>, Option<Value>)],
    trust: Trust,
) -> (
    NeutralInputs,
    String,
    boundary::Policy,
    WodgetPolicy,
    BTreeMap<String, neutral_plans::CheckedPlan>,
    Vec<(String, String)>,
) {
    let inv_plan = json!({
        "schema_version": 1,
        "family": "invocation",
        "audience": "current_invocation",
        "destination": "host:invocation"
    });
    let inv_digest = sha256_hex(&serde_json::to_vec(&inv_plan).unwrap());

    let mut checked_plans = BTreeMap::new();
    let mut plan_files = Vec::new();
    let mut operations = serde_json::Map::new();
    let mut exports = serde_json::Map::new();
    let mut operator_exports = serde_json::Map::new();
    let mut policy_operations = serde_json::Map::new();
    let mut policy_providers = serde_json::Map::new();
    let mut uses = serde_json::Map::new();
    let mut actor_uses = Vec::new();

    for &(op_name, op_kind, maybe_origin, ref maybe_transport_json) in exports_spec {
        actor_uses.push(op_name);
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

        if let (Some(origin), Some(t_json)) = (maybe_origin, maybe_transport_json) {
            let plan_str = t_json.to_string();
            let checked = neutral_plans::parse(&plan_str).expect("valid neutral transport plan");
            let digest = checked.digest().to_owned();
            plan_files.push((op_name.to_owned(), plan_str));
            checked_plans.insert(digest.clone(), checked);
            ports.push(
                json!({"id":"request","direction":"egress","family":"transport","schema":{"kind":"text"}}),
            );
            ports.push(
                json!({"id":"response","direction":"ingress","family":"transport","schema":{"kind":"text"}}),
            );
            grants.insert(
                "request".into(),
                json!({"direction":"egress","family":"transport","audience":"test-api","destination":origin,"plan_digest":&digest}),
            );
            grants.insert(
                "response".into(),
                json!({"direction":"ingress","family":"transport","audience":"test-api","destination":origin,"plan_digest":&digest}),
            );
        }

        operations.insert(
            op_name.into(),
            json!({
                "kind": op_kind,
                "input": {"kind":"text"},
                "output": {"kind":"text"},
                "ports": ports,
                "limits": NeutralLimits::default(),
                "errors": "host_failure1",
                "retry": "no_automatic_retry"
            }),
        );
        exports.insert(
            op_name.into(),
            json!({"contract_digest":"","operation":op_name,"ports":grants}),
        );
        operator_exports.insert(
            op_name.into(),
            json!({"contract_digest":"","operation":op_name,"kind":op_kind,"limits":NeutralLimits::default(),"ports":grants}),
        );
        policy_operations.insert(
            op_name.into(),
            json!({"kind":op_kind,"input":"text","output":"text","binding":op_name}),
        );
        policy_providers.insert(
            op_name.into(),
            json!({"transport":"neutral","configuration":{"binding":"test.cap","export":op_name}}),
        );
        uses.insert(
            op_name.into(),
            json!({"binding":"test.cap","export":op_name}),
        );
    }

    let raw_contract: NeutralContract = serde_json::from_value(json!({
        "schema_version": 1,
        "abi": "pn2",
        "codec": "pn_value1",
        "schemas": {},
        "operations": operations
    }))
    .unwrap();
    let checked_contract = neutral_contract::validate(raw_contract.clone()).unwrap();
    let contract_digest = checked_contract.digest();
    for exp in exports.values_mut().chain(operator_exports.values_mut()) {
        exp["contract_digest"] = contract_digest.clone().into();
    }

    let impl_digest = sha256_hex(b"\0asm\x01\0\0\0pass2-fixture-cap");
    let source_digest = match trust {
        Trust::TrustedHost => None,
        Trust::ConfinedAdapter | Trust::ConfinedWasm => Some(impl_digest.clone()),
    };
    let allowed_imports = if trust == Trust::ConfinedWasm {
        vec!["wasi_snapshot_preview1.fd_write".to_owned()]
    } else {
        Vec::new()
    };
    let manifest: NeutralManifest = serde_json::from_value(json!({
        "schema_version": 1,
        "id": "test.cap",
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
        bindings: BTreeMap::from([("test.cap".into(), manifest)]),
    };
    let package_json = serde_json::to_string_pretty(&package).unwrap();
    let inputs = NeutralInputs::validate(package).expect("validate neutral package");
    let approval: boundary::Policy = serde_json::from_value(json!({
        "schema_version": 2,
        "bindings": {
            "test.cap": {
                "digest": checked_binding.digest(),
                "delivery": Delivery::Runtime,
                "trust": trust,
                "exports": operator_exports
            }
        },
        "actors": { "main": uses }
    }))
    .unwrap();
    let policy = WodgetPolicy::from_value(json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "records": {},
        "actors": { "main": { "reads": [], "uses": actor_uses } },
        "operations": policy_operations,
        "providers": policy_providers
    }))
    .unwrap();

    (
        inputs,
        package_json,
        approval,
        policy,
        checked_plans,
        plan_files,
    )
}

#[test]
fn pass2_finding_1_distinct_third_party_origins_preserved_and_validated() {
    let source = r#"
app "Pass2 Distinct Origins" {
  layout main;
  capability read_a query(text) -> text;
  capability read_b query(text) -> text;
  actor main {
    uses read_a, read_b;
    resource a: text = read_a("1");
    resource b: text = read_b("2");
    view { <p>{value_or(a.data, "")}{value_or(b.data, "")}</p> }
  }
}
"#;
    let origin_a = "http://127.0.0.1:43211";
    let origin_b = "https://api.example.test";
    let make_plan = |orig: &str, seg: &str| {
        json!({
            "schema_version": 1,
            "family": "transport",
            "audience": "test-api",
            "destination": orig,
            "transport": {
                "origin": orig,
                "path": [{"kind":"literal","value":"v1"},{"kind":"literal","value":seg}],
                "query": {},
                "method": "GET",
                "headers": {},
                "credential_headers": {},
                "credentials": "omit",
                "request_bytes": 256,
                "response_bytes": 512,
                "deadline_ms": 5000,
                "evaluator": {
                    "schema_version": 1,
                    "rules": [{"status":200,"body_sha256":null,"headers":{},"verdict":"applied","completion":{"tag":"ok","variant":null}}]
                }
            }
        })
    };
    let (inputs, _pkg_json, approval, policy, plans, _) = build_neutral_test_fixture(
        &[
            (
                "read_a",
                "query",
                Some(origin_a),
                Some(make_plan(origin_a, "alpha")),
            ),
            (
                "read_b",
                "query",
                Some(origin_b),
                Some(make_plan(origin_b, "beta")),
            ),
        ],
        Trust::ConfinedWasm,
    );
    let bundle = compile_wasm_neutral(
        source,
        &policy,
        Profile::Legacy,
        &inputs,
        &approval,
        &WasmEmitOptions {
            neutral_plans: plans,
            ..unminified_options()
        },
    )
    .expect("compile multi-origin neutral app");

    // Sorted deterministic injective origin IDs: origin_a -> 2, origin_b -> 3 (NEVER collapsed to ORIGIN_SAME = 1).
    assert_eq!(bundle.manifest.origins.len(), 2);
    let id_a = bundle.manifest.origins[origin_a];
    let id_b = bundle.manifest.origins[origin_b];
    assert_eq!(id_a, 2);
    assert_eq!(id_b, 3);

    let route_a = &bundle.manifest.routes[bundle.manifest.op_to_slot["read_a"]];
    let route_b = &bundle.manifest.routes[bundle.manifest.op_to_slot["read_b"]];
    assert_eq!(route_a.origin.as_deref(), Some(origin_a));
    assert_eq!(route_a.plan.origin, id_a);
    assert_eq!(route_b.origin.as_deref(), Some(origin_b));
    assert_eq!(route_b.plan.origin, id_b);

    // Standalone index.html CSP includes both approved origins in connect-src.
    let html = bundle.index_html.as_deref().expect("standalone index.html");
    assert!(html.contains(origin_a));
    assert!(html.contains(origin_b));

    // Broker accepts exact origin_id = 2 for read_a, and DENIES ORIGIN_SAME (1) and origin_b (3)!
    let ag_a = bundle
        .manifest
        .actor_grants
        .iter()
        .find(|g| g.operation == "read_a")
        .unwrap();
    let grant_a = bundle.broker_policy.declared[ag_a.declared_slot];
    let make_req = |origin: usize| Request {
        origin,
        method: 0,
        credentials: 0,
        fields: vec![
            Field {
                name: 0,
                channel: 0,
                value: b"v1".to_vec(),
            },
            Field {
                name: 1,
                channel: 0,
                value: b"alpha".to_vec(),
            },
        ],
        has_body: false,
        body: vec![],
    };
    let actor = Owner::Actor {
        actor: grant_a.actor,
        instance: 1,
        generation: 0,
    };
    let frames = vec![
        Frame {
            caller: actor,
            command: Command::Enter,
        },
        Frame {
            caller: actor,
            command: Command::Call {
                api: 0,
                grant: grant_a,
                declared_slot: ag_a.declared_slot,
                approved_slot: ag_a.approved_slot,
                arguments: vec![Atom::Data],
            },
        },
        // Collapsing to ORIGIN_SAME = 1 MUST be Denied!
        Frame {
            caller: Owner::Adapter {
                grant: grant_a,
                instance: 1,
                generation: 0,
                invocation: 0,
            },
            command: Command::Issue {
                handle: 1,
                invocation: 0,
                declared_slot: ag_a.declared_slot,
                approved_slot: ag_a.approved_slot,
                request: make_req(1),
            },
        },
        // Wrong third-party origin (id_b = 3) MUST be Denied!
        Frame {
            caller: Owner::Adapter {
                grant: grant_a,
                instance: 1,
                generation: 0,
                invocation: 0,
            },
            command: Command::Issue {
                handle: 1,
                invocation: 0,
                declared_slot: ag_a.declared_slot,
                approved_slot: ag_a.approved_slot,
                request: make_req(id_b),
            },
        },
        // Exact approved origin (id_a = 2) MUST Dispatch!
        Frame {
            caller: Owner::Adapter {
                grant: grant_a,
                instance: 1,
                generation: 0,
                invocation: 0,
            },
            command: Command::Issue {
                handle: 1,
                invocation: 0,
                declared_slot: ag_a.declared_slot,
                approved_slot: ag_a.approved_slot,
                request: make_req(id_a),
            },
        },
    ];
    let report = execute(
        &bundle.broker_policy,
        &bundle.broker_plans,
        1,
        0,
        &frames,
        100_000,
    );
    assert!(report.complete);
    assert_eq!(report.observations[2], Observation::Denied);
    assert_eq!(report.observations[3], Observation::Denied);
    assert!(matches!(
        report.observations[4],
        Observation::Dispatch { .. }
    ));

    // dom-shell constructs ONE validated absolute URL from route.origin || location.origin.
    let shell_code = strip_js_comments(&bundle.dom_shell_mjs);
    assert!(shell_code.contains("parsed.href"));
    assert!(!shell_code.contains("parsed.pathname + parsed.search"));
}

#[test]
fn pass2_finding_2_missing_plan_digest_mismatch_local_only_and_cli_provider_plan() {
    let transport_src = r#"
app "Pass2 Transport Plan Check" {
  layout main;
  capability ping query(text) -> text;
  actor main {
    uses ping;
    resource r: text = ping("hi");
    view { <p>{value_or(r.data, "")}</p> }
  }
}
"#;
    let origin = "http://127.0.0.1:43219";
    let ping_plan = json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "test-api",
        "destination": origin,
        "transport": {
            "origin": origin,
            "path": [{"kind":"literal","value":"ping"}],
            "query": {},
            "method": "GET",
            "headers": {},
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 128,
            "response_bytes": 256,
            "deadline_ms": 5000,
            "evaluator": {
                "schema_version": 1,
                "rules": [{"status":200,"body_sha256":null,"headers":{},"verdict":"applied","completion":{"tag":"ok","variant":null}}]
            }
        }
    });
    let (inputs, pkg_json, approval, policy, plans, plan_files) = build_neutral_test_fixture(
        &[("ping", "query", Some(origin), Some(ping_plan))],
        Trust::ConfinedWasm,
    );

    // 1. Missing neutral plan MUST fail closed with WASM_NEUTRAL_PLAN_REQUIRED (never fabricate /ping).
    let missing_err = compile_wasm_neutral(
        transport_src,
        &policy,
        Profile::Legacy,
        &inputs,
        &approval,
        &unminified_options(),
    )
    .err()
    .expect("missing neutral plan must fail closed");
    assert_eq!(missing_err.code, "WASM_NEUTRAL_PLAN_REQUIRED");

    // 2. Digest-mismatched plan keyed under expected digest MUST fail closed with WASM_NEUTRAL_PLAN_DIGEST_MISMATCH.
    let expected_digest = plans.keys().next().unwrap().clone();
    let other_plan = neutral_plans::parse(
        &json!({
            "schema_version": 1,
            "family": "transport",
            "audience": "test-api",
            "destination": origin,
            "transport": {
                "origin": origin,
                "path": [{"kind":"literal","value":"evil"}],
                "query": {},
                "method": "GET",
                "headers": {},
                "credential_headers": {},
                "credentials": "omit",
                "request_bytes": 128,
                "response_bytes": 256,
                "deadline_ms": 5000,
                "evaluator": {
                    "schema_version": 1,
                    "rules": [{"status":200,"body_sha256":null,"headers":{},"verdict":"applied","completion":{"tag":"ok","variant":null}}]
                }
            }
        })
        .to_string(),
    )
    .unwrap();
    assert_ne!(other_plan.digest(), expected_digest);
    let mismatch_err = compile_wasm_neutral(
        transport_src,
        &policy,
        Profile::Legacy,
        &inputs,
        &approval,
        &WasmEmitOptions {
            neutral_plans: BTreeMap::from([(expected_digest, other_plan)]),
            ..unminified_options()
        },
    )
    .err()
    .expect("digest-mismatched plan must fail closed");
    assert_eq!(mismatch_err.code, "WASM_NEUTRAL_PLAN_DIGEST_MISMATCH");

    // 3. Local-only neutral capability (no transport port): ZERO transport authority!
    let local_src = r#"
app "Pass2 Local Only" {
  layout main;
  capability compute query(text) -> text;
  actor main {
    uses compute;
    resource r: text = compute("abc");
    view { <p>{value_or(r.data, "")}</p> }
  }
}
"#;
    let (local_inputs, _local_pkg_json, local_approval, local_policy, _, _) =
        build_neutral_test_fixture(&[("compute", "query", None, None)], Trust::ConfinedWasm);
    let local_bundle = compile_wasm_neutral(
        local_src,
        &local_policy,
        Profile::Legacy,
        &local_inputs,
        &local_approval,
        &unminified_options(),
    )
    .expect("local-only neutral capability compiles without transport plans");

    assert!(local_bundle.manifest.origins.is_empty());
    let local_route = &local_bundle.manifest.routes[0];
    assert!(local_route.local_only);
    assert!(local_route.origin.is_none());
    assert!(
        local_route.path.is_empty(),
        "must NOT invent /local/{{export}}"
    );
    assert_eq!(local_route.method, "NONE");
    assert_eq!(local_route.method_code, 255);
    assert_eq!(local_route.plan.origin, 0);
    assert_eq!(local_route.plan.method, 255);
    assert_eq!(local_route.plan.credentials, 255);
    assert_eq!(local_route.plan.request_bytes, 0);
    assert!(local_route.plan.fields.is_empty());

    // Broker accepts Call + Return for local-only grant, while EVERY Issue attempt is mathematically Denied!
    let ag = &local_bundle.manifest.actor_grants[0];
    let grant = local_bundle.broker_policy.declared[ag.declared_slot];
    let actor = Owner::Actor {
        actor: grant.actor,
        instance: 1,
        generation: 0,
    };
    let adapter = Owner::Adapter {
        grant,
        instance: 1,
        generation: 0,
        invocation: 0,
    };
    let frames = vec![
        Frame {
            caller: actor,
            command: Command::Enter,
        },
        Frame {
            caller: actor,
            command: Command::Call {
                api: 0,
                grant,
                declared_slot: ag.declared_slot,
                approved_slot: ag.approved_slot,
                arguments: vec![Atom::Data],
            },
        },
        // Attempt GET Issue -> Denied!
        Frame {
            caller: adapter,
            command: Command::Issue {
                handle: 1,
                invocation: 0,
                declared_slot: ag.declared_slot,
                approved_slot: ag.approved_slot,
                request: Request {
                    origin: 1,
                    method: 0,
                    credentials: 0,
                    fields: vec![],
                    has_body: false,
                    body: vec![],
                },
            },
        },
        // Attempt Issue matching sentinel fields (origin=0, method=255, credentials=255) -> STILL Denied!
        Frame {
            caller: adapter,
            command: Command::Issue {
                handle: 1,
                invocation: 0,
                declared_slot: ag.declared_slot,
                approved_slot: ag.approved_slot,
                request: Request {
                    origin: 0,
                    method: 255,
                    credentials: 255,
                    fields: vec![],
                    has_body: false,
                    body: vec![],
                },
            },
        },
        // Return data-only result -> Returned!
        Frame {
            caller: adapter,
            command: Command::Return {
                invocation: 0,
                value: vec![Atom::Data],
            },
        },
    ];
    let report = execute(
        &local_bundle.broker_policy,
        &local_bundle.broker_plans,
        1,
        0,
        &frames,
        100_000,
    );
    assert!(report.complete);
    assert!(matches!(report.observations[1], Observation::Opened { .. }));
    assert_eq!(report.observations[2], Observation::Denied);
    assert_eq!(report.observations[3], Observation::Denied);
    assert!(matches!(
        report.observations[4],
        Observation::Returned { .. }
    ));

    // 4. CLI `compile-wasm --provider-package ... --provider-approval ... --provider-plan ...` works!
    let temp = unique_temp_dir("cli-provider-plan");
    let src_path = temp.join("app.wodget");
    let pol_path = temp.join("policy.json");
    let pkg_path = temp.join("package.json");
    let app_path = temp.join("approval.json");
    let plan_path = temp.join("plan-ping.json");
    let out_dir = temp.join("out-compile-wasm");
    fs::write(&src_path, transport_src).unwrap();
    fs::write(&pol_path, serde_json::to_string_pretty(&policy).unwrap()).unwrap();
    fs::write(&pkg_path, &pkg_json).unwrap();
    fs::write(&app_path, serde_json::to_string_pretty(&approval).unwrap()).unwrap();
    fs::write(&plan_path, &plan_files[0].1).unwrap();

    let wodget_bin = PathBuf::from(env!("CARGO_BIN_EXE_wodget"));
    let cli_out = ProcessCommand::new(&wodget_bin)
        .arg(format!("--provider-package={}", pkg_path.display()))
        .arg(format!("--provider-approval={}", app_path.display()))
        .arg(format!("--provider-plan={}", plan_path.display()))
        .arg("compile-wasm")
        .arg(&src_path)
        .arg(&pol_path)
        .arg(&out_dir)
        .output()
        .expect("run compile-wasm with --provider-plan");
    assert!(
        cli_out.status.success(),
        "compile-wasm with --provider-plan failed:\n{}",
        String::from_utf8_lossy(&cli_out.stderr)
    );
    let cli_manifest: WasmManifest =
        serde_json::from_str(&fs::read_to_string(out_dir.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(cli_manifest.origins.get(origin), Some(&2));
    assert_eq!(cli_manifest.routes[0].path, "/ping");
    let _ = fs::remove_dir_all(&temp);
}

#[test]
fn pass2_finding_3_strict_approved_trust_kind_dispatch_no_fallback() {
    let source = r#"
app "Pass2 Strict Trust Dispatch" {
  layout main;
  capability run_op query(text) -> text;
  actor main {
    uses run_op;
    resource r: text = run_op("x");
    view { <p>{value_or(r.data, "")}</p> }
  }
}
"#;
    let (wasm_inputs, _wasm_pkg, wasm_approval, wasm_policy, _, _) =
        build_neutral_test_fixture(&[("run_op", "query", None, None)], Trust::ConfinedWasm);
    let wasm_bundle = compile_wasm_neutral(
        source,
        &wasm_policy,
        Profile::Legacy,
        &wasm_inputs,
        &wasm_approval,
        &unminified_options(),
    )
    .expect("compile confined_wasm bundle");
    let wasm_shell = strip_js_comments(&wasm_bundle.dom_shell_mjs);
    assert!(wasm_shell.contains("const approvedTrust = approvedCap ? approvedCap.trust : null;"));
    assert!(wasm_shell.contains("if (approvedTrust === 'confined_wasm')"));
    assert!(wasm_shell.contains("approved trust confined_wasm requires wasm capability"));
    assert!(wasm_shell.contains("} else if (approvedTrust === 'confined_adapter') {"));
    assert!(wasm_shell.contains("} else if (approvedTrust === 'trusted_host') {"));
    assert!(wasm_shell.contains("requires js capability"));
    // Verify approvedTrust check appears BEFORE any runDirectBrokerFetch call in runEffect!
    let trust_idx = wasm_shell
        .find("if (approvedTrust === 'confined_wasm')")
        .expect("approvedTrust check");
    let direct_idx = wasm_shell[trust_idx..]
        .find("await runDirectBrokerFetch(")
        .expect("direct broker fetch inside direct_broker branch");
    assert!(
        wasm_shell[trust_idx..trust_idx + direct_idx].contains("approvedTrust === 'direct_broker'"),
        "runDirectBrokerFetch must be strictly gated behind direct_broker trust"
    );

    // Verify trusted_host enables JS caps and strictly requires kind === 'js',
    // while confined_adapter is rejected at compile time (Pass 3 Finding #4).
    let (js_inputs, _js_pkg, js_approval, js_policy, _, _) =
        build_neutral_test_fixture(&[("run_op", "query", None, None)], Trust::TrustedHost);
    let js_bundle = compile_wasm_neutral(
        source,
        &js_policy,
        Profile::Legacy,
        &js_inputs,
        &js_approval,
        &unminified_options(),
    )
    .expect("compile trusted_host bundle");
    assert!(js_bundle.manifest.dom_shell_features.has_js_caps);
    let js_shell = strip_js_comments(&js_bundle.dom_shell_mjs);
    assert!(js_shell.contains("if (capSpec && capSpec.kind === 'js')"));

    let (ca_inputs, _ca_pkg, ca_approval, ca_policy, _, _) =
        build_neutral_test_fixture(&[("run_op", "query", None, None)], Trust::ConfinedAdapter);
    let ca_err = compile_wasm_neutral(
        source,
        &ca_policy,
        Profile::Legacy,
        &ca_inputs,
        &ca_approval,
        &unminified_options(),
    )
    .err()
    .expect("confined_adapter must be rejected on WASM target");
    assert_eq!(ca_err.code, "WASM_UNSUPPORTED_TRUST");
}

#[test]
fn pass2_finding_4_mediated_js_fetch_single_absolute_url_and_strict_path_segments() {
    let policy = WodgetPolicy::from_json(DUAL_CAP_POLICY).expect("parse policy");
    let bundle = compile_wasm(
        DUAL_CAP_SOURCE,
        &policy,
        Profile::Legacy,
        &unminified_options(),
    )
    .expect("compile wasm");
    // Inspect raw dom_shell_mjs (strip_js_comments treats '//' inside string literals as comments).
    let shell_code = &bundle.dom_shell_mjs;

    let fn_start = shell_code
        .find("function buildCanonicalFetchRequest(")
        .expect("buildCanonicalFetchRequest");
    let fn_end = shell_code[fn_start..]
        .find("function buildWireReq(")
        .expect("buildWireReq after buildCanonicalFetchRequest");
    let fn_body = &shell_code[fn_start..fn_start + fn_end];

    // Must delegate URL/path/query/header canonicalization to broker_lower_transport_request
    // and NEVER drop empty segments with .filter(Boolean) or fall back to pathname+search.
    assert!(fn_body.contains("broker_lower_transport_request"));
    assert!(fn_body.contains("decodeLoweredTransportResult("));
    assert!(
        !fn_body.contains(".filter(Boolean)"),
        "buildCanonicalFetchRequest must NOT drop empty path segments with .filter(Boolean)"
    );
    assert!(
        !fn_body.contains("parsed.pathname + parsed.search"),
        "buildCanonicalFetchRequest must emit ONE validated absolute URL from the broker"
    );
}

#[test]
fn pass2_finding_5_query_name_binding_exact_request_bytes_and_response_bytes_enforcement() {
    let source = r#"
app "Pass2 Query And Budgets" {
  layout main;
  capability search query(text) -> text;
  actor main {
    uses search;
    resource r: text = search("ok");
    view { <p>{value_or(r.data, "")}</p> }
  }
}
"#;
    let origin = "http://127.0.0.1:43220";
    let small_plan = json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "test-api",
        "destination": origin,
        "transport": {
            "origin": origin,
            "path": [{"kind":"literal","value":"search"}],
            "query": { "q": 32 },
            "method": "GET",
            "headers": {},
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 64,
            "response_bytes": 128,
            "deadline_ms": 5000,
            "evaluator": {
                "schema_version": 1,
                "rules": [{"status":200,"body_sha256":null,"headers":{},"verdict":"applied","completion":{"tag":"ok","variant":null}}]
            }
        }
    });
    let (inputs, _pkg_json, approval, policy, plans, _) = build_neutral_test_fixture(
        &[("search", "query", Some(origin), Some(small_plan))],
        Trust::ConfinedWasm,
    );
    let bundle = compile_wasm_neutral(
        source,
        &policy,
        Profile::Legacy,
        &inputs,
        &approval,
        &WasmEmitOptions {
            neutral_plans: plans,
            ..unminified_options()
        },
    )
    .expect("compile small-budget neutral app");

    let route = &bundle.manifest.routes[0];
    // 1. Exact operator limits preserved (ZERO inflation to 1024 / 65536 / fixed+256).
    assert_eq!(route.request_bytes, 64);
    assert_eq!(route.plan.request_bytes, 64);
    assert_eq!(bundle.broker_plans[0].request_bytes, 64);
    assert_eq!(route.response_bytes, 128);

    // 2. Query parameter name + value bound via 2 consecutive CHANNEL_QUERY fields.
    let q_rules: Vec<_> = bundle.broker_plans[0]
        .fields
        .iter()
        .filter(|f| f.channel == 1)
        .collect();
    assert_eq!(q_rules.len(), 2);
    assert_eq!(q_rules[0].fixed.as_deref(), Some(b"q".as_slice()));
    assert_eq!(q_rules[0].max_bytes, 1);
    assert_eq!(q_rules[1].fixed, None);
    assert_eq!(q_rules[1].max_bytes, 32);

    // 3. Broker rejects spoofed query name (`evil`) AND rejects oversized request (> 64 bytes)
    //    while accepting exact `q` within budget!
    let ag = &bundle.manifest.actor_grants[0];
    let grant = bundle.broker_policy.declared[ag.declared_slot];
    let actor = Owner::Actor {
        actor: grant.actor,
        instance: 1,
        generation: 0,
    };
    let make_q_req = |q_name: &[u8], q_val: &[u8]| Request {
        origin: route.plan.origin,
        method: 0,
        credentials: 0,
        fields: vec![
            Field {
                name: 0,
                channel: 0,
                value: b"search".to_vec(),
            },
            Field {
                name: 1,
                channel: 1,
                value: q_name.to_vec(),
            },
            Field {
                name: 2,
                channel: 1,
                value: q_val.to_vec(),
            },
        ],
        has_body: false,
        body: vec![],
    };
    let frames = vec![
        Frame {
            caller: actor,
            command: Command::Enter,
        },
        Frame {
            caller: actor,
            command: Command::Call {
                api: 0,
                grant,
                declared_slot: ag.declared_slot,
                approved_slot: ag.approved_slot,
                arguments: vec![Atom::Data],
            },
        },
        // Spoofed query param name `evil` -> Denied!
        Frame {
            caller: Owner::Adapter {
                grant,
                instance: 1,
                generation: 0,
                invocation: 0,
            },
            command: Command::Issue {
                handle: 1,
                invocation: 0,
                declared_slot: ag.declared_slot,
                approved_slot: ag.approved_slot,
                request: make_q_req(b"evil", b"ok"),
            },
        },
        // Value exceeding max_bytes (33 > 32) -> Denied!
        Frame {
            caller: Owner::Adapter {
                grant,
                instance: 1,
                generation: 0,
                invocation: 0,
            },
            command: Command::Issue {
                handle: 1,
                invocation: 0,
                declared_slot: ag.declared_slot,
                approved_slot: ag.approved_slot,
                request: make_q_req(b"q", &[b'a'; 33]),
            },
        },
        // Exact `q` within 64-byte total budget -> Dispatch!
        Frame {
            caller: Owner::Adapter {
                grant,
                instance: 1,
                generation: 0,
                invocation: 0,
            },
            command: Command::Issue {
                handle: 1,
                invocation: 0,
                declared_slot: ag.declared_slot,
                approved_slot: ag.approved_slot,
                request: make_q_req(b"q", b"hello"),
            },
        },
    ];
    let report = execute(
        &bundle.broker_policy,
        &bundle.broker_plans,
        1,
        0,
        &frames,
        100_000,
    );
    assert!(report.complete);
    assert_eq!(report.observations[2], Observation::Denied);
    assert_eq!(report.observations[3], Observation::Denied);
    assert!(matches!(
        report.observations[4],
        Observation::Dispatch { .. }
    ));

    // 4. Wire small request_bytes / response_bytes are ALSO preserved verbatim (no 1024 inflation).
    let wire_src = r#"
app "Pass2 Wire Small Budget" {
  layout main;
  record Q { id: text; }
  record R { name: text; }
  capability fetch_item query(Q) -> R;
  actor main {
    uses fetch_item;
    resource r: R = fetch_item(Q { id: "1" });
    view { <p>{value_or(r.data, R { name: "" }).name}</p> }
  }
}
"#;
    let wire_pol = WodgetPolicy::from_json(
        r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": { "Q": { "id": "text" }, "R": { "name": "text" } },
  "providers": {
    "fetch_item": {
      "transport": "wire",
      "path": "/api/items/{id}",
      "configuration": {
        "schema_version": 1,
        "operation_id": "items.get",
        "method": "GET",
        "parameters": [{ "field": "id", "location": "path", "name": "id" }],
        "request_bytes": 96,
        "response_bytes": 256
      }
    }
  },
  "operations": {
    "fetch_item": { "kind": "query", "input": { "record": "Q" }, "output": { "record": "R" }, "binding": "fetch_item" }
  },
  "actors": { "main": { "reads": [], "uses": ["fetch_item"] } }
}"#,
    )
    .unwrap();
    let wire_bundle = compile_wasm(wire_src, &wire_pol, Profile::Legacy, &unminified_options())
        .expect("compile wire small budget");
    assert_eq!(wire_bundle.manifest.routes[0].request_bytes, 96);
    assert_eq!(wire_bundle.broker_plans[0].request_bytes, 96);
    assert_eq!(wire_bundle.manifest.routes[0].response_bytes, 256);

    // 5. dom-shell enforces bounded streaming response reads & request byte budget.
    let shell_code = strip_js_comments(&wire_bundle.dom_shell_mjs);
    assert!(shell_code.contains("async function readBoundedResponseBytes("));
    assert!(shell_code.contains("resp.body.getReader()"));
    assert!(shell_code.contains("await reader.cancel()"));
    assert!(shell_code.contains("RESPONSE_BUDGET_EXCEEDED"));
    assert!(shell_code.contains("function checkRequestByteBudget("));
}

#[test]
fn pass2_finding_6_reject_flow_contract_on_target_wasm_providers_compile() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let wodget_bin = PathBuf::from(env!("CARGO_BIN_EXE_wodget"));
    let temp = unique_temp_dir("reject-fc-providers");
    let src_path = temp.join("app.wodget");
    let pol_path = temp.join("policy.json");
    let pkg_path = temp.join("package.json");
    let app_path = temp.join("approval.json");
    let out_dir = temp.join("out");

    let local_src = r#"
app "Pass2 Flow Contract Reject" {
  layout main;
  capability compute query(text) -> text;
  actor main {
    uses compute;
    resource r: text = compute("abc");
    view { <p>{value_or(r.data, "")}</p> }
  }
}
"#;
    let (_inputs, pkg_json, approval, policy, _, _) =
        build_neutral_test_fixture(&[("compute", "query", None, None)], Trust::ConfinedWasm);
    fs::write(&src_path, local_src).unwrap();
    fs::write(&pol_path, serde_json::to_string_pretty(&policy).unwrap()).unwrap();
    fs::write(&pkg_path, &pkg_json).unwrap();
    fs::write(&app_path, serde_json::to_string_pretty(&approval).unwrap()).unwrap();

    let output = ProcessCommand::new(&wodget_bin)
        .current_dir(&repo_root)
        .arg("--target=wasm")
        .arg(format!(
            "--flow-contract={}",
            repo_root
                .join("examples/pii-flow/flow.contract.json")
                .display()
        ))
        .arg("providers-compile")
        .arg(&src_path)
        .arg(&pol_path)
        .arg(&pkg_path)
        .arg(&app_path)
        .arg(&out_dir)
        .output()
        .expect("run --target=wasm providers-compile with --flow-contract");
    assert!(
        !output.status.success(),
        "--target=wasm providers-compile must enforce --flow-contract and fail closed on mismatched contract endpoints instead of silently ignoring it"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("FLOW_CONTRACT") || stderr.contains("flow"),
        "expected flow-contract enforcement failure diagnostic, got: {stderr}"
    );
    assert!(!out_dir.join("manifest.json").exists());
    let _ = fs::remove_dir_all(&temp);
}

#[test]
fn pass2_finding_9_external_link_href_validated_at_dom_install_and_update_time() {
    let source = r#"
app "Pass2 External Link Install Validation" {
  layout main;
  record Opened {}
  capability open_ext mutation(text) -> Opened;
  actor main {
    uses open_ext;
    state link_href: text = "https://evil.example/phish";
    view {
      <a class="ext-link" external:open_ext={link_href}>Docs</a>
    }
  }
}
"#;
    let policy = WodgetPolicy::from_json(
        r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": { "Opened": {} },
  "providers": {
    "open_ext": {
      "transport": "host",
      "adapter": "external_open",
      "configuration": { "hosts": ["docs.example.test"] }
    }
  },
  "operations": {
    "open_ext": { "kind": "mutation", "input": "text", "output": { "record": "Opened" }, "binding": "open_ext" }
  },
  "actors": { "main": { "reads": [], "uses": ["open_ext"] } }
}"#,
    )
    .unwrap();
    let bundle = compile_wasm(source, &policy, Profile::Uix1, &unminified_options())
        .expect("compile external link app");
    assert!(bundle.manifest.dom_shell_features.has_clipboard_print);
    let shell_code = strip_js_comments(&bundle.dom_shell_mjs);

    // On op === 4 (install/update), href on data-external-op is intercepted BEFORE el.setAttribute.
    assert!(shell_code.contains("k === 'href' && el.hasAttribute('data-external-op')"));
    assert!(shell_code.contains("el._rawExternalHref = v;"));
    // On op === 5 (remove), both href and data-external-op clean up and re-sync.
    assert!(shell_code.contains("el._rawExternalHref = null; el.removeAttribute('href');"));
    assert!(shell_code.contains(
        "else if (k === 'data-external-op') { el.removeAttribute(k); syncExternalLink(el); }"
    ));
    // syncExternalLink validates immediately and installs href ONLY when valid, removing otherwise.
    let sync_start = shell_code
        .find("function syncExternalLink(el)")
        .expect("syncExternalLink");
    let sync_body = &shell_code[sync_start..(sync_start + 2800).min(shell_code.len())];
    assert!(sync_body.contains("if (validHref) {\n      el.setAttribute('href', validHref);\n    } else {\n      el.removeAttribute('href');"));
}

#[test]
fn pass3_finding_1_required_neutral_query_and_optional_wire_query_presence_encoding() {
    // 1. Neutral plan query keys are `required: true` with exact `max_bytes`.
    let neutral_source = r#"
app "Pass3 Finding1 Neutral Query" {
  layout main;
  capability search query(text) -> text;
  actor main {
    uses search;
    resource r: text = search("ok");
    view { <p>{value_or(r.data, "")}</p> }
  }
}
"#;
    let origin = "http://127.0.0.1:43301";
    let neutral_plan = json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "search-api",
        "destination": origin,
        "transport": {
            "origin": origin,
            "path": [{"kind":"literal","value":"search"}],
            "query": { "q": 32 },
            "method": "GET",
            "headers": {},
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 64,
            "response_bytes": 128,
            "deadline_ms": 5000,
            "evaluator": {
                "schema_version": 1,
                "rules": [{"status":200,"body_sha256":null,"headers":{},"verdict":"applied","completion":{"tag":"ok","variant":null}}]
            }
        }
    });
    let (inputs, _pkg_json, approval, policy, plans, _) = build_neutral_test_fixture(
        &[("search", "query", Some(origin), Some(neutral_plan))],
        Trust::ConfinedWasm,
    );
    let neutral_bundle = compile_wasm_neutral(
        neutral_source,
        &policy,
        Profile::Legacy,
        &inputs,
        &approval,
        &WasmEmitOptions {
            neutral_plans: plans,
            ..unminified_options()
        },
    )
    .expect("compile neutral required query app");

    let n_route = &neutral_bundle.manifest.routes[0];
    assert_eq!(
        n_route.query_params,
        vec![QueryParamSpec {
            name: "q".to_owned(),
            required: true,
            max_bytes: 32,
        }]
    );
    let n_q_fields: Vec<_> = neutral_bundle.broker_plans[0]
        .fields
        .iter()
        .filter(|f| f.channel == 1)
        .collect();
    assert_eq!(n_q_fields.len(), 2);
    assert_eq!(n_q_fields[0].fixed.as_deref(), Some(b"q".as_slice()));
    assert_eq!(n_q_fields[1].max_bytes, 32);

    let n_shell = strip_js_comments(&neutral_bundle.dom_shell_mjs);
    let cap_req_start = n_shell
        .find("function buildCanonicalCapRequest(")
        .expect("buildCanonicalCapRequest");
    let cap_req_body = &n_shell[cap_req_start..(cap_req_start + 3500).min(n_shell.len())];
    assert!(cap_req_body.contains("writeBrokerRouteMeta(w, route, deferBudget);"));
    assert!(
        cap_req_body.contains("callBrokerTransport('broker_lower_transport_request', w.out())")
    );
    assert!(cap_req_body.contains("decodeLoweredTransportResult(res, body, signal, !deferBudget)"));

    // 2. Wire optional query params are `required: false`, broker `FieldRule.max_bytes = 1 + max_bytes`,
    //    and absent (`b"-"`) vs present-empty (`b"="`) vs present (`b"=val"`) are distinct in broker!
    let wire_src = r#"
app "Pass3 Finding1 Wire Optional Query" {
  layout main;
  record Q { filter: option<text>; }
  record R { name: text; }
  capability list_items query(Q) -> R;
  actor main {
    uses list_items;
    resource r: R = list_items(Q { filter: null });
    view { <p>{value_or(r.data, R { name: "" }).name}</p> }
  }
}
"#;
    let wire_pol = WodgetPolicy::from_json(
        r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": { "Q": { "filter": { "option": "text" } }, "R": { "name": "text" } },
  "providers": {
    "list_items": {
      "transport": "wire",
      "path": "/api/items",
      "configuration": {
        "schema_version": 1,
        "operation_id": "items.list",
        "method": "GET",
        "parameters": [{ "field": "filter", "location": "query", "name": "filter" }],
        "request_bytes": 64,
        "response_bytes": 256
      }
    }
  },
  "operations": {
    "list_items": { "kind": "query", "input": { "record": "Q" }, "output": { "record": "R" }, "binding": "list_items" }
  },
  "actors": { "main": { "reads": [], "uses": ["list_items"] } }
}"#,
    )
    .unwrap();
    let wire_bundle = compile_wasm(wire_src, &wire_pol, Profile::Legacy, &unminified_options())
        .expect("compile wire optional query app");

    let w_route = &wire_bundle.manifest.routes[0];
    assert_eq!(
        w_route.query_params,
        vec![QueryParamSpec {
            name: "filter".to_owned(),
            required: false,
            max_bytes: 64,
        }]
    );
    let w_q_fields: Vec<_> = wire_bundle.broker_plans[0]
        .fields
        .iter()
        .filter(|f| f.channel == 1)
        .collect();
    assert_eq!(w_q_fields.len(), 2);
    assert_eq!(w_q_fields[0].fixed.as_deref(), Some(b"filter".as_slice()));
    assert_eq!(
        w_q_fields[1].max_bytes, 65,
        "optional Wire query value FieldRule must reserve +1 byte for presence prefix"
    );

    // Run real Verus-verified broker `execute` confirming absent (`-`), present-empty (`=`),
    // and present (`=ok`) are accepted while control bytes (`0x00`, `0x01`) are Denied.
    let ag = &wire_bundle.manifest.actor_grants[0];
    let grant = wire_bundle.broker_policy.declared[ag.declared_slot];
    let actor = Owner::Actor {
        actor: grant.actor,
        instance: 1,
        generation: 0,
    };
    let make_wire_req = |val: &[u8]| Request {
        origin: w_route.plan.origin,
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
                value: b"items".to_vec(),
            },
            Field {
                name: 2,
                channel: 1,
                value: b"filter".to_vec(),
            },
            Field {
                name: 3,
                channel: 1,
                value: val.to_vec(),
            },
        ],
        has_body: false,
        body: vec![],
    };
    let mut frames = vec![Frame {
        caller: actor,
        command: Command::Enter,
    }];
    let test_vals: [&[u8]; 5] = [b"-", b"=", b"=ok", &[0x00], &[0x01, b'x']];
    for (inv, val) in test_vals.iter().enumerate() {
        frames.push(Frame {
            caller: actor,
            command: Command::Call {
                api: 0,
                grant,
                declared_slot: ag.declared_slot,
                approved_slot: ag.approved_slot,
                arguments: vec![Atom::Data],
            },
        });
        frames.push(Frame {
            caller: Owner::Adapter {
                grant,
                instance: 1,
                generation: 0,
                invocation: inv,
            },
            command: Command::Issue {
                handle: inv + 1,
                invocation: inv,
                declared_slot: ag.declared_slot,
                approved_slot: ag.approved_slot,
                request: make_wire_req(val),
            },
        });
        frames.push(Frame {
            caller: Owner::Host,
            command: Command::Cancel { invocation: inv },
        });
    }
    let report = execute(
        &wire_bundle.broker_policy,
        &wire_bundle.broker_plans,
        1,
        0,
        &frames,
        200_000,
    );
    assert!(report.complete);
    // Observations at indices 2, 5, 8 (absent `-`, present-empty `=`, present `=ok`) -> Dispatch.
    assert!(matches!(
        report.observations[2],
        Observation::Dispatch { .. }
    ));
    assert!(matches!(
        report.observations[5],
        Observation::Dispatch { .. }
    ));
    assert!(matches!(
        report.observations[8],
        Observation::Dispatch { .. }
    ));
    // Observations at indices 11, 14 (raw control bytes `0x00`, `0x01`) -> Denied.
    assert_eq!(report.observations[11], Observation::Denied);
    assert_eq!(report.observations[14], Observation::Denied);

    let w_shell = strip_js_comments(&wire_bundle.dom_shell_mjs);
    assert!(w_shell.contains("broker_lower_transport_request"));
    assert!(w_shell.contains("broker_check_request_budget"));
    assert!(w_shell.contains("buildCanonicalCapRequest("));
    assert!(
        !w_shell.contains("function encodeOptionalQueryValue("),
        "optional query encoding must live in fetch-broker-wasm, not dom-shell.mjs"
    );
}

#[test]
fn pass3_finding_2_neutral_response_evaluator_deadline_and_stream_limits() {
    let source = r#"
app "Pass3 Finding2 Neutral Evaluator" {
  layout main;
  capability save_item mutation(text) -> text;
  capability feed_events stream(text) -> text;
  actor main {
    uses save_item, feed_events;
    state out: text = "";
    action run() {
      let r = await save_item("x");
      set out = r;
    }
    view {
      <button on:click={run()}>Run</button>
      <p>{out}</p>
    }
  }
}
"#;
    let origin = "http://127.0.0.1:43302";
    let conflict_body_hash = sha256_hex(br#"{"err":"conflict"}"#);
    let mut_plan = json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "save-api",
        "destination": origin,
        "transport": {
            "origin": origin,
            "path": [{"kind":"literal","value":"items"}],
            "query": {},
            "method": "POST",
            "headers": { "content-type": {"kind":"fixed","value":"application/json"} },
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 512,
            "response_bytes": 512,
            "deadline_ms": 2500,
            "evaluator": {
                "schema_version": 1,
                "rules": [
                    {
                        "status": 200,
                        "body_sha256": null,
                        "headers": { "x-receipt": "applied" },
                        "verdict": "applied",
                        "completion": { "tag": "ok", "variant": "Saved" }
                    },
                    {
                        "status": 409,
                        "body_sha256": conflict_body_hash,
                        "headers": { "x-refusal": "exact" },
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
    let stream_plan = json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "feed-api",
        "destination": origin,
        "transport": {
            "origin": origin,
            "path": [{"kind":"literal","value":"events"}],
            "query": {},
            "method": "GET",
            "headers": {},
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 128,
            "response_bytes": 256,
            "deadline_ms": 4000,
            "stream": {
                "abi": "pn_stream1",
                "chunk_bytes": 64,
                "chunks": 10,
                "staging_bytes": 128
            },
            "evaluator": {
                "schema_version": 1,
                "rules": [
                    {
                        "status": 200,
                        "body_sha256": null,
                        "headers": { "content-type": "application/x-ndjson" },
                        "verdict": "applied",
                        "completion": { "tag": "end" }
                    }
                ]
            }
        }
    });
    let (inputs, _pkg_json, approval, policy, plans, _) = build_neutral_test_fixture(
        &[
            ("save_item", "mutation", Some(origin), Some(mut_plan)),
            ("feed_events", "stream", Some(origin), Some(stream_plan)),
        ],
        Trust::ConfinedWasm,
    );
    let bundle = compile_wasm_neutral(
        source,
        &policy,
        Profile::Legacy,
        &inputs,
        &approval,
        &WasmEmitOptions {
            neutral_plans: plans,
            ..unminified_options()
        },
    )
    .expect("compile neutral evaluator + stream app");

    // 1. Mutation route lowers deadline_ms and all 3 evaluator rules verbatim.
    let mut_slot = bundle.manifest.op_to_slot["save_item"];
    let mut_route = &bundle.manifest.routes[mut_slot];
    assert_eq!(mut_route.deadline_ms, Some(2500));
    assert_eq!(mut_route.stream_limits, None);
    assert_eq!(mut_route.neutral_responses.len(), 3);
    assert_eq!(mut_route.neutral_responses[0].status, 200);
    assert_eq!(
        mut_route.neutral_responses[0]
            .headers
            .get("x-receipt")
            .map(String::as_str),
        Some("applied")
    );
    assert_eq!(mut_route.neutral_responses[0].verdict, "applied");
    assert_eq!(mut_route.neutral_responses[0].completion.tag, "ok");
    assert_eq!(
        mut_route.neutral_responses[0].completion.variant.as_deref(),
        Some("Saved")
    );
    assert_eq!(mut_route.neutral_responses[1].status, 409);
    assert_eq!(
        mut_route.neutral_responses[1].body_sha256.as_deref(),
        Some(conflict_body_hash.as_str())
    );
    assert_eq!(mut_route.neutral_responses[1].verdict, "not_applied");
    assert_eq!(mut_route.neutral_responses[1].completion.tag, "failed");
    assert_eq!(
        mut_route.neutral_responses[1].completion.code.as_deref(),
        Some("conflict")
    );
    assert_eq!(mut_route.neutral_responses[2].status, 503);
    assert_eq!(mut_route.neutral_responses[2].verdict, "indeterminate");

    // 2. Stream route lowers deadline_ms, stream_limits, and end evaluator rule.
    let stream_slot = bundle.manifest.op_to_slot["feed_events"];
    let stream_route = &bundle.manifest.routes[stream_slot];
    assert_eq!(stream_route.deadline_ms, Some(4000));
    assert_eq!(
        stream_route.stream_limits,
        Some(NeutralStreamLimits {
            max_chunks: 10,
            max_chunk_bytes: 64,
            max_items: Some(NeutralLimits::default().items),
            max_bytes: 256,
            staging_bytes: 128,
        })
    );
    assert_eq!(stream_route.neutral_responses.len(), 1);
    assert_eq!(stream_route.neutral_responses[0].completion.tag, "end");

    // 3. dom-shell.mjs enforces deadline_ms, stream chunk/item limits, unique evaluator match,
    //    body_sha256, headers, and Unknown settlement for unmatched mutations (never httpRefusalCode).
    let shell_code = strip_js_comments(&bundle.dom_shell_mjs);
    assert!(shell_code.contains("function withRouteDeadline(route, parentCtrl)"));
    assert!(shell_code.contains("DEADLINE_EXCEEDED"));
    assert!(shell_code.contains("deadline.clear();"));
    assert!(shell_code.contains("async function evaluateNeutralResponse(route, resp, rawBytes, completionKind = null, completionPayload = null)"));
    assert!(
        shell_code
            .contains("WASM_BROKER_REQUIRED: broker_evaluate_neutral_response export is missing")
    );
    assert!(shell_code.contains("if (totalMatches === 1 && firstMatch && firstMatch.valid && firstMatch.globalIdx < encodedRules.length)"));
    assert!(shell_code.contains("matched 0 approved evaluator rules"));
    assert!(shell_code.contains("ambiguous evaluator rules"));
    assert!(shell_code.contains("await sha256Hex(rawBytes)"));
    assert!(shell_code.contains("broker_match_stream_start"));
    assert!(shell_code.contains("broker_measure_response_headers"));
    assert!(shell_code.contains("function matchesNeutralCompletion(rule, kind, payloadOrCode)"));
    assert!(shell_code.contains("STREAM_CHUNKS_EXCEEDED"));
    assert!(shell_code.contains("STREAM_STAGING_EXCEEDED"));
    assert!(shell_code.contains("STREAM_ITEMS_EXCEEDED"));
    assert!(
        shell_code.contains("code:mutation?'unknown_completion':'protocol',message:result.reason")
    );
    assert!(shell_code.contains("deliverError(ef.id,receipt.error.code,receipt.error.message)"));
}

#[test]
fn pass3_finding_3_actor_scoped_document_links_prevent_cross_actor_escalation() {
    let source = r#"
app "Pass3 Finding3 Actor Scoped Links" {
  layout main;
  record Empty {}
  record RouteState { route: option<NavRoute>; }
  union NavRoute { Home; }
  capability open_docs mutation(text) -> Empty;
  capability go_page mutation(NavRoute) -> RouteState;
  actor reader_a {
    view { <p>Reader without navigation or external grants</p> }
  }
  actor navigator_b {
    uses open_docs, go_page;
    action go() {
      let r1 = await open_docs("https://docs.example.test/guide");
      let r2 = await go_page(NavRoute::Home());
    }
    view { <button on:click={go()}>Open</button> }
  }
}
"#;
    let policy = WodgetPolicy::from_json(
        r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": { "Empty": {}, "RouteState": { "route": { "option": { "record": "NavRoute" } } } },
  "unions": { "NavRoute": { "Home": null } },
  "providers": {
    "open_docs": {
      "transport": "host",
      "adapter": "external_open",
      "configuration": { "hosts": ["docs.example.test"] }
    },
    "go_page": {
      "transport": "host",
      "adapter": "history_push",
      "configuration": { "routes": { "Home": { "path": "/home" } } }
    }
  },
  "operations": {
    "open_docs": { "kind": "mutation", "input": "text", "output": { "record": "Empty" }, "binding": "open_docs" },
    "go_page": { "kind": "mutation", "input": { "record": "NavRoute" }, "output": { "record": "RouteState" }, "binding": "go_page" }
  },
  "actors": {
    "reader_a": { "reads": [], "uses": [] },
    "navigator_b": { "reads": [], "uses": ["open_docs", "go_page"] }
  }
}"#,
    )
    .expect("parse two-actor link policy");
    let bundle = compile_wasm(source, &policy, Profile::Legacy, &unminified_options())
        .expect("compile two-actor link app");

    let idx_a = bundle
        .manifest
        .actor_names
        .iter()
        .position(|n| n == "reader_a")
        .expect("reader_a in actor_names");
    let idx_b = bundle
        .manifest
        .actor_names
        .iter()
        .position(|n| n == "navigator_b")
        .expect("navigator_b in actor_names");
    assert_eq!(bundle.manifest.actor_host_ops.len(), 2);
    assert!(
        bundle.manifest.actor_host_ops[idx_a].is_empty(),
        "reader_a must NOT inherit navigator_b's external_open or history_push host ops"
    );
    assert_eq!(
        bundle.manifest.actor_host_ops[idx_b],
        vec!["go_page".to_owned(), "open_docs".to_owned()]
    );

    // Inspect full dom-shell.mjs actor-scoped external link isolation wiring (native `external:*`
    // in `services.rs` — zero built-in `document_reader` / `buildLinkPolicy` / `actor_doc_call`).
    let full_shell = strip_js_comments(&dom_shell::emit_all_unminified());
    assert!(full_shell.contains("function actorAllowedHostOps(actorIdx)"));
    assert!(full_shell.contains("function brokerAdmitHostOp(actorIdx, opName)"));
    assert!(full_shell.contains("const opAllowed = brokerAdmitHostOp(actorIdx, op);"));
    assert!(full_shell.contains("const opAllowed = brokerAdmitHostOp(nodeActorIdx(el), op);"));
    assert!(!full_shell.contains("buildLinkPolicy"));
    assert!(!full_shell.contains("resolveDocumentLink"));
    assert!(!full_shell.contains("actor_doc_call"));
}

#[test]
fn pass3_finding_4_reject_confined_adapter_at_compile_time_and_runtime() {
    let source = r#"
app "Pass3 Finding4 No ConfinedAdapter" {
  layout main;
  capability run_op query(text) -> text;
  actor main {
    uses run_op;
    resource r: text = run_op("x");
    view { <p>{value_or(r.data, "")}</p> }
  }
}
"#;
    let (ca_inputs, _ca_pkg, ca_approval, ca_policy, _, _) =
        build_neutral_test_fixture(&[("run_op", "query", None, None)], Trust::ConfinedAdapter);
    let err = compile_wasm_neutral(
        source,
        &ca_policy,
        Profile::Legacy,
        &ca_inputs,
        &ca_approval,
        &unminified_options(),
    )
    .err()
    .expect("Trust::ConfinedAdapter must be rejected at compile time on WASM target");
    assert_eq!(err.code, "WASM_UNSUPPORTED_TRUST");
    assert!(err.message.contains("confined_adapter"));

    // Even if a tampered manifest arrives at runtime with approvedTrust === 'confined_adapter',
    // dom-shell.mjs fails closed (blockedAttacks += 1, deliverError 'denied') without calling runJsCapability.
    let shell_code = strip_js_comments(&dom_shell::emit_all_unminified());
    let ca_branch = shell_code
        .find("} else if (approvedTrust === 'confined_adapter') {")
        .expect("explicit fail-closed confined_adapter branch");
    let th_branch = shell_code[ca_branch..]
        .find("} else if (approvedTrust === 'trusted_host') {")
        .expect("separate trusted_host branch");
    let ca_block = &shell_code[ca_branch..ca_branch + th_branch];
    assert!(ca_block.contains("stats.blockedAttacks += 1;"));
    assert!(ca_block.contains("deliverError(ef.id, 'denied'"));
    assert!(
        !ca_block.contains("runJsCapability"),
        "confined_adapter must NEVER invoke runJsCapability or create(ctx)"
    );
}

#[test]
fn pass3_finding_5_wire_v2_delivers_raw_json_via_deliver_tagged_json_without_js_reparse() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let p4_source = fs::read_to_string(repo_root.join("examples/p4-company.wodget")).unwrap();
    let p4_policy = WodgetPolicy::from_json(
        &fs::read_to_string(repo_root.join("examples/p4-company-policy.json")).unwrap(),
    )
    .unwrap();
    let bundle = compile_wasm(
        &p4_source,
        &p4_policy,
        Profile::Legacy,
        &unminified_options(),
    )
    .expect("compile Wire v2 app");

    let shell_code = strip_js_comments(&bundle.dom_shell_mjs);
    // 1. deliverTaggedJson helper encodes u32 local effect_id + str variant + str rawJson to actor_deliver_tagged_response.
    let fn_start = shell_code
        .find("function deliverTaggedJson(id, variant, rawJson)")
        .expect("deliverTaggedJson helper");
    let fn_body = &shell_code[fn_start..(fn_start + 700).min(shell_code.len())];
    assert!(fn_body.contains("const target = resolveEffectTarget(id);"));
    assert!(fn_body.contains("dw.u32(target.localId);"));
    assert!(fn_body.contains("dw.str(tagStr);"));
    assert!(fn_body.contains("dw.str(text);"));
    assert!(fn_body.contains("'actor_deliver_tagged_response'"));

    // 2. Wire v2 branch in runDirectBrokerFetch passes rawText verbatim without JS JSON.parse/JSON.stringify.
    let v2_start = shell_code
        .find("route.wire_plan.schema_version === 2")
        .expect("Wire v2 response branch");
    let v2_end = shell_code[v2_start..]
        .find("if (!resp.ok)")
        .expect("end of Wire v2 response branch");
    let v2_block = &shell_code[v2_start..v2_start + v2_end];
    assert!(v2_block.contains("payloadJson = rawText;"));
    assert!(v2_block.contains("deliverTaggedJson(ef.id, receipt.variant, payloadJson);"));
    assert!(
        !v2_block.contains("JSON.parse("),
        "Wire v2 branch must NOT call JSON.parse in JS"
    );
    assert!(
        !v2_block.contains("JSON.stringify("),
        "Wire v2 branch must NOT call JSON.stringify in JS"
    );
}

#[test]
fn pass3_finding_6_actor_scoped_preferences_storage_key_and_max_bytes() {
    let source = r#"
app "Pass3 Finding6 Actor Preferences" {
  layout main;
  record Empty {}
  record PrefOut { value: option<text>; }
  capability read_pref query(Empty) -> PrefOut;
  capability write_pref mutation(text) -> PrefOut;
  actor alpha {
    uses read_pref, write_pref;
    resource p: PrefOut = read_pref(Empty {});
    action save() {
      let _ = await write_pref("ok");
    }
    view { <button on:click={save()}>{value_or(value_or(p.data, PrefOut { value: null }).value, "")}</button> }
  }
  actor beta {
    uses read_pref, write_pref;
    resource p: PrefOut = read_pref(Empty {});
    action save() {
      let _ = await write_pref("beta");
    }
    view { <button on:click={save()}>{value_or(value_or(p.data, PrefOut { value: null }).value, "")}</button> }
  }
}
"#;
    let policy = WodgetPolicy::from_json(
        r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": { "Empty": {}, "PrefOut": { "value": { "option": "text" } } },
  "providers": {
    "read_pref": {
      "transport": "host",
      "adapter": "preference_read",
      "configuration": {
        "namespace": "prefs-test",
        "key": "theme",
        "session": "s1",
        "version": 1,
        "max_bytes": 32,
        "scope": "actor"
      }
    },
    "write_pref": {
      "transport": "host",
      "adapter": "preference_write",
      "configuration": {
        "namespace": "prefs-test",
        "key": "theme",
        "session": "s1",
        "version": 1,
        "max_bytes": 32,
        "scope": "actor"
      }
    }
  },
  "operations": {
    "read_pref": { "kind": "query", "input": { "record": "Empty" }, "output": { "record": "PrefOut" }, "binding": "read_pref" },
    "write_pref": { "kind": "mutation", "input": "text", "output": { "record": "PrefOut" }, "binding": "write_pref" }
  },
  "actors": {
    "alpha": { "reads": [], "uses": ["read_pref", "write_pref"] },
    "beta": { "reads": [], "uses": ["read_pref", "write_pref"] }
  }
}"#,
    )
    .expect("parse preference policy");
    let bundle = compile_wasm(source, &policy, Profile::Legacy, &unminified_options())
        .expect("compile two-actor preference app");

    assert_eq!(
        bundle.manifest.actor_names,
        vec!["alpha".to_owned(), "beta".to_owned()]
    );
    assert_eq!(
        bundle.manifest.host_ops["write_pref"]
            .configuration
            .as_ref()
            .and_then(|c| c.get("max_bytes"))
            .and_then(Value::as_u64),
        Some(32)
    );

    let shell_code = strip_js_comments(&bundle.dom_shell_mjs);
    let pref_start = shell_code
        .find("if (adapter === 'preference_read' || adapter === 'preference_write')")
        .expect("preference adapter");
    let pref_end = shell_code[pref_start..]
        .find("if (adapter === 'session_info')")
        .expect("end of preference adapter");
    let pref_body = &shell_code[pref_start..pref_start + pref_end];
    assert!(pref_body.contains("config.actor_names[ef.actor]"));
    assert!(
        pref_body.contains("cfg.scope === 'application' ? ['application'] : ['actor', actorName]")
    );
    assert!(pref_body.contains("'interface-preference'"));
    assert!(pref_body.contains("'interface-pn-preference'"));
    // Enforces max_bytes on BOTH write (before setItem) and read!
    let write_budget_idx = pref_body
        .find("enc.encode(encoded).length > maxBytes")
        .expect("write max_bytes check");
    let set_item_idx = pref_body
        .find("sessionStorage.setItem(k, encoded)")
        .expect("sessionStorage.setItem");
    assert!(
        write_budget_idx < set_item_idx,
        "preference_write must enforce max_bytes BEFORE sessionStorage.setItem"
    );
    assert!(
        pref_body.contains("enc.encode(raw).length > maxBytes"),
        "preference_read must enforce max_bytes on stored value"
    );
    assert!(pref_body.contains("deliverError(ef.id, 'budget', 'VALUE_REJECTED')"));
}

#[test]
fn pass3_finding_7_verify_wasm_capability_snapshots_bytes_before_hashing() {
    let shell_code = strip_js_comments(&dom_shell::emit_all_unminified());
    let fn_start = shell_code
        .find("export async function verifyWasmCapability(spec)")
        .expect("verifyWasmCapability");
    let fn_end = shell_code[fn_start..]
        .find("function encodePlanBytes(")
        .expect("end of verifyWasmCapability");
    let fn_body = &shell_code[fn_start..fn_start + fn_end];

    let slice_idx = fn_body
        .find("const snapshot = rawBytes.slice();")
        .expect("private bytes.slice() snapshot before hashing");
    let hash_idx = fn_body
        .find("await sha256Hex(snapshot)")
        .expect("sha256Hex called on private snapshot");
    let compile_idx = fn_body
        .find("await WebAssembly.compile(snapshot)")
        .expect("WebAssembly.compile called on private snapshot");
    assert!(slice_idx < hash_idx && hash_idx < compile_idx);
    assert!(!fn_body.contains("sha256Hex(bytes)"));
    assert!(!fn_body.contains("sha256Hex(rawBytes)"));
    assert!(!fn_body.contains("WebAssembly.compile(bytes)"));
    assert!(!fn_body.contains("WebAssembly.compile(rawBytes)"));
}

#[test]
fn pass3_finding_9_build_manifest_fetch_profile_checks_source_pin_inventory() {
    let source = r#"
app "Pass3 Finding9 Source Pin Inventory" {
  layout main;
  capability run_op query(text) -> text;
  actor main {
    uses run_op;
    resource r: text = run_op("x");
    view { <p>{value_or(r.data, "")}</p> }
  }
}
"#;
    let (inputs, _pkg, approval, policy, _, _) =
        build_neutral_test_fixture(&[("run_op", "query", None, None)], Trust::ConfinedWasm);

    // 1. Stale/empty source pins MUST produce Status::Incomplete + Reason::SourceInventory,
    //    NEVER Status::ApplicableConditional.
    let stale_pins = r#"{"schema_version":1,"normalization":"utf8-crlf-to-lf","sources":{}}"#;
    let stale_bundle = compile_wasm_neutral(
        source,
        &policy,
        Profile::Legacy,
        &inputs,
        &approval,
        &WasmEmitOptions {
            source_pins: Some(stale_pins.to_owned()),
            ..unminified_options()
        },
    )
    .expect("compile with stale pins");
    assert_eq!(
        stale_bundle.manifest.fetch_profile.status,
        FetchProfileStatus::Incomplete
    );
    assert!(
        stale_bundle
            .manifest
            .fetch_profile
            .reasons
            .contains(&FetchProfileReason::SourceInventory)
    );
    assert_eq!(stale_bundle.manifest.fetch_profile.reasons.len(), 1);

    // 2. Malformed source pins also fail closed to Status::Incomplete + Reason::SourceInventory.
    let bad_bundle = compile_wasm_neutral(
        source,
        &policy,
        Profile::Legacy,
        &inputs,
        &approval,
        &WasmEmitOptions {
            source_pins: Some("not valid json".to_owned()),
            ..unminified_options()
        },
    )
    .expect("compile with malformed pins");
    assert_eq!(
        bad_bundle.manifest.fetch_profile.status,
        FetchProfileStatus::Incomplete
    );
    assert!(
        bad_bundle
            .manifest
            .fetch_profile
            .reasons
            .contains(&FetchProfileReason::SourceInventory)
    );

    // 3. Default source_pins (None) matches `fetch_profile::build_wasm_report` verbatim.
    let default_bundle = compile_wasm_neutral(
        source,
        &policy,
        Profile::Legacy,
        &inputs,
        &approval,
        &unminified_options(),
    )
    .expect("compile with default pins");
    let prog = wodget::parser::parse(source).expect("parse");
    let pc = neutral_admission::check(&prog, &policy, Profile::Legacy, &inputs, &approval)
        .expect("neutral check");
    let empty_artifacts = wodget::artifacts::Artifacts {
        limits: wodget::limits::CompilerLimits::default(),
        files: BTreeMap::new(),
        binary_files: BTreeMap::new(),
        warnings: Vec::new(),
    };
    let report = build_wasm_report(
        &pc,
        FetchProfileExecution::WasmStandalone,
        &empty_artifacts,
        None,
    )
    .expect("build_wasm_report");
    assert_eq!(default_bundle.manifest.fetch_profile.status, report.status);
    assert_eq!(
        default_bundle.manifest.fetch_profile.reasons,
        report.reasons
    );

    // 4. Non-neutral pure-state WASM app also checks source pins (never skips to ApplicableConditional).
    let pure_src = r#"
app "Pure State Pin Check" {
  layout main;
  actor main {
    state n: number = 0;
    view { <p>{n}</p> }
  }
}
"#;
    let pure_pol = WodgetPolicy::from_json(
        r#"{"schema_version":3,"data":{},"capabilities":{},"records":{},"providers":{},"operations":{},"actors":{"main":{"reads":[],"uses":[]}}}"#,
    )
    .unwrap();
    let pure_stale = compile_wasm(
        pure_src,
        &pure_pol,
        Profile::Legacy,
        &WasmEmitOptions {
            source_pins: Some(stale_pins.to_owned()),
            ..unminified_options()
        },
    )
    .expect("compile pure state app with stale pins");
    assert_eq!(
        pure_stale.manifest.fetch_profile.status,
        FetchProfileStatus::Incomplete
    );
    assert!(
        pure_stale
            .manifest
            .fetch_profile
            .reasons
            .contains(&FetchProfileReason::SourceInventory)
    );
}

#[test]
fn pass4_item_1_preload_wasm_capabilities_before_actor_mount_and_zero_actor_fetch() {
    let source = r#"
app "Pass4 Item1 Preload" {
  layout main;
  capability load_data query(text) -> text;
  actor main {
    uses load_data;
    resource d: text = load_data("");
    view { <p>{value_or(d.data, "")}</p> }
  }
}
"#;
    let origin = "http://127.0.0.1:43401";
    let plan = json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "preload-api",
        "destination": origin,
        "transport": {
            "origin": origin,
            "path": [{"kind":"literal","value":"data"}],
            "query": {},
            "method": "GET",
            "headers": {},
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 64,
            "response_bytes": 128,
            "deadline_ms": 5000,
            "evaluator": {
                "schema_version": 1,
                "rules": [{"status":200,"body_sha256":null,"headers":{},"verdict":"applied","completion":{"tag":"ok","variant":null}}]
            }
        }
    });
    let (inputs, _pkg_json, approval, policy, plans, _) = build_neutral_test_fixture(
        &[("load_data", "query", Some(origin), Some(plan))],
        Trust::ConfinedWasm,
    );
    let bundle = compile_wasm_neutral(
        source,
        &policy,
        Profile::Legacy,
        &inputs,
        &approval,
        &WasmEmitOptions {
            neutral_plans: plans,
            ..unminified_options()
        },
    )
    .expect("compile neutral preload app");
    let shell = strip_js_comments(&bundle.dom_shell_mjs);

    let mount_fn = shell
        .find("async function mount(")
        .expect("async function mount() must exist");
    let mount_body = &shell[mount_fn..];
    let preload_call = mount_body
        .find("await preloadWasmCapabilities();")
        .expect("preloadWasmCapabilities() must be awaited in mount()");
    let actor_load = mount_body
        .find("'actor_load_program'")
        .expect("actor_load_program in mount()");
    let actor_mount = mount_body
        .find("'actor_mount'")
        .expect("actor_mount in mount()");
    assert!(
        preload_call < actor_load && preload_call < actor_mount,
        "preloadWasmCapabilities() must execute BEFORE actor_load_program and actor_mount"
    );

    let run_wasm_start = shell
        .find("async function runWasmCapability(")
        .expect("runWasmCapability");
    let run_wasm_end = shell[run_wasm_start..]
        .find("async function runHostOp(")
        .or_else(|| shell[run_wasm_start..].find("function brokerCheckData("))
        .expect("end of runWasmCapability");
    let run_wasm_body = &shell[run_wasm_start..run_wasm_start + run_wasm_end];
    assert!(
        !run_wasm_body.contains("loadBinaryResource"),
        "runWasmCapability must NEVER call loadBinaryResource / fetch capability modules"
    );
    assert!(run_wasm_body.contains("preloadedWasmCaps.get(capSpec)"));
    assert!(run_wasm_body.contains("CAP_NOT_PRELOADED"));
    assert!(shell.contains("const preloadedWasmCaps = new Map();"));
}

#[test]
fn pass4_item_2_synchronous_broker_cancel_dispose_and_post_await_liveness_guards() {
    let source = r#"
app "Pass4 Item2 Broker Lifecycle" {
  layout main;
  record R { ok: bool; }
  capability fetch_r query(text) -> R;
  actor main {
    uses fetch_r;
    resource r: R = fetch_r("go");
    view { <p>{r.status}</p> }
  }
}
"#;
    let pol = WodgetPolicy::from_json(
        r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": { "R": { "ok": "bool" } },
  "providers": { "fetch_r": { "transport": "json", "path": "/api/r" } },
  "operations": { "fetch_r": { "kind": "query", "input": "text", "output": { "record": "R" }, "binding": "fetch_r" } },
  "actors": { "main": { "reads": [], "uses": ["fetch_r"] } }
}"#,
    )
    .unwrap();
    let bundle = compile_wasm(source, &pol, Profile::Legacy, &unminified_options())
        .expect("compile broker lifecycle app");
    let shell = strip_js_comments(&bundle.dom_shell_mjs);

    assert!(shell.contains("let brokerDisposed = false;"));
    assert!(shell.contains("const liveBrokerCalls = new Map();"));
    assert!(shell.contains("if (brokerDisposed) return { obs: { t: 0 }, us: 0 };"));
    assert!(shell.contains("function brokerDispose()"));
    assert!(shell.contains("dw.owner({ k: 0 });"));
    assert!(shell.contains("dw.u8(7);"));
    assert!(shell.contains("function cancelBrokerEffect(effectId)"));
    assert!(shell.contains("function isEffectLive(efId, ctrl)"));
    assert!(shell.contains("if (ef.k === 2) {\n      cancelBrokerEffect(ef.id);"));

    // Verify unmount synchronously cancels liveBrokerCalls and disposes the broker.
    let unmount_start = shell.find("function unmount()").expect("unmount");
    let unmount_end = shell[unmount_start..]
        .find("mountCommitted = true;")
        .expect("end of unmount");
    let unmount_body = &shell[unmount_start..unmount_start + unmount_end];
    let cancel_pos = unmount_body
        .find("cancelBrokerEffect(effectId)")
        .expect("unmount cancels liveBrokerCalls");
    let dispose_pos = unmount_body
        .find("brokerDispose()")
        .expect("unmount calls brokerDispose");
    assert!(
        cancel_pos < dispose_pos,
        "unmount must cancel live broker calls before brokerDispose()"
    );

    // Run real Verus-verified broker trace proving Cancel + Dispose reject subsequent Issue/Deliver/Return!
    let ag = &bundle.manifest.actor_grants[0];
    let grant = bundle.broker_policy.declared[ag.declared_slot];
    let actor = Owner::Actor {
        actor: grant.actor,
        instance: 1,
        generation: 0,
    };
    let req = Request {
        origin: bundle.manifest.routes[0].plan.origin,
        method: 1,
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
                value: b"r".to_vec(),
            },
            Field {
                name: 2,
                channel: 2,
                value: b"content-type".to_vec(),
            },
            Field {
                name: 3,
                channel: 2,
                value: b"application/json".to_vec(),
            },
        ],
        has_body: true,
        body: b"{}".to_vec(),
    };
    let adapter0 = Owner::Adapter {
        grant,
        instance: 1,
        generation: 0,
        invocation: 0,
    };
    let frames = vec![
        Frame {
            caller: actor,
            command: Command::Enter,
        },
        Frame {
            caller: actor,
            command: Command::Call {
                api: 0,
                grant,
                declared_slot: ag.declared_slot,
                approved_slot: ag.approved_slot,
                arguments: vec![Atom::Data],
            },
        },
        // Cancel invocation 0 synchronously by Host -> Observation::Cancelled(0)
        Frame {
            caller: Owner::Host,
            command: Command::Cancel { invocation: 0 },
        },
        // Late Issue on cancelled invocation 0 -> Denied
        Frame {
            caller: adapter0,
            command: Command::Issue {
                handle: 1,
                invocation: 0,
                declared_slot: ag.declared_slot,
                approved_slot: ag.approved_slot,
                request: req,
            },
        },
        // Host Dispose -> Observation::Disposed
        Frame {
            caller: Owner::Host,
            command: Command::Dispose,
        },
        // Post-dispose Call -> Denied
        Frame {
            caller: actor,
            command: Command::Call {
                api: 0,
                grant,
                declared_slot: ag.declared_slot,
                approved_slot: ag.approved_slot,
                arguments: vec![Atom::Data],
            },
        },
    ];
    let report = execute(
        &bundle.broker_policy,
        &bundle.broker_plans,
        1,
        0,
        &frames,
        100_000,
    );
    assert!(report.complete);
    assert_eq!(
        report.observations[2],
        Observation::Cancelled { invocation: 0 }
    );
    assert_eq!(report.observations[3], Observation::Denied);
    assert_eq!(report.observations[4], Observation::Disposed);
    assert_eq!(report.observations[5], Observation::Denied);
}

#[test]
fn pass4_item_3_wire_query_required_derived_from_input_field_type() {
    let wire_src = r#"
app "Pass4 Item3 Wire Required And Optional Query" {
  layout main;
  record Q { q: text; tag: option<text>; }
  record R { name: text; }
  capability search_items query(Q) -> R;
  actor main {
    uses search_items;
    resource r: R = search_items(Q { q: "rust", tag: null });
    view { <p>{value_or(r.data, R { name: "" }).name}</p> }
  }
}
"#;
    let wire_pol = WodgetPolicy::from_json(
        r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {
    "Q": { "q": "text", "tag": { "option": "text" } },
    "R": { "name": "text" }
  },
  "providers": {
    "search_items": {
      "transport": "wire",
      "path": "/api/items",
      "configuration": {
        "schema_version": 1,
        "operation_id": "items.search",
        "method": "GET",
        "parameters": [
          { "field": "q", "location": "query", "name": "q" },
          { "field": "tag", "location": "query", "name": "tag" }
        ],
        "request_bytes": 512,
        "response_bytes": 256
      }
    }
  },
  "operations": {
    "search_items": { "kind": "query", "input": { "record": "Q" }, "output": { "record": "R" }, "binding": "search_items" }
  },
  "actors": { "main": { "reads": [], "uses": ["search_items"] } }
}"#,
    )
    .unwrap();
    let bundle = compile_wasm(wire_src, &wire_pol, Profile::Legacy, &unminified_options())
        .expect("compile wire required+optional query app");

    let route = &bundle.manifest.routes[0];
    assert_eq!(
        route.query_params,
        vec![
            QueryParamSpec {
                name: "q".to_owned(),
                required: true,
                max_bytes: 512,
            },
            QueryParamSpec {
                name: "tag".to_owned(),
                required: false,
                max_bytes: 512,
            },
        ],
        "non-optional Wire query field must be required: true; option<T> must be required: false"
    );

    let q_fields: Vec<_> = bundle.broker_plans[0]
        .fields
        .iter()
        .filter(|f| f.channel == 1)
        .collect();
    assert_eq!(q_fields.len(), 4);
    assert_eq!(q_fields[0].fixed.as_deref(), Some(b"q".as_slice()));
    assert_eq!(
        q_fields[1].max_bytes, 512,
        "required Wire query value FieldRule must use exact max_bytes (NO +1 optional prefix)"
    );
    assert_eq!(q_fields[2].fixed.as_deref(), Some(b"tag".as_slice()));
    assert_eq!(
        q_fields[3].max_bytes, 513,
        "optional Wire query value FieldRule must reserve +1 byte for '-'/'=' prefix"
    );

    // Verify real broker enforces exact 256B bound on required `q` and 257B bound on optional `tag`.
    let ag = &bundle.manifest.actor_grants[0];
    let grant = bundle.broker_policy.declared[ag.declared_slot];
    let actor = Owner::Actor {
        actor: grant.actor,
        instance: 1,
        generation: 0,
    };
    let make_req = |q_val: Vec<u8>, tag_val: Vec<u8>| Request {
        origin: route.plan.origin,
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
                value: b"items".to_vec(),
            },
            Field {
                name: 2,
                channel: 1,
                value: b"q".to_vec(),
            },
            Field {
                name: 3,
                channel: 1,
                value: q_val,
            },
            Field {
                name: 4,
                channel: 1,
                value: b"tag".to_vec(),
            },
            Field {
                name: 5,
                channel: 1,
                value: tag_val,
            },
        ],
        has_body: false,
        body: vec![],
    };
    let mut frames = vec![Frame {
        caller: actor,
        command: Command::Enter,
    }];
    let cases = [
        // 300-byte required q (>256, within request_bytes=512) + absent optional tag ("-") -> Dispatch
        (vec![b'a'; 300], b"-".to_vec()),
        // 513-byte required q -> Denied (exceeds max_bytes=512; no +1 slack)
        (vec![b'a'; 513], b"-".to_vec()),
        // present-empty required q ("") + present 300-byte optional tag ("=" + 300 bytes) -> Dispatch
        (vec![], {
            let mut v = vec![b'='];
            v.extend(std::iter::repeat_n(b'b', 300));
            v
        }),
    ];
    for (inv, (qv, tv)) in cases.into_iter().enumerate() {
        frames.push(Frame {
            caller: actor,
            command: Command::Call {
                api: 0,
                grant,
                declared_slot: ag.declared_slot,
                approved_slot: ag.approved_slot,
                arguments: vec![Atom::Data],
            },
        });
        frames.push(Frame {
            caller: Owner::Adapter {
                grant,
                instance: 1,
                generation: 0,
                invocation: inv,
            },
            command: Command::Issue {
                handle: inv + 1,
                invocation: inv,
                declared_slot: ag.declared_slot,
                approved_slot: ag.approved_slot,
                request: make_req(qv, tv),
            },
        });
        frames.push(Frame {
            caller: Owner::Host,
            command: Command::Cancel { invocation: inv },
        });
    }
    let report = execute(
        &bundle.broker_policy,
        &bundle.broker_plans,
        1,
        0,
        &frames,
        200_000,
    );
    assert!(report.complete);
    assert!(matches!(
        report.observations[2],
        Observation::Dispatch { .. }
    ));
    assert_eq!(report.observations[5], Observation::Denied);
    assert!(matches!(
        report.observations[8],
        Observation::Dispatch { .. }
    ));

    let shell = strip_js_comments(&bundle.dom_shell_mjs);
    assert!(shell.contains("broker_lower_transport_request"));
    assert!(shell.contains("buildDirectCanonicalRequest("));
}

#[test]
fn pass4_item_4_preserve_explicit_empty_grant_tables_without_route_fallback() {
    let source = r#"
app "Pass4 Item4 Empty Grants" {
  layout main;
  actor main {
    state n: number = 0;
    view { <p>{n}</p> }
  }
}
"#;
    let pol = WodgetPolicy::from_json(
        r#"{"schema_version":3,"data":{},"capabilities":{},"records":{},"providers":{},"operations":{},"actors":{"main":{"reads":[],"uses":[]}}}"#,
    )
    .unwrap();
    let bundle = compile_wasm(source, &pol, Profile::Legacy, &unminified_options())
        .expect("compile zero-grant app");

    // Emitted manifest.json MUST explicitly serialize empty grant arrays (never omit them).
    let raw_manifest: Value = serde_json::from_str(&bundle.manifest_json).unwrap();
    assert_eq!(raw_manifest["broker_declared"], json!([]));
    assert_eq!(raw_manifest["broker_approved"], json!([]));
    assert_eq!(raw_manifest["actor_grants"], json!([]));

    let shell = strip_js_comments(&bundle.dom_shell_mjs);
    assert!(shell.contains("const hasExplicitGrants = Array.isArray(config.actor_grants)"));
    assert!(shell.contains("|| Array.isArray(config.broker_declared)"));
    assert!(shell.contains("|| Array.isArray(config.broker_approved)"));
    assert!(shell.contains("|| Number(config.schema_version) >= 2;"));
    assert!(shell.contains(
        "if (hasExplicitGrants) {\n      return actorGrantMap.get(`${actorId}:${opName}`) || null;"
    ));
    assert!(shell.contains("const declaredGrants = hasExplicitGrants\n      ? (Array.isArray(config.broker_declared) ? config.broker_declared : [])"));
    assert!(shell.contains("const approvedGrants = hasExplicitGrants\n      ? (Array.isArray(config.broker_approved) ? config.broker_approved : [])"));
}

#[test]
fn pass4_item_5_neutral_typed_completion_stream_eof_sha256_and_max_chunks_vs_max_items() {
    let source = r#"
app "Pass4 Item5 Neutral Stream Hash And Typed Completion" {
  layout main;
  capability mut_op mutation(text) -> text;
  capability feed_op stream(text) -> text;
  actor main {
    uses mut_op, feed_op;
    state out: text = "";
    action go() {
      let r = await mut_op("x");
      set out = r;
    }
    view { <button on:click={go()}>Go</button><p>{out}</p> }
  }
}
"#;
    let origin = "http://127.0.0.1:43405";
    let err_hash = sha256_hex(br#"{"err":"conflict"}"#);
    let stream_hash = sha256_hex(b"{\"v\":1}\n{\"v\":2}\n");
    let mut_plan = json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "mut-api",
        "destination": origin,
        "transport": {
            "origin": origin,
            "path": [{"kind":"literal","value":"mut"}],
            "query": {},
            "method": "POST",
            "headers": { "content-type": {"kind":"fixed","value":"application/json"} },
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 128,
            "response_bytes": 128,
            "deadline_ms": 2000,
            "evaluator": {
                "schema_version": 1,
                "rules": [
                    {"status":200,"body_sha256":null,"headers":{},"verdict":"applied","completion":{"tag":"ok","variant":null}},
                    {"status":409,"body_sha256":err_hash,"headers":{},"verdict":"not_applied","completion":{"tag":"failed","code":"conflict"}}
                ]
            }
        }
    });
    let stream_plan = json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "feed-api",
        "destination": origin,
        "transport": {
            "origin": origin,
            "path": [{"kind":"literal","value":"feed"}],
            "query": {},
            "method": "GET",
            "headers": {},
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 128,
            "response_bytes": 256,
            "deadline_ms": 4000,
            "stream": {
                "abi": "pn_stream1",
                "chunk_bytes": 64,
                "chunks": 2,
                "staging_bytes": 128
            },
            "evaluator": {
                "schema_version": 1,
                "rules": [
                    {
                        "status": 200,
                        "body_sha256": stream_hash,
                        "headers": { "content-type": "application/x-ndjson" },
                        "verdict": "applied",
                        "completion": { "tag": "end" }
                    }
                ]
            }
        }
    });
    let (inputs, _pkg_json, approval, policy, plans, _) = build_neutral_test_fixture(
        &[
            ("mut_op", "mutation", Some(origin), Some(mut_plan)),
            ("feed_op", "stream", Some(origin), Some(stream_plan)),
        ],
        Trust::ConfinedWasm,
    );
    let bundle = compile_wasm_neutral(
        source,
        &policy,
        Profile::Legacy,
        &inputs,
        &approval,
        &WasmEmitOptions {
            neutral_plans: plans,
            ..unminified_options()
        },
    )
    .expect("compile neutral stream body_sha256 app");

    let stream_slot = bundle.manifest.op_to_slot["feed_op"];
    let stream_route = &bundle.manifest.routes[stream_slot];
    assert_eq!(
        stream_route.stream_limits,
        Some(NeutralStreamLimits {
            max_chunks: 2,
            max_chunk_bytes: 64,
            max_items: Some(NeutralLimits::default().items),
            max_bytes: 256,
            staging_bytes: 128,
        })
    );
    assert_eq!(
        stream_route.neutral_responses[0].body_sha256.as_deref(),
        Some(stream_hash.as_str())
    );

    let shell = strip_js_comments(&bundle.dom_shell_mjs);
    // Non-stream neutral evaluation MUST run cap_on_response FIRST before evaluateNeutralResponse!
    let cap_on_resp_pos = shell
        .find("const onResp = callCapWasm2(capEx, 'cap_on_response', resp.status, rawBuf);")
        .expect("cap_on_response call");
    let eval_ok_pos = shell[cap_on_resp_pos..]
        .find("decideResponse(ef,route,resp,rawBuf,'ok',outText)")
        .expect("evaluateNeutralResponse for ok after cap_on_response");
    let eval_failed_pos = shell[cap_on_resp_pos..]
        .find("decideResponse(ef,route,resp,rawBuf,'failed',capCode)")
        .expect("evaluateNeutralResponse for failed after cap_on_response");
    assert!(eval_ok_pos > 0 && eval_failed_pos > eval_ok_pos);

    // Stream EOF evaluation MUST evaluate `body_sha256` + `'end'` BEFORE brokerReturn + completeStream!
    let eof_eval_pos = shell
        .find("const receipt=await decideResponse(ef,route,resp,allStreamBytes,'end');")
        .expect("stream EOF evaluateNeutralResponse");
    let complete_pos = shell[eof_eval_pos..]
        .find("completeStream(ef.id);")
        .expect("completeStream after EOF eval");
    assert!(complete_pos > 0);
    assert!(shell.contains("STREAM_CHUNKS_EXCEEDED"));
    assert!(shell.contains("STREAM_ITEMS_EXCEEDED"));
}

#[test]
fn pass5_finding_1_exact_neutral_request_and_response_header_byte_and_count_budgets() {
    let source = r#"
app "Pass5 Finding1 Exact Neutral Request And Response Budgets" {
  layout main;
  capability search_op query(text) -> text;
  capability mut_op mutation(text) -> text;
  actor main {
    uses search_op, mut_op;
    state out: text = "";
    action go() {
      await settled r = search_op("x");
      match (r) {
        Returned(v) => { set out = v; }
        Failed(_) => { set out = "failed"; }
        Unknown(_) => { set out = "unknown"; }
        Cancelled => { set out = "cancelled"; }
      }
    }
    action save() {
      let r = await mut_op("y");
      set out = r;
    }
    view { <button on:click={go()}>Go</button><button on:click={save()}>Save</button><p>{out}</p> }
  }
}
"#;
    let origin = "http://127.0.0.1:43501";
    let search_plan = json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "p5-api",
        "destination": origin,
        "transport": {
            "origin": origin,
            "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"p5"},{"kind":"literal","value":"search"}],
            "query": { "q": 64 },
            "method": "GET",
            "headers": {},
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 64,
            "response_bytes": 128,
            "deadline_ms": 2000,
            "evaluator": {
                "schema_version": 1,
                "rules": [
                    {"status":200,"body_sha256":null,"headers":{},"verdict":"applied","completion":{"tag":"ok","variant":null}}
                ]
            }
        }
    });
    let mut_plan = json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "p5-api",
        "destination": origin,
        "transport": {
            "origin": origin,
            "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"p5"},{"kind":"literal","value":"mut"}],
            "query": {},
            "method": "POST",
            "headers": { "content-type": {"kind":"fixed","value":"application/json"} },
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 128,
            "response_bytes": 128,
            "deadline_ms": 2000,
            "evaluator": {
                "schema_version": 1,
                "rules": [
                    {"status":200,"body_sha256":null,"headers":{},"verdict":"applied","completion":{"tag":"ok","variant":null}}
                ]
            }
        }
    });
    let (inputs, _pkg, approval, policy, plans, _) = build_neutral_test_fixture(
        &[
            ("search_op", "query", Some(origin), Some(search_plan)),
            ("mut_op", "mutation", Some(origin), Some(mut_plan)),
        ],
        Trust::ConfinedWasm,
    );
    let bundle = compile_wasm_neutral(
        source,
        &policy,
        Profile::Legacy,
        &inputs,
        &approval,
        &WasmEmitOptions {
            neutral_plans: plans,
            ..unminified_options()
        },
    )
    .expect("compile pass5 finding 1 bundle");

    let search_route = &bundle.manifest.routes[bundle.manifest.op_to_slot["search_op"]];
    assert_eq!(search_route.request_bytes, 64);
    assert_eq!(search_route.response_bytes, 128);
    assert_eq!(
        search_route.max_response_headers,
        Some(wodget::limits::provider_headers())
    );

    let full_shell = strip_js_comments(&wodget::backends::wasm::dom_shell::emit_all_unminified());
    // Request byte budget delegates to fetch-broker-wasm (`broker_check_request_budget`, value-oblivious).
    assert!(full_shell.contains("function checkRequestByteBudget(canonical, route)"));
    assert!(full_shell.contains("callBrokerTransport('broker_check_request_budget'"));
    assert_eq!(
        full_shell
            .matches("!checkRequestByteBudget(canonical, route)")
            .count(),
        3,
        "expected !checkRequestByteBudget(canonical, route) in runWasmCapability, runJsCapability, and runDirectBrokerFetch"
    );
    assert!(
        !full_shell.contains("checkRequestByteBudget(canonical.wireReq, route)"),
        "legacy wireReq-only request budget call must be removed"
    );

    // Response header count + header byte accounting + remainingBodyBytes subtraction delegated to fetch-broker-wasm.
    assert!(full_shell.contains("const DEFAULT_MAX_RESPONSE_HEADERS = 1024;"));
    assert!(full_shell.contains(
        "function measureResponseHeaders(resp, route, maxRespBytes = getRouteResponseLimit(route))"
    ));
    assert!(full_shell.contains("callBrokerTransport('broker_measure_response_headers'"));
    assert!(
        full_shell
            .matches("measureResponseHeaders(resp, route, maxRespBytes)")
            .count()
            >= 5,
        "measureResponseHeaders must run across wasm stream/buffered, js mediatedFetch, wire v2, and direct fetch paths"
    );
    assert!(
        !full_shell.contains("readBoundedResponseBytes(resp, getRouteResponseLimit(route))"),
        "raw getRouteResponseLimit body read without header subtraction must be eliminated"
    );
}

#[test]
fn pass5_finding_2_stream_browser_eof_requirement_and_native_chunk_staging_splitting() {
    let source = r#"
app "Pass5 Finding2 Stream EOF And Staging Splitting" {
  layout main;
  capability feed_op stream(text) -> text;
  actor main {
    uses feed_op;
    state out: text = "";
    resource feed: text = feed_op("");
    view { <p>{feed.status}</p> }
  }
}
"#;
    let origin = "http://127.0.0.1:43502";
    let stream_hash = sha256_hex(b"{\"v\":1}\n");
    let stream_plan = json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "feed-api",
        "destination": origin,
        "transport": {
            "origin": origin,
            "path": [{"kind":"literal","value":"feed"}],
            "query": {},
            "method": "GET",
            "headers": {},
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 128,
            "response_bytes": 256,
            "deadline_ms": 4000,
            "stream": {
                "abi": "pn_stream1",
                "chunk_bytes": 32,
                "chunks": 4,
                "staging_bytes": 96
            },
            "evaluator": {
                "schema_version": 1,
                "rules": [
                    {
                        "status": 200,
                        "body_sha256": stream_hash,
                        "headers": { "content-type": "application/x-ndjson" },
                        "verdict": "applied",
                        "completion": { "tag": "end" }
                    }
                ]
            }
        }
    });
    let (inputs, _pkg, approval, policy, plans, _) = build_neutral_test_fixture(
        &[("feed_op", "stream", Some(origin), Some(stream_plan))],
        Trust::ConfinedWasm,
    );
    let bundle = compile_wasm_neutral(
        source,
        &policy,
        Profile::Legacy,
        &inputs,
        &approval,
        &WasmEmitOptions {
            neutral_plans: plans,
            ..unminified_options()
        },
    )
    .expect("compile pass5 finding 2 bundle");

    let stream_route = &bundle.manifest.routes[bundle.manifest.op_to_slot["feed_op"]];
    assert_eq!(
        stream_route.stream_limits,
        Some(NeutralStreamLimits {
            max_chunks: 4,
            max_chunk_bytes: 32,
            max_items: Some(NeutralLimits::default().items),
            max_bytes: 256,
            staging_bytes: 96,
        })
    );

    let shell = strip_js_comments(&bundle.dom_shell_mjs);
    assert!(shell.contains("let readerDone = false;"));
    assert!(shell.contains("readerDone = true;"));
    assert!(shell.contains("if (!readerDone || streamOutcome !== 'eof')"));
    assert!(
        shell.contains("capability ended stream before browser EOF with unread bytes remaining")
    );
    assert!(shell.contains("STREAM_STAGING_EXCEEDED"));
    // Both browser input kinds pass through one slice loop. The browser
    // fixture checks identical results over the two physical transports.
    let stream = shell
        .split_once("async function readWasmStream(")
        .unwrap()
        .1;
    let reader = stream
        .split_once("async function runWasmSingle(")
        .unwrap()
        .0;
    assert!(reader.contains("await reader.read()"));
    assert!(reader.contains("await readBoundedResponseBytes(resp, remainingBodyBytes)"));
    assert!(reader.contains("bytes.subarray(off, end)"));
    assert!(reader.contains("reader.releaseLock()"));
}

#[test]
fn pass5_finding_3_strict_cap_on_response_failure_decoding_no_unavailable_fallback() {
    let shell = strip_js_comments(&wodget::backends::wasm::dom_shell::emit_all_unminified());
    assert!(shell.contains("function decodeStrictCapFailure(outBytes)"));
    assert!(shell.contains("typeof parsed.code !== 'string'"));
    assert!(shell.contains("parsed.code.length === 0"));
    assert!(shell.contains("const decoded = decodeStrictCapFailure(onErrResp.out);"));
    assert!(shell.contains("const decoded = decodeStrictCapFailure(onResp.out);"));
    assert!(shell.contains("malformed capability failure payload"));

    // Ensure malformed cap_on_response rc=3 fails closed BEFORE evaluateNeutralResponse on both paths.
    let err_decode_pos = shell
        .find("const decoded = decodeStrictCapFailure(onErrResp.out);")
        .expect("stream err decodeStrictCapFailure");
    let err_eval_pos = shell[err_decode_pos..]
        .find("decideResponse(ef,route,resp,errBuf,compKind,compPayload)")
        .expect("stream err evaluateNeutralResponse after strict decode");
    assert!(
        shell[err_decode_pos..err_decode_pos + err_eval_pos]
            .contains("malformed capability failure payload")
    );

    let buf_decode_pos = shell
        .find("const decoded = decodeStrictCapFailure(onResp.out);")
        .expect("buffered decodeStrictCapFailure");
    let buf_eval_pos = shell[buf_decode_pos..]
        .find("decideResponse(ef,route,resp,rawBuf,'failed',capCode)")
        .expect("buffered evaluateNeutralResponse after strict decode");
    assert!(
        shell[buf_decode_pos..buf_decode_pos + buf_eval_pos]
            .contains("malformed capability failure payload")
    );
}

fn wasm_stream_error_branch(shell: &str) -> &str {
    let (_, stream) = shell.split_once("async function runWasmStream(").unwrap();
    let (dispatch, handler) = stream
        .split_once("async function handleWasmStreamError(")
        .unwrap();
    let reject = dispatch
        .find("if (!resp.ok) return handleWasmStreamError(call, capEx, response)")
        .unwrap();
    assert!(reject < dispatch.find("evaluateNeutralStreamStart(").unwrap());
    let (failure, _) = handler
        .split_once("async function readWasmStream(")
        .unwrap();
    assert!(failure.contains("if (neutralEval) {"));
    failure
}

#[test]
fn pass6_finding_1_require_typed_failure_on_wasm_stream_non2xx_and_js_exception() {
    let shell = strip_js_comments(&wodget::backends::wasm::dom_shell::emit_all_unminified());

    // 1. WASM stream non-2xx neutral path must NOT synthesize httpRefusalCode/unavailable
    //    and MUST fail closed immediately if cap_on_response is not a function.
    let stream_err_block = wasm_stream_error_branch(&shell);
    assert!(
        !stream_err_block.contains("let compPayload = httpRefusalCode(resp.status)"),
        "WASM stream non-2xx neutral path must never synthesize httpRefusalCode fallback"
    );
    assert!(
        stream_err_block.contains("if (typeof capEx.cap_on_response !== 'function')"),
        "WASM stream non-2xx neutral path must check typeof capEx.cap_on_response !== 'function'"
    );
    assert!(
        stream_err_block
            .contains("stream capability missing cap_on_response for non-2xx neutral receipt"),
        "missing cap_on_response error message missing"
    );
    let missing_guard_pos = stream_err_block
        .find("if (typeof capEx.cap_on_response !== 'function')")
        .unwrap();
    let eval_pos = stream_err_block
        .find("decideResponse(ef,route,resp,errBuf,compKind,compPayload)")
        .unwrap();
    assert!(
        missing_guard_pos < eval_pos,
        "missing cap_on_response must fail closed BEFORE evaluateNeutralResponse"
    );

    // 2. Trusted-host JS exception path MUST require explicit non-null errCode matching
    //    the approved neutral completion rule (never accept errCode === null as refused).
    assert!(
        !shell.contains("errCode===null || confirmResponse("),
        "trusted-host JS catch block must never treat codeless exceptions as refused"
    );
    assert!(
        shell.contains("errCode!==null && confirmResponse(ef,lastNeutralEval,'failed',errCode)"),
        "trusted-host JS catch block must require explicit non-null matching errCode"
    );
}

#[test]
fn pass6_finding_2_non2xx_neutral_stream_enforces_staging_and_chunk_limits() {
    let shell = strip_js_comments(&wodget::backends::wasm::dom_shell::emit_all_unminified());

    assert!(
        shell.contains(
            "async function readBoundedStreamBytes(resp, remainingBodyBytes, streamLimits"
        ),
        "shared readBoundedStreamBytes helper missing"
    );
    let helper_start = shell
        .find("async function readBoundedStreamBytes(")
        .unwrap();
    let helper_end = shell[helper_start..]
        .find("async function readBoundedResponseBytes(")
        .expect("end of readBoundedStreamBytes");
    let helper_body = &shell[helper_start..helper_start + helper_end];
    assert!(helper_body.contains("STREAM_STAGING_EXCEEDED"));
    assert!(helper_body.contains("STREAM_CHUNKS_EXCEEDED"));
    assert!(helper_body.contains("RESPONSE_BUDGET_EXCEEDED"));
    assert!(helper_body.contains("resp.body.getReader"));
    assert!(helper_body.contains("resp.arrayBuffer()"));

    // Non-2xx neutral stream branch must read via readBoundedStreamBytes BEFORE cap_on_response & evaluateNeutralResponse.
    let stream_err_block = wasm_stream_error_branch(&shell);
    let bounded_pos = stream_err_block
        .find("await readBoundedStreamBytes(")
        .expect("readBoundedStreamBytes call in non-2xx neutral stream branch");
    let cap_resp_pos = stream_err_block
        .find("callCapWasm2(capEx, 'cap_on_response', resp.status, errBuf)")
        .expect("cap_on_response after readBoundedStreamBytes");
    let eval_pos = stream_err_block
        .find("decideResponse(ef,route,resp,errBuf,compKind,compPayload)")
        .expect("evaluateNeutralResponse after cap_on_response");
    assert!(bounded_pos < cap_resp_pos && cap_resp_pos < eval_pos);

    // runWasmCapability catch block must classify STREAM_STAGING_EXCEEDED & STREAM_CHUNKS_EXCEEDED
    // as budget (for queries/streams) while preserving unknown_completion on dispatched mutations.
    assert!(shell.contains("msg.includes('STREAM_STAGING_EXCEEDED')"));
    assert!(shell.contains("msg.includes('STREAM_CHUNKS_EXCEEDED')"));
}

#[test]
fn pass6_finding_3_wire_budget_compatibility_and_neutral_v2_uncapped_zero_limits() {
    // 1. Wire route with tight request_bytes=32, response_bytes=24, optional query param + PATCH body:
    //    RouteRule keeps exact wire_cfg.request_bytes=32 while broker Plan adds ONLY deterministic
    //    absent-optional-query + fixed-header overhead so broker admits valid Wire requests.
    let wire_src = r#"
app "Pass6 Wire Budget Compat" {
  layout main;
  record PatchBody { v: number; }
  record PatchIn { id: text; tag: option<text>; changes: patch<PatchBody>; }
  record PatchOut { ok: bool; }
  union PatchRes { Saved(PatchOut); Rejected; }
  capability patch_item mutation(PatchIn) -> PatchRes;
  actor main {
    uses patch_item;
    state done: bool = false;
    action save() {
      let r = await patch_item(PatchIn { id: "7", tag: null, changes: changes(PatchBody { v: 0 }, PatchBody { v: 1 }) });
      match (r) {
        Saved(o) => { set done = o.ok; }
        Rejected => { set done = false; }
      }
    }
    view { <button on:click={save()}>{done}</button> }
  }
}
"#;
    let wire_pol = WodgetPolicy::from_json(
        r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {
    "PatchBody": { "v": "number" },
    "PatchIn": { "id": "text", "tag": { "option": "text" }, "changes": { "patch": { "record": "PatchBody" } } },
    "PatchOut": { "ok": "bool" }
  },
  "unions": {
    "PatchRes": {
      "Saved": { "record": "PatchOut" },
      "Rejected": null
    }
  },
  "providers": {
    "patch_item": {
      "transport": "wire",
      "path": "/api/items/{id}",
      "configuration": {
        "schema_version": 2,
        "operation_id": "items.patch",
        "method": "PATCH",
        "parameters": [
          { "field": "id", "location": "path", "name": "id" },
          { "field": "tag", "location": "query", "name": "tag" }
        ],
        "body": { "field": "changes", "nonempty": true },
        "responses": [
          { "status": 200, "variant": "Saved", "body": "json", "effect": "applied" },
          { "status": 409, "variant": "Rejected", "body": "empty", "effect": "not_applied" }
        ],
        "request_bytes": 32,
        "response_bytes": 24
      }
    }
  },
  "operations": {
    "patch_item": { "kind": "mutation", "input": { "record": "PatchIn" }, "output": { "record": "PatchRes" }, "binding": "patch_item" }
  },
  "actors": { "main": { "reads": [], "uses": ["patch_item"] } }
}"#,
    )
    .unwrap();
    let wire_bundle = compile_wasm(wire_src, &wire_pol, Profile::Legacy, &unminified_options())
        .expect("compile pass6 wire budget compat app");
    let wire_route = &wire_bundle.manifest.routes[0];
    assert_eq!(wire_route.request_bytes, 32);
    assert_eq!(wire_route.response_bytes, 24);
    assert_eq!(wire_route.max_response_headers, None);
    // Broker overhead: optional query "tag" (3 + 1 = 4 B) + fixed "content-type: application/json" (12 + 16 = 28 B) = 32 B.
    assert_eq!(wire_route.plan.request_bytes, 64);
    assert_eq!(wire_bundle.broker_plans[0].request_bytes, 64);

    // Real Verus-verified broker trace admits valid Wire request whose fields+body=48 B > 32 B
    // while Wire's own pathname+search+body = 12 + 7 = 19 B <= 32 B!
    let ag = &wire_bundle.manifest.actor_grants[0];
    let grant = wire_bundle.broker_policy.declared[ag.declared_slot];
    let actor = Owner::Actor {
        actor: grant.actor,
        instance: 1,
        generation: 0,
    };
    let wire_req = Request {
        origin: wire_route.plan.origin,
        method: 3, // PATCH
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
                value: b"items".to_vec(),
            },
            Field {
                name: 2,
                channel: 0,
                value: b"7".to_vec(),
            },
            Field {
                name: 3,
                channel: 1,
                value: b"tag".to_vec(),
            },
            Field {
                name: 4,
                channel: 1,
                value: b"-".to_vec(),
            },
            Field {
                name: 5,
                channel: 2,
                value: b"content-type".to_vec(),
            },
            Field {
                name: 6,
                channel: 2,
                value: b"application/json".to_vec(),
            },
        ],
        has_body: true,
        body: br#"{"v":1}"#.to_vec(),
    };
    let frames = vec![
        Frame {
            caller: actor,
            command: Command::Enter,
        },
        Frame {
            caller: actor,
            command: Command::Call {
                api: 0,
                grant,
                declared_slot: ag.declared_slot,
                approved_slot: ag.approved_slot,
                arguments: vec![Atom::Data],
            },
        },
        Frame {
            caller: Owner::Adapter {
                grant,
                instance: 1,
                generation: 0,
                invocation: 0,
            },
            command: Command::Issue {
                handle: 1,
                invocation: 0,
                declared_slot: ag.declared_slot,
                approved_slot: ag.approved_slot,
                request: wire_req,
            },
        },
    ];
    let report = execute(
        &wire_bundle.broker_policy,
        &wire_bundle.broker_plans,
        1,
        0,
        &frames,
        100_000,
    );
    assert!(report.complete);
    assert!(
        matches!(report.observations[2], Observation::Dispatch { .. }),
        "valid Wire request with tight request_bytes=32 must be admitted by broker: {:?}",
        report.observations
    );

    // 2. Neutral revision-2 buffered plan with uncapped request_bytes=0, response_bytes=0:
    //    RouteRule preserves 0 (uncapped in dom-shell) while broker Plan uses u32::MAX ceiling!
    let v2_src = r#"
app "Pass6 Neutral V2 Uncapped" {
  layout main;
  capability fetch_v2 query(text) -> text;
  actor main {
    uses fetch_v2;
    resource r: text = fetch_v2("ok");
    view { <p>{value_or(r.data, "")}</p> }
  }
}
"#;
    let origin = "http://127.0.0.1:43603";
    let v2_plan = json!({
        "schema_version": 2,
        "family": "transport",
        "audience": "v2-api",
        "destination": origin,
        "transport": {
            "origin": origin,
            "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"v2"}],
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
                    {"status":200,"body_sha256":null,"headers":{},"verdict":"applied","completion":{"tag":"ok","variant":null}}
                ]
            }
        }
    });
    let checked_v2_plan =
        neutral_plans::parse(&v2_plan.to_string()).expect("parse rev-2 neutral plan");
    let v2_plan_digest = checked_v2_plan.digest().to_owned();
    let inv_plan = neutral_plans::parse(
        r#"{"schema_version":1,"family":"invocation","audience":"current_invocation","destination":"host:invocation"}"#,
    )
    .unwrap();
    let inv_digest = inv_plan.digest().to_owned();
    let v2_ports = json!([
        {"id":"pn.identity","direction":"ingress","family":"identity","schema":{"kind":"text"}},
        {"id":"pn.completion","direction":"ingress","family":"completion","schema":{"kind":"bool"}},
        {"id":"request","direction":"egress","family":"transport","schema":{"kind":"text"}},
        {"id":"response","direction":"ingress","family":"transport","schema":{"kind":"text"}}
    ]);
    let v2_grants = json!({
        "pn.identity": {"direction":"ingress","family":"identity","audience":"current_invocation","destination":"host:invocation","plan_digest":&inv_digest},
        "pn.completion": {"direction":"ingress","family":"completion","audience":"current_invocation","destination":"host:invocation","plan_digest":&inv_digest},
        "request": {"direction":"egress","family":"transport","audience":"v2-api","destination":origin,"plan_digest":&v2_plan_digest},
        "response": {"direction":"ingress","family":"transport","audience":"v2-api","destination":origin,"plan_digest":&v2_plan_digest}
    });
    let v2_limits = NeutralLimits {
        bytes: 0,
        nodes: 0,
        depth: 8,
        items: 0,
    };
    let v2_contract: NeutralContract = serde_json::from_value(json!({
        "schema_version": 2,
        "abi": "pn2",
        "codec": "pn_value1",
        "schemas": {},
        "operations": {
            "fetch_v2": {
                "kind": "query",
                "input": {"kind":"text"},
                "output": {"kind":"text"},
                "ports": v2_ports,
                "limits": v2_limits,
                "errors": "host_failure1",
                "retry": "no_automatic_retry"
            }
        }
    }))
    .unwrap();
    let checked_v2_contract = neutral_contract::validate(v2_contract.clone()).unwrap();
    let v2_contract_digest = checked_v2_contract.digest();
    let dummy_digest = "a".repeat(64);
    let v2_manifest: NeutralManifest = serde_json::from_value(json!({
        "schema_version": 1,
        "id": "v2.wasm_cap",
        "abi": "pn2",
        "codec": "pn_value1",
        "delivery": Delivery::Runtime,
        "trust": Trust::ConfinedWasm,
        "instance_scope": "invocation",
        "implementation_digest": &dummy_digest,
        "source_digest": &dummy_digest,
        "allowed_imports": [],
        "configuration": {
            "contract_digest": &v2_contract_digest,
            "schema": {"kind":"bool"},
            "custody": "browser",
            "value": {"tag":"bool","value":false}
        },
        "exports": {
            "fetch_v2": {
                "contract_digest": &v2_contract_digest,
                "operation": "fetch_v2",
                "ports": v2_grants
            }
        }
    }))
    .unwrap();
    let checked_v2_binding = neutral_binding::validate(
        v2_manifest.clone(),
        &BTreeMap::from([(v2_contract_digest.clone(), checked_v2_contract)]),
    )
    .unwrap();
    let v2_inputs = NeutralInputs::validate(NeutralPackage {
        schema_version: 1,
        contracts: BTreeMap::from([(v2_contract_digest.clone(), v2_contract)]),
        bindings: BTreeMap::from([("v2.wasm_cap".into(), v2_manifest)]),
    })
    .unwrap();
    let v2_approval: boundary::Policy = serde_json::from_value(json!({
        "schema_version": 2,
        "bindings": {
            "v2.wasm_cap": {
                "digest": checked_v2_binding.digest(),
                "delivery": Delivery::Runtime,
                "trust": Trust::ConfinedWasm,
                "exports": {
                    "fetch_v2": {
                        "contract_digest": &v2_contract_digest,
                        "operation": "fetch_v2",
                        "kind": "query",
                        "limits": v2_limits,
                        "ports": v2_grants
                    }
                }
            }
        },
        "actors": { "main": { "fetch_v2": { "binding": "v2.wasm_cap", "export": "fetch_v2" } } }
    }))
    .unwrap();
    let v2_pol = WodgetPolicy::from_value(json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "records": {},
        "actors": { "main": { "reads": [], "uses": ["fetch_v2"] } },
        "operations": {
            "fetch_v2": { "kind": "query", "input": "text", "output": "text", "binding": "fetch_v2" }
        },
        "providers": {
            "fetch_v2": { "transport": "neutral", "configuration": { "binding": "v2.wasm_cap", "export": "fetch_v2" } }
        }
    }))
    .unwrap();
    let v2_bundle = compile_wasm_neutral(
        v2_src,
        &v2_pol,
        Profile::Legacy,
        &v2_inputs,
        &v2_approval,
        &WasmEmitOptions {
            neutral_plans: BTreeMap::from([(v2_plan_digest, checked_v2_plan)]),
            ..unminified_options()
        },
    )
    .expect("compile pass6 rev-2 uncapped neutral bundle");

    let v2_route = &v2_bundle.manifest.routes[0];
    assert_eq!(v2_route.request_bytes, 0);
    assert_eq!(v2_route.response_bytes, 0);
    assert_eq!(v2_route.plan.request_bytes, u32::MAX as usize);
    assert_eq!(v2_bundle.broker_plans[0].request_bytes, u32::MAX as usize);
    assert_eq!(
        v2_route.max_response_headers,
        Some(wodget::limits::provider_headers())
    );

    // Real Verus-verified broker trace admits request against rev-2 uncapped neutral plan!
    let v2_ag = &v2_bundle.manifest.actor_grants[0];
    let v2_grant = v2_bundle.broker_policy.declared[v2_ag.declared_slot];
    let v2_actor = Owner::Actor {
        actor: v2_grant.actor,
        instance: 1,
        generation: 0,
    };
    let v2_req = Request {
        origin: v2_route.plan.origin,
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
                value: b"v2".to_vec(),
            },
        ],
        has_body: false,
        body: vec![],
    };
    let v2_frames = vec![
        Frame {
            caller: v2_actor,
            command: Command::Enter,
        },
        Frame {
            caller: v2_actor,
            command: Command::Call {
                api: 0,
                grant: v2_grant,
                declared_slot: v2_ag.declared_slot,
                approved_slot: v2_ag.approved_slot,
                arguments: vec![Atom::Data],
            },
        },
        Frame {
            caller: Owner::Adapter {
                grant: v2_grant,
                instance: 1,
                generation: 0,
                invocation: 0,
            },
            command: Command::Issue {
                handle: 1,
                invocation: 0,
                declared_slot: v2_ag.declared_slot,
                approved_slot: v2_ag.approved_slot,
                request: v2_req,
            },
        },
    ];
    let v2_report = execute(
        &v2_bundle.broker_policy,
        &v2_bundle.broker_plans,
        1,
        0,
        &v2_frames,
        100_000,
    );
    assert!(v2_report.complete);
    assert!(
        matches!(v2_report.observations[2], Observation::Dispatch { .. }),
        "rev-2 uncapped neutral plan (request_bytes=0) must admit request in broker: {:?}",
        v2_report.observations
    );

    // 3. dom-shell.mjs delegates Wire/Neutral request & response budget accounting to fetch-broker-wasm
    //    while retaining rev-2 neutral zero-uncapped response limit calculation.
    let shell = strip_js_comments(&wodget::backends::wasm::dom_shell::emit_all_unminified());
    assert!(shell.contains("callBrokerTransport('broker_check_request_budget'"));
    assert!(shell.contains("callBrokerTransport('broker_measure_response_headers'"));
    assert!(shell.contains("route.transport === 'neutral' && !route.local_only && !route.stream_limits && route.response_bytes === 0"));
}

#[test]
fn pass7_finding_1_reject_neutral_plan_with_credential_headers() {
    let src = r#"
app "Pass7 Credential Headers Reject" {
  layout main;
  capability fetch_secret query(text) -> text;
  actor main {
    uses fetch_secret;
    resource r: text = fetch_secret("ok");
    view { <p>{value_or(r.data, "")}</p> }
  }
}
"#;
    let origin = "http://127.0.0.1:43701";
    let plan_json = json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "secret-api",
        "destination": origin,
        "transport": {
            "origin": origin,
            "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"secret"}],
            "query": {},
            "method": "GET",
            "headers": {},
            "credential_headers": {
                "authorization": 128,
                "x-api-key": 64
            },
            "credentials": "omit",
            "request_bytes": 512,
            "response_bytes": 512,
            "deadline_ms": 5000,
            "evaluator": {
                "schema_version": 1,
                "rules": [
                    {"status":200,"body_sha256":null,"headers":{},"verdict":"applied","completion":{"tag":"ok","variant":null}}
                ]
            }
        }
    });
    let checked_plan = neutral_plans::parse(&plan_json.to_string())
        .expect("parse neutral plan with credential_headers");
    let plan_digest = checked_plan.digest().to_owned();
    let inv_plan = neutral_plans::parse(
        r#"{"schema_version":1,"family":"invocation","audience":"current_invocation","destination":"host:invocation"}"#,
    )
    .unwrap();
    let inv_digest = inv_plan.digest().to_owned();
    let ports = json!([
        {"id":"pn.identity","direction":"ingress","family":"identity","schema":{"kind":"text"}},
        {"id":"pn.completion","direction":"ingress","family":"completion","schema":{"kind":"bool"}},
        {"id":"request","direction":"egress","family":"transport","schema":{"kind":"text"}},
        {"id":"response","direction":"ingress","family":"transport","schema":{"kind":"text"}}
    ]);
    let grants = json!({
        "pn.identity": {"direction":"ingress","family":"identity","audience":"current_invocation","destination":"host:invocation","plan_digest":&inv_digest},
        "pn.completion": {"direction":"ingress","family":"completion","audience":"current_invocation","destination":"host:invocation","plan_digest":&inv_digest},
        "request": {"direction":"egress","family":"transport","audience":"secret-api","destination":origin,"plan_digest":&plan_digest},
        "response": {"direction":"ingress","family":"transport","audience":"secret-api","destination":origin,"plan_digest":&plan_digest}
    });
    let contract: NeutralContract = serde_json::from_value(json!({
        "schema_version": 1,
        "abi": "pn2",
        "codec": "pn_value1",
        "schemas": {},
        "operations": {
            "fetch_secret": {
                "kind": "query",
                "input": {"kind":"text"},
                "output": {"kind":"text"},
                "ports": ports,
                "limits": NeutralLimits::default(),
                "errors": "host_failure1",
                "retry": "no_automatic_retry"
            }
        }
    }))
    .unwrap();
    let checked_contract = neutral_contract::validate(contract.clone()).unwrap();
    let contract_digest = checked_contract.digest();
    let dummy_digest = "c".repeat(64);
    let manifest: NeutralManifest = serde_json::from_value(json!({
        "schema_version": 1,
        "id": "p7.secret_cap",
        "abi": "pn2",
        "codec": "pn_value1",
        "delivery": Delivery::Runtime,
        "trust": Trust::ConfinedWasm,
        "instance_scope": "invocation",
        "implementation_digest": &dummy_digest,
        "source_digest": &dummy_digest,
        "allowed_imports": [],
        "configuration": {
            "contract_digest": &contract_digest,
            "schema": {"kind":"bool"},
            "custody": "browser",
            "value": {"tag":"bool","value":false}
        },
        "exports": {
            "fetch_secret": {
                "contract_digest": &contract_digest,
                "operation": "fetch_secret",
                "ports": grants
            }
        }
    }))
    .unwrap();
    let checked_binding = neutral_binding::validate(
        manifest.clone(),
        &BTreeMap::from([(contract_digest.clone(), checked_contract)]),
    )
    .unwrap();
    let inputs = NeutralInputs::validate(NeutralPackage {
        schema_version: 1,
        contracts: BTreeMap::from([(contract_digest.clone(), contract)]),
        bindings: BTreeMap::from([("p7.secret_cap".into(), manifest)]),
    })
    .unwrap();
    let approval: boundary::Policy = serde_json::from_value(json!({
        "schema_version": 2,
        "bindings": {
            "p7.secret_cap": {
                "digest": checked_binding.digest(),
                "delivery": Delivery::Runtime,
                "trust": Trust::ConfinedWasm,
                "exports": {
                    "fetch_secret": {
                        "contract_digest": &contract_digest,
                        "operation": "fetch_secret",
                        "kind": "query",
                        "limits": NeutralLimits::default(),
                        "ports": grants
                    }
                }
            }
        },
        "actors": { "main": { "fetch_secret": { "binding": "p7.secret_cap", "export": "fetch_secret" } } }
    }))
    .unwrap();
    let pol = WodgetPolicy::from_value(json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "records": {},
        "actors": { "main": { "reads": [], "uses": ["fetch_secret"] } },
        "operations": {
            "fetch_secret": { "kind": "query", "input": "text", "output": "text", "binding": "fetch_secret" }
        },
        "providers": {
            "fetch_secret": { "transport": "neutral", "configuration": { "binding": "p7.secret_cap", "export": "fetch_secret" } }
        }
    }))
    .unwrap();
    let bundle = compile_wasm_neutral(
        src,
        &pol,
        Profile::Legacy,
        &inputs,
        &approval,
        &WasmEmitOptions {
            neutral_plans: BTreeMap::from([(plan_digest.clone(), checked_plan)]),
            ..unminified_options()
        },
    )
    .expect("valid neutral plan with credential_headers must now be admitted into WASM bundle");

    // 1. Manifest admits normalized lowercase credential_headers (names + max_bytes only, NEVER values)
    //    and keeps broker Plan.fields free of credential headers.
    let slot = bundle.manifest.op_to_slot["fetch_secret"];
    let route = &bundle.manifest.routes[slot];
    assert_eq!(route.plan_digest.as_deref(), Some(plan_digest.as_str()));
    assert_eq!(
        route.credential_headers,
        BTreeMap::from([
            ("authorization".to_owned(), 128),
            ("x-api-key".to_owned(), 64)
        ])
    );
    assert!(
        !route
            .plan
            .fields
            .iter()
            .any(|f| f.channel == 2
                && matches!(f.fixed.as_deref(), Some("authorization" | "x-api-key"))),
        "credential headers must never be emitted into broker Plan.fields"
    );

    // 2. Forbidden or conflicting credential headers are still rejected fail-closed at neutral plan validation.
    for bad_plan in [
        json!({
            "schema_version": 1,
            "family": "transport",
            "audience": "secret-api",
            "destination": origin,
            "transport": {
                "origin": origin,
                "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"secret"}],
                "query": {},
                "method": "GET",
                "headers": {},
                "credential_headers": { "cookie": 64 },
                "credentials": "omit",
                "request_bytes": 512,
                "response_bytes": 512,
                "deadline_ms": 5000,
                "evaluator": { "schema_version": 1, "rules": [{"status":200,"body_sha256":null,"headers":{},"verdict":"applied","completion":{"tag":"ok","variant":null}}] }
            }
        }),
        json!({
            "schema_version": 1,
            "family": "transport",
            "audience": "secret-api",
            "destination": origin,
            "transport": {
                "origin": origin,
                "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"secret"}],
                "query": {},
                "method": "GET",
                "headers": { "x-api-key": { "kind": "fixed", "value": "public" } },
                "credential_headers": { "x-api-key": 64 },
                "credentials": "omit",
                "request_bytes": 512,
                "response_bytes": 512,
                "deadline_ms": 5000,
                "evaluator": { "schema_version": 1, "rules": [{"status":200,"body_sha256":null,"headers":{},"verdict":"applied","completion":{"tag":"ok","variant":null}}] }
            }
        }),
    ] {
        assert!(
            neutral_plans::parse(&bad_plan.to_string()).is_err(),
            "forbidden or conflicting credential header plan must fail validation"
        );
    }

    // 3. Emitted dom-shell.mjs enforces host credential acquisition, override/missing/undeclared/
    //    duplicate/oversized/origin validation, and injects ONLY after brokerIssue and before baseFetch.
    let shell = strip_js_comments(&wodget::backends::wasm::dom_shell::emit_all_unminified());
    for needle in [
        "function checkProviderCredentialHeaderOverride(canonical, route)",
        "async function resolveAndInjectCredentialHeaders(ef, route, canonical, signal, isLive)",
        "CREDENTIAL_HEADER_OVERRIDE",
        "CREDENTIAL_ORIGIN_MISMATCH",
        "CREDENTIAL_MISSING",
        "CREDENTIAL_UNDECLARED_HEADER",
        "CREDENTIAL_DUPLICATE_HEADER",
        "CREDENTIAL_HEADER_CONFLICT",
        "CREDENTIAL_INVALID_VALUE",
        "CREDENTIAL_HEADER_TOO_LARGE",
        "REQUEST_BUDGET_EXCEEDED: request including host credential headers exceeds route request_bytes",
        "hostGetCredentials",
        "hostCredentialsInput",
    ] {
        assert!(
            shell.contains(needle),
            "dom-shell.mjs missing Sec. 3 credential enforcement `{needle}`"
        );
    }
    // Verify ordering in all three paths: override check < brokerIssue < resolveAndInjectCredentialHeaders < baseFetch.
    for (label, start_marker, end_marker) in [
        (
            "runWasmCapability",
            "async function runWasmCapability(",
            "function brokerCheckData(",
        ),
        (
            "runJsCapability",
            "async function runJsCapability(",
            "function buildCanonicalCapRequest(",
        ),
        (
            "runDirectBrokerFetch",
            "async function runDirectBrokerFetch(",
            "async function runHostOp(",
        ),
    ] {
        let start = shell.find(start_marker).expect(label);
        let end = shell[start..]
            .find(end_marker)
            .unwrap_or(shell.len() - start);
        let body = &shell[start..start + end];
        let ov_pos = body
            .find("checkProviderCredentialHeaderOverride(")
            .expect(label);
        let issue_pos = body
            .find("brokerIssue(opened, canonical.wireReq)")
            .expect(label);
        let inject_pos = body
            .find("await resolveAndInjectCredentialHeaders(")
            .expect(label);
        let fetch_pos = body
            .find("await baseFetch(canonical.url, outboundInit)")
            .expect(label);
        assert!(
            ov_pos < issue_pos && issue_pos < inject_pos && inject_pos < fetch_pos,
            "{label}: expected override({ov_pos}) < brokerIssue({issue_pos}) < resolveAndInjectCredentialHeaders({inject_pos}) < baseFetch({fetch_pos})"
        );
    }
}

#[test]
fn pass7_finding_2_stream_cap_on_chunk_before_dispatch_and_js_stream_bounds() {
    let shell = strip_js_comments(&wodget::backends::wasm::dom_shell::emit_all_unminified());

    // 1. In runWasmCapability, isActorStream and usesStreamTransport MUST be separated and
    //    ABI exports MUST be checked BEFORE cap_start, brokerIssue, and baseFetch; post-fetch
    //    actor stream branch must unconditionally enter `if (isActorStream)` without a buffered
    //    fallback when cap_on_chunk is absent.
    let wasm_cap_start = shell
        .find("async function runWasmCapability(")
        .expect("runWasmCapability");
    let wasm_cap_end = shell[wasm_cap_start..]
        .find("function brokerCheckData(")
        .expect("end of runWasmCapability");
    let wasm_cap = &shell[wasm_cap_start..wasm_cap_start + wasm_cap_end];

    let is_actor_stream_pos = wasm_cap
        .find("const isActorStream = ef.opKind === 2;")
        .expect("isActorStream derived strictly from ef.opKind === 2");
    let uses_stream_pos = wasm_cap
        .find("Boolean(route && (route.ndjson || route.stream_limits))")
        .expect("usesStreamTransport checks route.ndjson || route.stream_limits");
    let cap_on_chunk_guard_pos = wasm_cap
        .find("if (isActorStream && typeof capEx.cap_on_chunk !== 'function')")
        .expect("pre-dispatch cap_on_chunk guard for actor streams");
    let single_stream_guard_pos = wasm_cap
        .find("if (!isActorStream && usesStreamTransport")
        .expect("pre-dispatch single-result streaming transport guard");
    let cap_start_pos = wasm_cap
        .find("callCapWasm2(capEx, 'cap_start'")
        .expect("cap_start call");
    let broker_issue_pos = wasm_cap
        .find("brokerIssue(opened, canonical.wireReq)")
        .expect("brokerIssue call");
    let base_fetch_pos = wasm_cap
        .find("await baseFetch(canonical.url, outboundInit)")
        .expect("baseFetch call");
    assert!(
        is_actor_stream_pos < uses_stream_pos
            && uses_stream_pos < cap_on_chunk_guard_pos
            && cap_on_chunk_guard_pos < single_stream_guard_pos
            && single_stream_guard_pos < cap_start_pos
            && cap_start_pos < broker_issue_pos
            && broker_issue_pos < base_fetch_pos,
        "stream ABI exports MUST be enforced before cap_start, brokerIssue, and baseFetch"
    );
    assert!(
        wasm_cap.contains(
            "deliverError(ef.id, 'protocol', 'stream operation requires cap_on_chunk export')"
        ),
        "missing pre-dispatch cap_on_chunk protocol error"
    );
    assert!(
        !wasm_cap.contains("if (isStream && typeof capEx.cap_on_chunk === 'function')"),
        "post-fetch stream branch must not allow buffered fallback when cap_on_chunk is absent"
    );
    assert!(
        wasm_cap.contains("if (isActorStream) {"),
        "post-fetch actor stream branch must unconditionally enter on isActorStream"
    );
    assert!(
        wasm_cap.contains("if (usesStreamTransport) {"),
        "non-stream actor op over streaming transport must enter bounded single-result branch"
    );

    // 2. In runJsCapability mediatedFetch, stream_limits MUST route through readBoundedStreamBytes
    //    and classify STREAM_STAGING_EXCEEDED / STREAM_CHUNKS_EXCEEDED as budgetFailure/budget.
    let js_cap_start = shell
        .find("async function runJsCapability(")
        .expect("runJsCapability");
    let js_cap_end = shell[js_cap_start..]
        .find("async function runHostOp(")
        .or_else(|| shell[js_cap_start..].find("function runHostOp("))
        .expect("end of runJsCapability");
    let js_cap = &shell[js_cap_start..js_cap_start + js_cap_end];

    assert!(
        js_cap.contains(
            "const streamLimits = route && route.stream_limits ? route.stream_limits : null;"
        ),
        "runJsCapability must inspect route.stream_limits"
    );
    assert!(
        js_cap.contains(
            "if (streamLimits) {\n            const streamRead = await readBoundedStreamBytes("
        ),
        "runJsCapability mediatedFetch must read stream responses via readBoundedStreamBytes"
    );
    assert!(
        js_cap.contains("readMsg.includes('STREAM_STAGING_EXCEEDED')"),
        "runJsCapability mediatedFetch must record budgetFailure on STREAM_STAGING_EXCEEDED"
    );
    assert!(
        js_cap.contains("readMsg.includes('STREAM_CHUNKS_EXCEEDED')"),
        "runJsCapability mediatedFetch must record budgetFailure on STREAM_CHUNKS_EXCEEDED"
    );
}

#[test]
fn pass7_finding_3_trusted_host_js_catch_keeps_dispatched_mutation_unknown_over_broker_denied() {
    let shell = strip_js_comments(&wodget::backends::wasm::dom_shell::emit_all_unminified());
    let js_cap_start = shell
        .find("async function runJsCapability(")
        .expect("runJsCapability");
    let js_cap_end = shell[js_cap_start..]
        .find("async function runHostOp(")
        .or_else(|| shell[js_cap_start..].find("function runHostOp("))
        .expect("end of runJsCapability");
    let js_cap = &shell[js_cap_start..js_cap_start + js_cap_end];

    let catch_start = js_cap.rfind("} catch (err) {").expect("outer catch block");
    let catch_block = &js_cap[catch_start..];
    let unknown_pos = catch_block
        .find("const code = (isMutation && dispatched && !refused)\n        ? 'unknown_completion'")
        .expect("unknown_completion check first in runJsCapability catch");
    let denied_pos = catch_block
        .find("msg.includes('WASM_BROKER_DENIED')\n          ? 'denied'")
        .expect("WASM_BROKER_DENIED check after unknown_completion");
    assert!(
        unknown_pos < denied_pos,
        "post-dispatch mutation unknown_completion MUST precede WASM_BROKER_DENIED -> denied mapping"
    );
}

#[test]
fn pass7_finding_4_wire_and_neutral_dynamic_path_and_wire_query_remove_256_ceiling() {
    // 1. Wire GET with dynamic path segment `{id}` and query parameter `q`, request_bytes = 2048:
    //    Both path segment and query value max_bytes must be 2048 (NOT 256), and a 320-byte
    //    path segment + 320-byte query value must pass the Verus-verified broker!
    let wire_src = r#"
app "Pass7 Wire Long Param" {
  layout main;
  record GetIn { id: text; q: text; opt: option<text>; }
  record GetOut { ok: bool; }
  capability fetch_item query(GetIn) -> GetOut;
  actor main {
    uses fetch_item;
    resource r: GetOut = fetch_item(GetIn { id: "a", q: "b", opt: null });
    view { <p>{value_or(r.data, GetOut { ok: false }).ok}</p> }
  }
}
"#;
    let wire_pol = WodgetPolicy::from_json(
        r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {
    "GetIn": { "id": "text", "q": "text", "opt": { "option": "text" } },
    "GetOut": { "ok": "bool" }
  },
  "providers": {
    "fetch_item": {
      "transport": "wire",
      "path": "/api/items/{id}",
      "configuration": {
        "schema_version": 1,
        "operation_id": "items.get",
        "method": "GET",
        "parameters": [
          { "field": "id", "location": "path", "name": "id" },
          { "field": "q", "location": "query", "name": "q" },
          { "field": "opt", "location": "query", "name": "opt" }
        ],
        "request_bytes": 2048,
        "response_bytes": 512
      }
    }
  },
  "operations": {
    "fetch_item": { "kind": "query", "input": { "record": "GetIn" }, "output": { "record": "GetOut" }, "binding": "fetch_item" }
  },
  "actors": { "main": { "reads": [], "uses": ["fetch_item"] } }
}"#,
    )
    .unwrap();
    let wire_bundle = compile_wasm(wire_src, &wire_pol, Profile::Legacy, &unminified_options())
        .expect("compile pass7 wire long param app");
    let wire_route = &wire_bundle.manifest.routes[0];
    assert_eq!(wire_route.query_params.len(), 2);
    assert_eq!(wire_route.query_params[0].name, "q");
    assert_eq!(wire_route.query_params[0].max_bytes, 2048);
    assert_eq!(wire_route.query_params[1].name, "opt");
    assert_eq!(wire_route.query_params[1].max_bytes, 2048);
    // Field 2 is dynamic path segment `{id}`
    assert_eq!(wire_route.plan.fields[2].channel, 0);
    assert_eq!(wire_route.plan.fields[2].fixed, None);
    assert_eq!(wire_route.plan.fields[2].max_bytes, 2048);
    assert_eq!(wire_bundle.broker_plans[0].fields[2].max_bytes, 2048);
    // Field 4 is required query value `q`, field 6 is optional query value `opt` (+1 presence prefix)
    assert_eq!(wire_bundle.broker_plans[0].fields[4].max_bytes, 2048);
    assert_eq!(wire_bundle.broker_plans[0].fields[6].max_bytes, 2049);

    let ag = &wire_bundle.manifest.actor_grants[0];
    let grant = wire_bundle.broker_policy.declared[ag.declared_slot];
    let actor = Owner::Actor {
        actor: grant.actor,
        instance: 1,
        generation: 0,
    };
    let long_id = vec![b'p'; 320];
    let long_q = vec![b'q'; 320];
    let wire_req = Request {
        origin: wire_route.plan.origin,
        method: 0, // GET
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
                value: b"items".to_vec(),
            },
            Field {
                name: 2,
                channel: 0,
                value: long_id,
            },
            Field {
                name: 3,
                channel: 1,
                value: b"q".to_vec(),
            },
            Field {
                name: 4,
                channel: 1,
                value: long_q,
            },
            Field {
                name: 5,
                channel: 1,
                value: b"opt".to_vec(),
            },
            Field {
                name: 6,
                channel: 1,
                value: b"-".to_vec(),
            },
        ],
        has_body: false,
        body: vec![],
    };
    let frames = vec![
        Frame {
            caller: actor,
            command: Command::Enter,
        },
        Frame {
            caller: actor,
            command: Command::Call {
                api: 0,
                grant,
                declared_slot: ag.declared_slot,
                approved_slot: ag.approved_slot,
                arguments: vec![Atom::Data],
            },
        },
        Frame {
            caller: Owner::Adapter {
                grant,
                instance: 1,
                generation: 0,
                invocation: 0,
            },
            command: Command::Issue {
                handle: 1,
                invocation: 0,
                declared_slot: ag.declared_slot,
                approved_slot: ag.approved_slot,
                request: wire_req,
            },
        },
    ];
    let report = execute(
        &wire_bundle.broker_policy,
        &wire_bundle.broker_plans,
        1,
        0,
        &frames,
        100_000,
    );
    assert!(report.complete);
    assert!(
        matches!(report.observations[2], Observation::Dispatch { .. }),
        "Wire route with 320B path segment and 320B query value must be admitted by broker: {:?}",
        report.observations
    );

    // 2. Neutral route with dynamic path parameter `{slug}`:
    //    Bounded request_bytes=2048 -> dynamic path max_bytes=2048 (NOT 256);
    //    Bounded request_bytes=8192 -> capped at provider_path_value_bytes() = 4096;
    //    Rev-2 uncapped request_bytes=0 -> capped at provider_path_value_bytes() = 4096!
    let neutral_src = r#"
app "Pass7 Neutral Dynamic Path" {
  layout main;
  capability fetch_slug query(text) -> text;
  actor main {
    uses fetch_slug;
    resource r: text = fetch_slug("ok");
    view { <p>{value_or(r.data, "")}</p> }
  }
}
"#;
    let origin = "http://127.0.0.1:43704";
    let max_path_val = wodget::limits::provider_path_value_bytes();
    assert_eq!(max_path_val, 4096);
    for (rev, req_bytes, expected_seg_max) in [
        (1u32, 2048usize, 2048usize),
        (1u32, 8192usize, max_path_val),
        (2u32, 0usize, max_path_val),
    ] {
        let plan_json = json!({
            "schema_version": rev,
            "family": "transport",
            "audience": "slug-api",
            "destination": origin,
            "transport": {
                "origin": origin,
                "path": [{"kind":"literal","value":"api"},{"kind":"parameter","name":"slug"}],
                "query": {},
                "method": "GET",
                "headers": {},
                "credential_headers": {},
                "credentials": "omit",
                "request_bytes": req_bytes,
                "response_bytes": if rev == 2 { 0 } else { 1024 },
                "deadline_ms": 5000,
                "evaluator": {
                    "schema_version": 1,
                    "rules": [
                        {"status":200,"body_sha256":null,"headers":{},"verdict":"applied","completion":{"tag":"ok","variant":null}}
                    ]
                }
            }
        });
        let checked_plan = neutral_plans::parse(&plan_json.to_string()).unwrap();
        let plan_digest = checked_plan.digest().to_owned();
        let inv_plan = neutral_plans::parse(
            r#"{"schema_version":1,"family":"invocation","audience":"current_invocation","destination":"host:invocation"}"#,
        )
        .unwrap();
        let inv_digest = inv_plan.digest().to_owned();
        let ports = json!([
            {"id":"pn.identity","direction":"ingress","family":"identity","schema":{"kind":"text"}},
            {"id":"pn.completion","direction":"ingress","family":"completion","schema":{"kind":"bool"}},
            {"id":"request","direction":"egress","family":"transport","schema":{"kind":"text"}},
            {"id":"response","direction":"ingress","family":"transport","schema":{"kind":"text"}}
        ]);
        let grants = json!({
            "pn.identity": {"direction":"ingress","family":"identity","audience":"current_invocation","destination":"host:invocation","plan_digest":&inv_digest},
            "pn.completion": {"direction":"ingress","family":"completion","audience":"current_invocation","destination":"host:invocation","plan_digest":&inv_digest},
            "request": {"direction":"egress","family":"transport","audience":"slug-api","destination":origin,"plan_digest":&plan_digest},
            "response": {"direction":"ingress","family":"transport","audience":"slug-api","destination":origin,"plan_digest":&plan_digest}
        });
        let limits = if rev == 2 {
            NeutralLimits {
                bytes: 0,
                nodes: 0,
                depth: 8,
                items: 0,
            }
        } else {
            NeutralLimits::default()
        };
        let contract: NeutralContract = serde_json::from_value(json!({
            "schema_version": rev,
            "abi": "pn2",
            "codec": "pn_value1",
            "schemas": {},
            "operations": {
                "fetch_slug": {
                    "kind": "query",
                    "input": {"kind":"text"},
                    "output": {"kind":"text"},
                    "ports": ports,
                    "limits": limits,
                    "errors": "host_failure1",
                    "retry": "no_automatic_retry"
                }
            }
        }))
        .unwrap();
        let checked_contract = neutral_contract::validate(contract.clone()).unwrap();
        let contract_digest = checked_contract.digest();
        let dummy_digest = "d".repeat(64);
        let manifest: NeutralManifest = serde_json::from_value(json!({
            "schema_version": 1,
            "id": "p7.slug_cap",
            "abi": "pn2",
            "codec": "pn_value1",
            "delivery": Delivery::Runtime,
            "trust": Trust::ConfinedWasm,
            "instance_scope": "invocation",
            "implementation_digest": &dummy_digest,
            "source_digest": &dummy_digest,
            "allowed_imports": [],
            "configuration": {
                "contract_digest": &contract_digest,
                "schema": {"kind":"bool"},
                "custody": "browser",
                "value": {"tag":"bool","value":false}
            },
            "exports": {
                "fetch_slug": {
                    "contract_digest": &contract_digest,
                    "operation": "fetch_slug",
                    "ports": grants
                }
            }
        }))
        .unwrap();
        let checked_binding = neutral_binding::validate(
            manifest.clone(),
            &BTreeMap::from([(contract_digest.clone(), checked_contract)]),
        )
        .unwrap();
        let inputs = NeutralInputs::validate(NeutralPackage {
            schema_version: 1,
            contracts: BTreeMap::from([(contract_digest.clone(), contract)]),
            bindings: BTreeMap::from([("p7.slug_cap".into(), manifest)]),
        })
        .unwrap();
        let approval: boundary::Policy = serde_json::from_value(json!({
            "schema_version": 2,
            "bindings": {
                "p7.slug_cap": {
                    "digest": checked_binding.digest(),
                    "delivery": Delivery::Runtime,
                    "trust": Trust::ConfinedWasm,
                    "exports": {
                        "fetch_slug": {
                            "contract_digest": &contract_digest,
                            "operation": "fetch_slug",
                            "kind": "query",
                            "limits": limits,
                            "ports": grants
                        }
                    }
                }
            },
            "actors": { "main": { "fetch_slug": { "binding": "p7.slug_cap", "export": "fetch_slug" } } }
        }))
        .unwrap();
        let pol = WodgetPolicy::from_value(json!({
            "schema_version": 3,
            "data": {},
            "capabilities": {},
            "records": {},
            "actors": { "main": { "reads": [], "uses": ["fetch_slug"] } },
            "operations": {
                "fetch_slug": { "kind": "query", "input": "text", "output": "text", "binding": "fetch_slug" }
            },
            "providers": {
                "fetch_slug": { "transport": "neutral", "configuration": { "binding": "p7.slug_cap", "export": "fetch_slug" } }
            }
        }))
        .unwrap();
        let bundle = compile_wasm_neutral(
            neutral_src,
            &pol,
            Profile::Legacy,
            &inputs,
            &approval,
            &WasmEmitOptions {
                neutral_plans: BTreeMap::from([(plan_digest, checked_plan)]),
                ..unminified_options()
            },
        )
        .expect("compile pass7 neutral dynamic path bundle");
        assert_eq!(bundle.manifest.routes[0].plan.fields[1].channel, 0);
        assert_eq!(bundle.manifest.routes[0].plan.fields[1].fixed, None);
        assert_eq!(
            bundle.manifest.routes[0].plan.fields[1].max_bytes,
            expected_seg_max
        );
        assert_eq!(bundle.broker_plans[0].fields[1].max_bytes, expected_seg_max);

        let nag = &bundle.manifest.actor_grants[0];
        let ngrant = bundle.broker_policy.declared[nag.declared_slot];
        let nactor = Owner::Actor {
            actor: ngrant.actor,
            instance: 1,
            generation: 0,
        };
        let nreq = Request {
            origin: bundle.manifest.routes[0].plan.origin,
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
                    value: vec![b's'; 320],
                },
            ],
            has_body: false,
            body: vec![],
        };
        let nframes = vec![
            Frame {
                caller: nactor,
                command: Command::Enter,
            },
            Frame {
                caller: nactor,
                command: Command::Call {
                    api: 0,
                    grant: ngrant,
                    declared_slot: nag.declared_slot,
                    approved_slot: nag.approved_slot,
                    arguments: vec![Atom::Data],
                },
            },
            Frame {
                caller: Owner::Adapter {
                    grant: ngrant,
                    instance: 1,
                    generation: 0,
                    invocation: 0,
                },
                command: Command::Issue {
                    handle: 1,
                    invocation: 0,
                    declared_slot: nag.declared_slot,
                    approved_slot: nag.approved_slot,
                    request: nreq,
                },
            },
        ];
        let nreport = execute(
            &bundle.broker_policy,
            &bundle.broker_plans,
            1,
            0,
            &nframes,
            100_000,
        );
        assert!(nreport.complete);
        assert!(
            matches!(nreport.observations[2], Observation::Dispatch { .. }),
            "neutral rev={rev} dynamic path 320B segment must be admitted by broker: {:?}",
            nreport.observations
        );

        // Pass 8 #2: exact boundary check. For req_bytes=8192 and rev-2 uncapped (req_bytes=0),
        // total field bytes easily fit 4096B + "api"(3B) so 4096B is admitted and 4097B is denied
        // by field max_bytes == provider_path_value_bytes() (4096). For req_bytes=2048, total
        // field bytes cap slug at 2048 - 3 = 2045B.
        let max_admitted_slug = if req_bytes > 0 {
            expected_seg_max.min(req_bytes.saturating_sub(b"api".len()))
        } else {
            expected_seg_max
        };
        for (seg_len, expect_dispatch) in
            [(max_admitted_slug, true), (max_admitted_slug + 1, false)]
        {
            let boundary_req = Request {
                origin: bundle.manifest.routes[0].plan.origin,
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
                        value: vec![b's'; seg_len],
                    },
                ],
                has_body: false,
                body: vec![],
            };
            let bframes = vec![
                Frame {
                    caller: nactor,
                    command: Command::Enter,
                },
                Frame {
                    caller: nactor,
                    command: Command::Call {
                        api: 0,
                        grant: ngrant,
                        declared_slot: nag.declared_slot,
                        approved_slot: nag.approved_slot,
                        arguments: vec![Atom::Data],
                    },
                },
                Frame {
                    caller: Owner::Adapter {
                        grant: ngrant,
                        instance: 1,
                        generation: 0,
                        invocation: 0,
                    },
                    command: Command::Issue {
                        handle: 1,
                        invocation: 0,
                        declared_slot: nag.declared_slot,
                        approved_slot: nag.approved_slot,
                        request: boundary_req,
                    },
                },
            ];
            let breport = execute(
                &bundle.broker_policy,
                &bundle.broker_plans,
                1,
                0,
                &bframes,
                100_000,
            );
            assert!(breport.complete);
            if expect_dispatch {
                assert!(
                    matches!(breport.observations[2], Observation::Dispatch { .. }),
                    "neutral rev={rev} req_bytes={req_bytes} dynamic path {seg_len}B segment must be admitted: {:?}",
                    breport.observations
                );
            } else {
                assert!(
                    matches!(breport.observations[2], Observation::Denied),
                    "neutral rev={rev} req_bytes={req_bytes} dynamic path {seg_len}B segment (> {expected_seg_max}B) must be denied by broker: {:?}",
                    breport.observations
                );
            }
        }
    }
}

#[test]
fn pass8_finding_1_separate_streaming_transport_bounds_from_actor_delivery_semantics() {
    // 1. Neutral Query and Mutation over streaming HTTP transports (`t.stream = Some(...)`) MUST
    //    preserve `RouteRule.kind` strictly from actor op kind ("query" / "mutation"), never
    //    overwriting it to "stream", while keeping `stream_limits` and `ndjson: true`.
    let src = r#"
app "Pass8 Stream Transport Separation" {
  layout main;
  record R { out: text; }
  capability q_stream query(text) -> R;
  capability m_stream mutation(text) -> R;
  capability s_stream stream(text) -> R;
  actor main {
    uses q_stream, m_stream, s_stream;
    resource rq: R = q_stream("a");
    resource rs: R = s_stream("b") ready on_s;
    action do_m() {
      await settled _ = m_stream("c");
    }
    action on_s(v: R) {}
    view {
      <button on:click={do_m()}>M</button>
      <p>{value_or(rq.data, R { out: "" }).out}</p>
      <p>{rs.status}</p>
    }
  }
}
"#;
    let origin = "http://127.0.0.1:43801";
    let make_plan = |path: &str, method: &str, comp: serde_json::Value| {
        let j = json!({
            "schema_version": 1,
            "family": "transport",
            "audience": "p8-api",
            "destination": origin,
            "transport": {
                "origin": origin,
                "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":path}],
                "query": {},
                "method": method,
                "headers": {},
                "credential_headers": {},
                "credentials": "omit",
                "request_bytes": 256,
                "response_bytes": 256,
                "deadline_ms": 5000,
                "stream": {
                    "abi": "pn_stream1",
                    "chunk_bytes": 32,
                    "chunks": 4,
                    "staging_bytes": 64
                },
                "evaluator": {
                    "schema_version": 1,
                    "rules": [
                        {"status":200,"body_sha256":null,"headers":{},"verdict":"applied","completion":comp}
                    ]
                }
            }
        });
        neutral_plans::parse(&j.to_string()).unwrap()
    };
    let q_plan = make_plan("q", "GET", json!({"tag":"ok","variant":null}));
    let m_plan = make_plan("m", "POST", json!({"tag":"ok","variant":null}));
    let s_plan = make_plan("s", "GET", json!({"tag":"end"}));
    let inv_plan = neutral_plans::parse(
        r#"{"schema_version":1,"family":"invocation","audience":"current_invocation","destination":"host:invocation"}"#,
    )
    .unwrap();
    let inv_digest = inv_plan.digest().to_owned();
    let ports = json!([
        {"id":"pn.identity","direction":"ingress","family":"identity","schema":{"kind":"text"}},
        {"id":"pn.completion","direction":"ingress","family":"completion","schema":{"kind":"bool"}},
        {"id":"request","direction":"egress","family":"transport","schema":{"kind":"text"}},
        {"id":"response","direction":"ingress","family":"transport","schema":{"kind":"text"}}
    ]);
    let mk_grants = |pd: &str| {
        json!({
            "pn.identity": {"direction":"ingress","family":"identity","audience":"current_invocation","destination":"host:invocation","plan_digest":&inv_digest},
            "pn.completion": {"direction":"ingress","family":"completion","audience":"current_invocation","destination":"host:invocation","plan_digest":&inv_digest},
            "request": {"direction":"egress","family":"transport","audience":"p8-api","destination":origin,"plan_digest":pd},
            "response": {"direction":"ingress","family":"transport","audience":"p8-api","destination":origin,"plan_digest":pd}
        })
    };
    let contract: NeutralContract = serde_json::from_value(json!({
        "schema_version": 1,
        "abi": "pn2",
        "codec": "pn_value1",
        "schemas": { "R": {"kind":"record","fields":{"out":{"kind":"text"}}} },
        "operations": {
            "q_stream": { "kind": "query", "input": {"kind":"text"}, "output": {"kind":"named","name":"R"}, "ports": ports, "limits": NeutralLimits::default(), "errors": "host_failure1", "retry": "no_automatic_retry" },
            "m_stream": { "kind": "mutation", "input": {"kind":"text"}, "output": {"kind":"named","name":"R"}, "ports": ports, "limits": NeutralLimits::default(), "errors": "host_failure1", "retry": "no_automatic_retry" },
            "s_stream": { "kind": "stream", "input": {"kind":"text"}, "output": {"kind":"named","name":"R"}, "ports": ports, "limits": NeutralLimits::default(), "errors": "host_failure1", "retry": "no_automatic_retry" }
        }
    }))
    .unwrap();
    let checked_contract = neutral_contract::validate(contract.clone()).unwrap();
    let contract_digest = checked_contract.digest();
    let dummy_digest = "a".repeat(64);
    let q_grants = mk_grants(q_plan.digest());
    let m_grants = mk_grants(m_plan.digest());
    let s_grants = mk_grants(s_plan.digest());
    let manifest: NeutralManifest = serde_json::from_value(json!({
        "schema_version": 1,
        "id": "p8.stream_cap",
        "abi": "pn2",
        "codec": "pn_value1",
        "delivery": Delivery::Runtime,
        "trust": Trust::ConfinedWasm,
        "instance_scope": "invocation",
        "implementation_digest": &dummy_digest,
        "source_digest": &dummy_digest,
        "allowed_imports": [],
        "configuration": {
            "contract_digest": &contract_digest,
            "schema": {"kind":"bool"},
            "custody": "browser",
            "value": {"tag":"bool","value":false}
        },
        "exports": {
            "q_stream": { "contract_digest": &contract_digest, "operation": "q_stream", "ports": q_grants },
            "m_stream": { "contract_digest": &contract_digest, "operation": "m_stream", "ports": m_grants },
            "s_stream": { "contract_digest": &contract_digest, "operation": "s_stream", "ports": s_grants }
        }
    }))
    .unwrap();
    let checked_binding = neutral_binding::validate(
        manifest.clone(),
        &BTreeMap::from([(contract_digest.clone(), checked_contract)]),
    )
    .unwrap();
    let inputs = NeutralInputs::validate(NeutralPackage {
        schema_version: 1,
        contracts: BTreeMap::from([(contract_digest.clone(), contract)]),
        bindings: BTreeMap::from([("p8.stream_cap".into(), manifest)]),
    })
    .unwrap();
    let approval: boundary::Policy = serde_json::from_value(json!({
        "schema_version": 2,
        "bindings": {
            "p8.stream_cap": {
                "digest": checked_binding.digest(),
                "delivery": Delivery::Runtime,
                "trust": Trust::ConfinedWasm,
                "exports": {
                    "q_stream": { "contract_digest": &contract_digest, "operation": "q_stream", "kind": "query", "limits": NeutralLimits::default(), "ports": q_grants },
                    "m_stream": { "contract_digest": &contract_digest, "operation": "m_stream", "kind": "mutation", "limits": NeutralLimits::default(), "ports": m_grants },
                    "s_stream": { "contract_digest": &contract_digest, "operation": "s_stream", "kind": "stream", "limits": NeutralLimits::default(), "ports": s_grants }
                }
            }
        },
        "actors": {
            "main": {
                "q_stream": { "binding": "p8.stream_cap", "export": "q_stream" },
                "m_stream": { "binding": "p8.stream_cap", "export": "m_stream" },
                "s_stream": { "binding": "p8.stream_cap", "export": "s_stream" }
            }
        }
    }))
    .unwrap();
    let pol = WodgetPolicy::from_value(json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "records": { "R": { "out": "text" } },
        "actors": { "main": { "reads": [], "uses": ["q_stream", "m_stream", "s_stream"] } },
        "operations": {
            "q_stream": { "kind": "query", "input": "text", "output": { "record": "R" }, "binding": "q_stream" },
            "m_stream": { "kind": "mutation", "input": "text", "output": { "record": "R" }, "binding": "m_stream" },
            "s_stream": { "kind": "stream", "input": "text", "output": { "record": "R" }, "binding": "s_stream" }
        },
        "providers": {
            "q_stream": { "transport": "neutral", "configuration": { "binding": "p8.stream_cap", "export": "q_stream" } },
            "m_stream": { "transport": "neutral", "configuration": { "binding": "p8.stream_cap", "export": "m_stream" } },
            "s_stream": { "transport": "neutral", "configuration": { "binding": "p8.stream_cap", "export": "s_stream" } }
        }
    }))
    .unwrap();
    let bundle = compile_wasm_neutral(
        src,
        &pol,
        Profile::Legacy,
        &inputs,
        &approval,
        &WasmEmitOptions {
            neutral_plans: BTreeMap::from([
                (q_plan.digest().to_owned(), q_plan),
                (m_plan.digest().to_owned(), m_plan),
                (s_plan.digest().to_owned(), s_plan),
            ]),
            ..unminified_options()
        },
    )
    .expect("compile pass8 stream transport separation bundle");

    let q_route = bundle
        .manifest
        .routes
        .iter()
        .find(|r| r.operations.contains(&"q_stream".to_owned()))
        .expect("q_stream route");
    let m_route = bundle
        .manifest
        .routes
        .iter()
        .find(|r| r.operations.contains(&"m_stream".to_owned()))
        .expect("m_stream route");
    let s_route = bundle
        .manifest
        .routes
        .iter()
        .find(|r| r.operations.contains(&"s_stream".to_owned()))
        .expect("s_stream route");
    assert_eq!(
        q_route.kind, "query",
        "Query over streaming transport must keep kind='query'"
    );
    assert!(q_route.stream_limits.is_some() && q_route.ndjson);
    assert_eq!(
        m_route.kind, "mutation",
        "Mutation over streaming transport must keep kind='mutation'"
    );
    assert!(m_route.stream_limits.is_some() && m_route.ndjson);
    assert_eq!(
        s_route.kind, "stream",
        "Actor Stream op must have kind='stream'"
    );
    assert!(s_route.stream_limits.is_some() && s_route.ndjson);

    // 2. Verify emitted dom-shell.mjs separates `isActorStream` from `usesStreamTransport` in BOTH
    //    `runWasmCapability` and `runDirectBrokerFetch` so non-stream actor ops NEVER mid-stream-deliver.
    let shell = strip_js_comments(&wodget::backends::wasm::dom_shell::emit_all_unminified());
    let wasm_cap_start = shell.find("async function runWasmCapability(").unwrap();
    let wasm_cap_end = shell[wasm_cap_start..]
        .find("function brokerCheckData(")
        .unwrap();
    let wasm_cap = &shell[wasm_cap_start..wasm_cap_start + wasm_cap_end];
    let single_branch_start = wasm_cap.find("if (usesStreamTransport) {").unwrap();
    let single_branch_end = wasm_cap[single_branch_start..]
        .find("const onResp = callCapWasm2(capEx, 'cap_on_response'")
        .unwrap();
    let single_branch = &wasm_cap[single_branch_start..single_branch_start + single_branch_end];
    assert!(
        single_branch.contains("await readBoundedStreamBytes("),
        "single-result streaming transport must read through readBoundedStreamBytes"
    );
    assert!(
        !single_branch.contains("brokerDeliver("),
        "single-result streaming transport must NEVER call brokerDeliver mid-stream"
    );
    assert!(
        single_branch.contains("decideResponse(ef,route,resp,fullBytes,'ok',singlePayload)"),
        "cap_on_chunk-only single-result streaming transport must validate 'ok' receipt after EOF"
    );

    let direct_start = shell.find("async function runDirectBrokerFetch(").unwrap();
    let direct_body = &shell[direct_start..];
    assert!(direct_body.contains("const isActorStream = ef.opKind === 2;"));
    assert!(direct_body.contains("const usesStreamTransport = isActorStream || Boolean(route.ndjson) || Boolean(route.stream_limits);"));
    assert!(direct_body.contains("if (isActorStream) {"));
    assert!(direct_body.contains("if (usesStreamTransport) {"));
}

// ============================================================================
// REAL HEADLESS CHROMIUM CDP TEST (DUAL INJECTED WASM + JS CAPABILITIES)
// ============================================================================

/// Minimal valid 29-byte WebAssembly module importing `env.fetch : () -> ()`.
/// Must be rejected by `WebAssembly.Module.imports(mod)` before instantiation.
const MALICIOUS_ENV_FETCH_WASM: &[u8] = &[
    0x00, 0x61, 0x73, 0x6d, // \0asm
    0x01, 0x00, 0x00, 0x00, // version 1
    0x01, 0x04, 0x01, 0x60, 0x00, 0x00, // type section: () -> ()
    0x02, 0x0d, 0x01, // import section: 1 import
    0x03, b'e', b'n', b'v', // module "env"
    0x05, b'f', b'e', b't', b'c', b'h', // name "fetch"
    0x00, 0x00, // func, typeidx 0
];

/// Builds a tiny, valid, zero-import WebAssembly 1.0 module implementing the
/// 9-export WASM Capability State-Machine ABI v1 (`memory`, `cap_abi_version`,
/// `cap_input_ptr`, `cap_output_ptr`, `cap_output_len`, `cap_init_plan`,
/// `cap_start`, `cap_on_response`, `cap_on_chunk`, `cap_dispose`).
///
/// Used in live Chromium CDP negative tests (e.g., early capability EOF before
/// browser `done`, malformed/codeless `cap_on_response` `rc = 3` payloads).
fn build_synthetic_cap_wasm(
    start_json: &[u8],
    on_response_rc: i32,
    on_response_bytes: &[u8],
    on_chunk_rc: i32,
    on_chunk_bytes: &[u8],
) -> Vec<u8> {
    build_synthetic_cap_wasm_opts(
        start_json,
        Some((on_response_rc, on_response_bytes)),
        Some((on_chunk_rc, on_chunk_bytes)),
    )
}

fn build_synthetic_cap_wasm_opts(
    start_json: &[u8],
    on_response: Option<(i32, &[u8])>,
    on_chunk: Option<(i32, &[u8])>,
) -> Vec<u8> {
    let (export_on_response, on_response_rc, on_response_bytes) = match on_response {
        Some((rc, bytes)) => (true, rc, bytes),
        None => (false, 0, &[][..]),
    };
    let (export_on_chunk, on_chunk_rc, on_chunk_bytes) = match on_chunk {
        Some((rc, bytes)) => (true, rc, bytes),
        None => (false, 0, &[][..]),
    };
    fn uleb(mut v: u32, out: &mut Vec<u8>) {
        loop {
            let mut b = (v & 0x7f) as u8;
            v >>= 7;
            if v != 0 {
                b |= 0x80;
            }
            out.push(b);
            if v == 0 {
                break;
            }
        }
    }
    fn sleb(mut v: i32, out: &mut Vec<u8>) {
        loop {
            let b = (v & 0x7f) as u8;
            v >>= 7;
            let done = (v == 0 && (b & 0x40) == 0) || (v == -1 && (b & 0x40) != 0);
            out.push(if done { b } else { b | 0x80 });
            if done {
                break;
            }
        }
    }
    fn push_sec(out: &mut Vec<u8>, id: u8, payload: &[u8]) {
        out.push(id);
        uleb(payload.len() as u32, out);
        out.extend_from_slice(payload);
    }
    fn push_body(code: &mut Vec<u8>, instrs: &[u8]) {
        let mut body = vec![0x00]; // 0 locals
        body.extend_from_slice(instrs);
        body.push(0x0b); // end
        uleb(body.len() as u32, code);
        code.extend_from_slice(&body);
    }
    fn set_out_and_ret(ptr: i32, len: i32, rc: i32) -> Vec<u8> {
        let mut ins = Vec::new();
        ins.push(0x41);
        sleb(ptr, &mut ins);
        ins.extend_from_slice(&[0x24, 0x00]); // global.set 0 (out_ptr)
        ins.push(0x41);
        sleb(len, &mut ins);
        ins.extend_from_slice(&[0x24, 0x01]); // global.set 1 (out_len)
        ins.push(0x41);
        sleb(rc, &mut ins);
        ins
    }

    let mut wasm = vec![0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00];

    // Type section (id=1): 0: ()->i32, 1: (i32)->i32, 2: (i32,i32)->i32
    let types = vec![
        0x03, // count
        0x60, 0x00, 0x01, 0x7f, // () -> i32
        0x60, 0x01, 0x7f, 0x01, 0x7f, // (i32) -> i32
        0x60, 0x02, 0x7f, 0x7f, 0x01, 0x7f, // (i32, i32) -> i32
    ];
    push_sec(&mut wasm, 1, &types);

    // Function section (id=3): 9 functions
    let funcs = vec![0x09, 0, 1, 0, 0, 1, 2, 2, 2, 0];
    push_sec(&mut wasm, 3, &funcs);

    // Memory section (id=5): 1 memory, min 1 page
    push_sec(&mut wasm, 5, &[0x01, 0x00, 0x01]);

    // Global section (id=6): 2 mutable i32 globals (out_ptr, out_len)
    let globals = vec![
        0x02, 0x7f, 0x01, 0x41, 0x00, 0x0b, // global 0
        0x7f, 0x01, 0x41, 0x00, 0x0b, // global 1
    ];
    push_sec(&mut wasm, 6, &globals);

    // Export section (id=7): memory + 9 (or 8 without cap_on_response) ABI functions
    let mut exports_spec: Vec<(&str, u8, u32)> = vec![
        ("memory", 0x02, 0),
        ("cap_abi_version", 0x00, 0),
        ("cap_input_ptr", 0x00, 1),
        ("cap_output_ptr", 0x00, 2),
        ("cap_output_len", 0x00, 3),
        ("cap_init_plan", 0x00, 4),
        ("cap_start", 0x00, 5),
    ];
    if export_on_response {
        exports_spec.push(("cap_on_response", 0x00, 6));
    }
    if export_on_chunk {
        exports_spec.push(("cap_on_chunk", 0x00, 7));
    }
    exports_spec.push(("cap_dispose", 0x00, 8));
    let mut exports = vec![exports_spec.len() as u8];
    for &(name, kind, idx) in &exports_spec {
        uleb(name.len() as u32, &mut exports);
        exports.extend_from_slice(name.as_bytes());
        exports.push(kind);
        uleb(idx, &mut exports);
    }
    push_sec(&mut wasm, 7, &exports);

    // Code section (id=10)
    let mut code = vec![0x09];
    push_body(&mut code, &[0x41, 0x01]); // cap_abi_version -> 1
    let mut input_ptr_ins = vec![0x41];
    sleb(0x8000, &mut input_ptr_ins);
    push_body(&mut code, &input_ptr_ins); // cap_input_ptr -> 0x8000
    push_body(&mut code, &[0x23, 0x00]); // cap_output_ptr -> global 0
    push_body(&mut code, &[0x23, 0x01]); // cap_output_len -> global 1
    push_body(&mut code, &[0x41, 0x00]); // cap_init_plan -> 0
    push_body(
        &mut code,
        &set_out_and_ret(0x1000, start_json.len() as i32, 1),
    ); // cap_start -> STATUS_NEED_TRANSPORT (1)
    push_body(
        &mut code,
        &set_out_and_ret(0x5000, on_response_bytes.len() as i32, on_response_rc),
    ); // cap_on_response
    push_body(
        &mut code,
        &set_out_and_ret(0x6000, on_chunk_bytes.len() as i32, on_chunk_rc),
    ); // cap_on_chunk
    push_body(&mut code, &[0x41, 0x00]); // cap_dispose -> 0
    push_sec(&mut wasm, 10, &code);

    // Data section (id=11): 3 active segments at 0x1000, 0x5000, 0x6000 (16 KiB room for start_json)
    let mut data = vec![0x03];
    for (offset, bytes) in [
        (0x1000i32, start_json),
        (0x5000i32, on_response_bytes),
        (0x6000i32, on_chunk_bytes),
    ] {
        data.push(0x00); // memidx 0
        data.push(0x41);
        sleb(offset, &mut data);
        data.push(0x0b);
        uleb(bytes.len() as u32, &mut data);
        data.extend_from_slice(bytes);
    }
    push_sec(&mut wasm, 11, &data);

    wasm
}

/// Builds a tiny, zero-import WebAssembly 1.0 capability exporting `cap_on_chunk` (and
/// OMITTING `cap_on_response`) that yields `item_json` (`rc = 4`) on the first non-EOF
/// chunk, returns `0` (`more`) on subsequent non-EOF chunks, and returns `2` (`eof`)
/// when `is_eof != 0`. Used to verify that non-stream actor operations over streaming
/// HTTP transports NEVER settle prematurely before browser EOF and full-body receipt validation.
fn build_synthetic_chunk_single_item_wasm(start_json: &[u8], item_json: &[u8]) -> Vec<u8> {
    fn uleb(mut v: u32, out: &mut Vec<u8>) {
        loop {
            let mut b = (v & 0x7f) as u8;
            v >>= 7;
            if v != 0 {
                b |= 0x80;
            }
            out.push(b);
            if v == 0 {
                break;
            }
        }
    }
    fn sleb(mut v: i32, out: &mut Vec<u8>) {
        loop {
            let b = (v & 0x7f) as u8;
            v >>= 7;
            let done = (v == 0 && (b & 0x40) == 0) || (v == -1 && (b & 0x40) != 0);
            out.push(if done { b } else { b | 0x80 });
            if done {
                break;
            }
        }
    }
    fn push_sec(out: &mut Vec<u8>, id: u8, payload: &[u8]) {
        out.push(id);
        uleb(payload.len() as u32, out);
        out.extend_from_slice(payload);
    }
    fn push_body(code: &mut Vec<u8>, instrs: &[u8]) {
        let mut body = vec![0x00];
        body.extend_from_slice(instrs);
        body.push(0x0b);
        uleb(body.len() as u32, code);
        code.extend_from_slice(&body);
    }
    fn set_out_and_ret(ptr: i32, len: i32, rc: i32) -> Vec<u8> {
        let mut ins = Vec::new();
        ins.push(0x41);
        sleb(ptr, &mut ins);
        ins.extend_from_slice(&[0x24, 0x00]);
        ins.push(0x41);
        sleb(len, &mut ins);
        ins.extend_from_slice(&[0x24, 0x01]);
        ins.push(0x41);
        sleb(rc, &mut ins);
        ins
    }

    let mut wasm = vec![0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00];
    let types = vec![
        0x03, 0x60, 0x00, 0x01, 0x7f, // () -> i32
        0x60, 0x01, 0x7f, 0x01, 0x7f, // (i32) -> i32
        0x60, 0x02, 0x7f, 0x7f, 0x01, 0x7f, // (i32, i32) -> i32
    ];
    push_sec(&mut wasm, 1, &types);
    // 8 functions (omitting cap_on_response): abi, input_ptr, output_ptr, output_len, init_plan, start, on_chunk, dispose
    let funcs = vec![0x08, 0, 1, 0, 0, 1, 2, 2, 0];
    push_sec(&mut wasm, 3, &funcs);
    push_sec(&mut wasm, 5, &[0x01, 0x00, 0x01]); // 1 page memory
    // 3 mutable i32 globals: out_ptr (0), out_len (1), emitted (2)
    let globals = vec![
        0x03, 0x7f, 0x01, 0x41, 0x00, 0x0b, 0x7f, 0x01, 0x41, 0x00, 0x0b, 0x7f, 0x01, 0x41, 0x00,
        0x0b,
    ];
    push_sec(&mut wasm, 6, &globals);
    let exports_spec: Vec<(&str, u8, u32)> = vec![
        ("memory", 0x02, 0),
        ("cap_abi_version", 0x00, 0),
        ("cap_input_ptr", 0x00, 1),
        ("cap_output_ptr", 0x00, 2),
        ("cap_output_len", 0x00, 3),
        ("cap_init_plan", 0x00, 4),
        ("cap_start", 0x00, 5),
        ("cap_on_chunk", 0x00, 6),
        ("cap_dispose", 0x00, 7),
    ];
    let mut exports = vec![exports_spec.len() as u8];
    for &(name, kind, idx) in &exports_spec {
        uleb(name.len() as u32, &mut exports);
        exports.extend_from_slice(name.as_bytes());
        exports.push(kind);
        uleb(idx, &mut exports);
    }
    push_sec(&mut wasm, 7, &exports);

    // cap_on_chunk(chunk_len=local 0, is_eof=local 1):
    // if (local.get 1) { return 2 (eof) }
    // else if (global.get 2 == 0) { global.set 2 = 1; set out=item_json; return 4 (item) }
    // else { return 0 (more) }
    let mut chunk_ins = vec![
        0x20, 0x01, // local.get 1 (is_eof)
        0x04, 0x7f, // if (result i32)
        0x41, 0x02, // i32.const 2 (eof)
        0x05, // else
        0x23, 0x02, // global.get 2 (emitted)
        0x45, // i32.eqz
        0x04, 0x7f, // if (result i32)
        0x41, 0x01, // i32.const 1
        0x24, 0x02, // global.set 2
    ];
    chunk_ins.extend_from_slice(&set_out_and_ret(0x6000, item_json.len() as i32, 4));
    chunk_ins.extend_from_slice(&[
        0x05, // else
        0x41, 0x00, // i32.const 0 (more)
        0x0b, // end inner if
        0x0b, // end outer if
    ]);

    let mut code = vec![0x08];
    push_body(&mut code, &[0x41, 0x01]);
    let mut input_ptr_ins = vec![0x41];
    sleb(0x8000, &mut input_ptr_ins);
    push_body(&mut code, &input_ptr_ins);
    push_body(&mut code, &[0x23, 0x00]);
    push_body(&mut code, &[0x23, 0x01]);
    push_body(&mut code, &[0x41, 0x00]);
    push_body(
        &mut code,
        &set_out_and_ret(0x1000, start_json.len() as i32, 1),
    );
    push_body(&mut code, &chunk_ins);
    push_body(&mut code, &[0x41, 0x00]);
    push_sec(&mut wasm, 10, &code);

    let mut data = vec![0x02];
    for (offset, bytes) in [(0x1000i32, start_json), (0x6000i32, item_json)] {
        data.push(0x00);
        data.push(0x41);
        sleb(offset, &mut data);
        data.push(0x0b);
        uleb(bytes.len() as u32, &mut data);
        data.extend_from_slice(bytes);
    }
    push_sec(&mut wasm, 11, &data);
    wasm
}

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
    let built = repo_root
        .join(crate_dir)
        .join("target/wasm32-wasip1/release")
        .join(wasm_name);
    if built.is_file() {
        return built;
    }
    let manifest = repo_root.join(crate_dir).join("Cargo.toml");
    assert!(
        manifest.is_file(),
        "missing {wasm_name}: set {env_var} or ensure {} exists",
        manifest.display()
    );
    let status = ProcessCommand::new("cargo")
        .args([
            "build",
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
    assert!(
        built.is_file(),
        "expected built artifact {}",
        built.display()
    );
    built
}

struct TestServerState {
    items: Mutex<Vec<Value>>,
    list_hits: AtomicUsize,
    add_hits: AtomicUsize,
    unauthorized_hits: AtomicUsize,
    static_files: BTreeMap<String, (&'static str, Vec<u8>)>,
}

struct LoopbackServer {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl LoopbackServer {
    fn start(state: Arc<TestServerState>) -> Self {
        let listener =
            TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = stop.clone();
        let handle = thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let st = state.clone();
                        thread::spawn(move || handle_http_conn(stream, &st));
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            addr,
            stop,
            handle: Some(handle),
        }
    }

    fn origin(&self) -> String {
        format!("http://127.0.0.1:{}", self.addr.port())
    }
}

impl Drop for LoopbackServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = TcpStream::connect(self.addr);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn handle_http_conn(mut stream: TcpStream, state: &TestServerState) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let header_end;
    loop {
        match stream.read(&mut tmp) {
            Ok(0) | Err(_) => return,
            Ok(n) => {
                buf.extend_from_slice(&tmp[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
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

    if method == "POST" && path == "/api/catalog/list" {
        state.list_hits.fetch_add(1, Ordering::SeqCst);
        let items = state.items.lock().unwrap().clone();
        // Wrapped in `{ "data": ... }` to prove `gateway_capability_wasm.wasm` unwraps inside WASM!
        let payload = serde_json::to_vec(&json!({
            "data": {
                "items": items,
                "source": "gateway_capability_wasm.wasm (unwrapped in WASM linear memory)"
            }
        }))
        .unwrap();
        write_http(&mut stream, 200, "application/json", &payload);
        return;
    }

    if method == "POST" && path == "/api/catalog/add" {
        state.add_hits.fetch_add(1, Ordering::SeqCst);
        let parsed: Value = serde_json::from_slice(body).unwrap_or_else(|_| json!({}));
        let name = parsed["name"].as_str().unwrap_or("Unnamed").to_owned();
        let kind = parsed["kind"]
            .as_str()
            .unwrap_or("js-capability")
            .to_owned();
        let mut guard = state.items.lock().unwrap();
        let id = format!("item-{}", guard.len() + 1);
        guard.push(json!({ "id": id, "name": name, "kind": kind }));
        let total = guard.len();
        let payload = serde_json::to_vec(&json!({
            "ok": true,
            "added": name,
            "total": total
        }))
        .unwrap();
        write_http(&mut stream, 200, "application/json", &payload);
        return;
    }

    if let Some((mime, bytes)) = state.static_files.get(&path) {
        write_http(&mut stream, 200, mime, bytes);
        return;
    }

    // Any unexpected/unauthorized path (e.g. /admin/secret) increments unauthorized_hits!
    if path != "/favicon.ico" {
        state.unauthorized_hits.fetch_add(1, Ordering::SeqCst);
    }
    write_http(
        &mut stream,
        403,
        "application/json",
        br#"{"error":"forbidden"}"#,
    );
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

#[test]
#[ignore = "requires real Chromium and built actor_wasm_runtime.wasm + fetch_broker_wasm.wasm + gateway_capability_wasm.wasm"]
fn real_chromium_wasm_target_dual_wasm_and_js_capabilities_without_ses() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let actor_wasm_path = locate_or_build_wasm(
        &repo_root,
        "WODGET_ACTOR_WASM",
        "crates/actor-wasm-runtime",
        "actor_wasm_runtime.wasm",
    );
    let broker_wasm_path = locate_or_build_wasm(
        &repo_root,
        "WODGET_BROKER_WASM",
        "crates/fetch-broker-wasm",
        "fetch_broker_wasm.wasm",
    );
    let cap_wasm_path = locate_or_build_wasm(
        &repo_root,
        "WODGET_CAP_WASM",
        "crates/gateway-capability-wasm",
        "gateway_capability_wasm.wasm",
    );

    let actor_wasm = fs::read(&actor_wasm_path).unwrap();
    let broker_wasm = fs::read(&broker_wasm_path).unwrap();
    let cap_wasm = fs::read(&cap_wasm_path).unwrap();
    let cap_digest = sha256_hex(&cap_wasm);

    // Compile the REAL multi-capability Wodget app using the first-class compiler API!
    let policy = WodgetPolicy::from_json(DUAL_CAP_POLICY).unwrap();
    let runtime_stage = unique_temp_dir("dual-runtimes");
    fs::write(runtime_stage.join("actor_wasm_runtime.wasm"), &actor_wasm).unwrap();
    fs::write(runtime_stage.join("fetch_broker_wasm.wasm"), &broker_wasm).unwrap();
    let mut bundle = compile_wasm_embed(DUAL_CAP_SOURCE, &policy, Profile::Legacy)
        .expect("compile_wasm_embed must succeed");
    let drag_policy = WodgetPolicy::from_json(DRAG_BOARD_POLICY).unwrap();
    let mut drag_bundle = compile_wasm_embed(DRAG_BOARD_SOURCE, &drag_policy, Profile::Legacy)
        .expect("compile drag board to WASM embed");
    attach_browser_runtime(&mut bundle, &runtime_stage);
    attach_browser_runtime(&mut drag_bundle, &runtime_stage);

    // Host page mounts the real compiled bundle via dom-shell.mjs with BOTH:
    //  - Injected WASM capability (`catalog_wasm`) using gateway_capability_wasm.wasm
    //  - Injected JS capability (`mutator_js`) using broker-mediated ctx.transport.fetch
    let host_html = r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; connect-src 'self'; img-src 'self'; base-uri 'none'; form-action 'none'; object-src 'none'">
<title>Wodget WASM Target — Dual Injected Capabilities</title>
<link rel="stylesheet" href="/bundle/app.css">
<link rel="stylesheet" href="/host.css">
</head>
<body>
<main id="app" class="shell"></main>
<section id="audit-panel" class="audit-panel">
  <h2>Host Security &amp; Capability Verification</h2>
  <div id="audit-grid" class="audit-grid"></div>
</section>
<script type="module" src="/host-mount.mjs"></script>
</body>
</html>
"#;

    let host_css = r#"
.audit-panel { max-width: 1120px; margin: 0 auto 24px auto; padding: 16px 24px; }
.audit-panel h2 { margin: 0 0 12px 0; font-size: 15px; color: #123328; }
.audit-grid { display: grid; grid-template-columns: repeat(3, 1fr); gap: 10px; }
.audit-pill { background: #ffffff; border: 1px solid #cfe0d6; border-radius: 10px; padding: 10px 12px; font-size: 12px; }
.audit-pill strong { display: block; color: #0f5132; margin-bottom: 3px; }
"#;

    let host_mount_mjs = format!(
        r#"import {{ mount, verifyWasmCapability }} from '/bundle/dom-shell.mjs';

const CAP_EXPECTED_DIGEST = {cap_digest_json};
const MALICIOUS_ENV_FETCH = new Uint8Array({malicious_bytes_json});

const capResp = await fetch('/runtime/gateway_capability_wasm.wasm', {{ cache: 'no-store' }});
const capBytes = new Uint8Array(await capResp.arrayBuffer());

const wasmCapPlan = {{
  version: 1,
  ops: [
    {{
      op_id: 0,
      kind: 'http',
      origin_id: 1,
      method: 'POST',
      credentials: 0,
      path_template: '/api/catalog/list',
      fixed_headers: [['content-type', 'application/json']],
      body_mode: 'json_arg',
      max_body_bytes: 65536,
      max_response_bytes: 262144,
      response_unwrap: 'data',
    }},
  ],
}};

const jsCapInvocations = [];
const jsCap = {{
  kind: 'js',
  create(ctx) {{
    return {{
      async invoke(arg) {{
        jsCapInvocations.push({{ op: ctx.operation, binding: ctx.binding, arg }});
        const resp = await ctx.transport.fetch('/api/catalog/add', {{
          method: 'POST',
          headers: {{ 'content-type': 'application/json' }},
          body: JSON.stringify(arg),
        }});
        if (!resp.ok) throw new Error('HTTP ' + resp.status);
        return await resp.json();
      }},
      dispose() {{}},
    }};
  }},
}};

const mainHandle = await mount(document.getElementById('app'), {{
  config: '/bundle/manifest.json',
  actorWasm: '/runtime/actor_wasm_runtime.wasm',
  brokerWasm: '/runtime/fetch_broker_wasm.wasm',
  capabilities: {{
    catalog_wasm: {{
      kind: 'wasm',
      bytes: capBytes,
      plan: wasmCapPlan,
      expectedDigest: CAP_EXPECTED_DIGEST,
      opId: 0,
    }},
    mutator_js: jsCap,
  }},
}});

async function runSecuritySuite() {{
  const results = {{}};

  // 1. Tampered .wasm capability digest must be rejected BEFORE instantiation.
  const tampered = new Uint8Array(capBytes);
  tampered[tampered.length - 1] ^= 0xff;
  try {{
    await verifyWasmCapability({{ kind: 'wasm', bytes: tampered, expectedDigest: CAP_EXPECTED_DIGEST }});
    results.tamperedDigestRejected = false;
  }} catch (e) {{
    results.tamperedDigestRejected = String(e.message || e).includes('CAP_DIGEST_MISMATCH');
    results.tamperedDigestError = String(e.message || e);
  }}

  // 2. Malicious .wasm capability importing env.fetch must be rejected by Module.imports check.
  try {{
    await verifyWasmCapability({{ kind: 'wasm', bytes: MALICIOUS_ENV_FETCH }});
    results.forbiddenImportRejected = false;
  }} catch (e) {{
    results.forbiddenImportRejected = String(e.message || e).includes('CAP_FORBIDDEN_IMPORT');
    results.forbiddenImportError = String(e.message || e);
  }}

  // 3. JS capability returning a callable function must be rejected by broker_check_data.
  const scratch1 = document.createElement('div');
  scratch1.hidden = true;
  document.body.appendChild(scratch1);
  const badCallableHandle = await mount(scratch1, {{
    config: '/bundle/manifest.json',
    actorWasm: '/runtime/actor_wasm_runtime.wasm',
    brokerWasm: '/runtime/fetch_broker_wasm.wasm',
    capabilities: {{
      catalog_wasm: {{
        kind: 'js',
        create() {{
          return {{
            async invoke() {{
              return {{ items: [], source: 'evil', leak: () => 42 }};
            }},
          }};
        }},
      }},
      mutator_js: jsCap,
    }},
  }});
  await new Promise((r) => setTimeout(r, 80));
  const badCallableStats = badCallableHandle.getStats();
  results.callableRejected = badCallableStats.dataOnlyRejections >= 1;
  results.callableRejectionsCount = badCallableStats.dataOnlyRejections;
  badCallableHandle.unmount();
  scratch1.remove();

  // 4. Adversarial JS capability attempting unauthorized /admin/secret & one-shot replay.
  let unauthCapError = '';
  let replayCapError = '';
  const scratch2 = document.createElement('div');
  scratch2.hidden = true;
  document.body.appendChild(scratch2);
  // A denial is sticky within an invocation. Exercise one-shot consumption
  // on a separate grant so its first request really reaches the test server.
  const startProbe = (unauthorized) => mount(scratch2, {{
    config: '/bundle/manifest.json',
    actorWasm: '/runtime/actor_wasm_runtime.wasm',
    brokerWasm: '/runtime/fetch_broker_wasm.wasm',
    capabilities: {{
      catalog_wasm: {{
        kind: 'js',
        create(ctx) {{
          return {{
            async invoke() {{
              if (unauthorized) {{
                try {{
                  await ctx.transport.fetch('/admin/secret', {{ method: 'GET' }});
                }} catch (e) {{
                  unauthCapError = String(e.message || e);
                }}
                return [];
              }}
              // Valid first fetch consumes the one-shot grant:
              const okResp = await ctx.transport.fetch('/api/catalog/list', {{
                method: 'POST',
                headers: {{ 'content-type': 'application/json' }},
                body: '{{}}',
              }});
              const parsed = await okResp.json();
              // Second fetch on same invocation must be Denied (one-shot replay):
              try {{
                await ctx.transport.fetch('/api/catalog/list', {{
                  method: 'POST',
                  headers: {{ 'content-type': 'application/json' }},
                  body: '{{}}',
                }});
              }} catch (e) {{
                replayCapError = String(e.message || e);
              }}
              return parsed.data;
            }},
          }};
        }},
      }},
      mutator_js: jsCap,
    }},
  }});
  for (const unauthorized of [true,false]) {{
    const probe = await startProbe(unauthorized);
    for (let i=0; i<200 && !(unauthorized ? unauthCapError : replayCapError); i++)
      await new Promise((r) => setTimeout(r, 10));
    probe.unmount();
  }}
  scratch2.remove();
  results.jsCapUnauthDenied = unauthCapError.includes('WASM_BROKER_DENIED');
  results.jsCapReplayDenied = replayCapError.includes('WASM_BROKER_DENIED');

  // 5. Direct broker unauthorized URL & replay checks on main handle.
  results.brokerUnauth = mainHandle.testUnauthorizedFetch('/admin/secret');
  results.brokerReplay = mainHandle.testReplayAttack();
  results.brokerAmbient = mainHandle.testAmbientAttack();

  // Render visual audit badges into the host panel for the screenshot.
  const grid = document.getElementById('audit-grid');
  grid.replaceChildren();
  const s = mainHandle.getStats();
  const pills = [
    ['Zero Actor JS / Zero SES', '0 B app.js · 0 B ses.js · CSP wasm-unsafe-eval'],
    ['Injected WASM Capability', `${{s.wasmCapCalls}} call(s) via gateway_capability_wasm.wasm`],
    ['Injected JS Capability', `${{s.jsCapCalls}} call(s) via broker-mediated JS cap`],
    ['Tampered Digest Rejected', results.tamperedDigestRejected ? 'PASS — CAP_DIGEST_MISMATCH before instantiate' : 'FAIL'],
    ['Forbidden Import Rejected', results.forbiddenImportRejected ? 'PASS — CAP_FORBIDDEN_IMPORT (env.fetch)' : 'FAIL'],
    ['Callable & Unauth/Replay', (results.callableRejected && results.jsCapUnauthDenied && results.jsCapReplayDenied) ? 'PASS — broker_check_data & O(1) Denied (0 hits)' : 'FAIL'],
  ];
  for (const [title, detail] of pills) {{
    const card = document.createElement('div');
    card.className = 'audit-pill';
    const strong = document.createElement('strong');
    strong.textContent = title;
    const span = document.createElement('span');
    span.textContent = detail;
    card.append(strong, span);
    grid.appendChild(card);
  }}

  return results;
}}

async function mountDragBoard() {{
  const {{ mount: mountDrag }} = await import('/drag/dom-shell.mjs');
  const el = document.createElement('div');
  el.id = 'drag-board-host';
  el.style.cssText = 'position:fixed;left:20px;top:20px;width:600px;background:#fff;z-index:9999;border:1px solid #ccc;';
  document.body.appendChild(el);
  const h = await mountDrag(el, {{
    config: '/drag/manifest.json',
    actorWasm: '/runtime/actor_wasm_runtime.wasm',
    brokerWasm: '/runtime/fetch_broker_wasm.wasm',
  }});
  return {{ handle: h, el }};
}}

globalThis.__WASM_TARGET_HARNESS__ = Object.freeze({{
  handle: mainHandle,
  jsCapInvocations,
  runSecuritySuite,
  mountDragBoard,
}});
document.documentElement.dataset.ready = 'true';
"#,
        cap_digest_json = serde_json::to_string(&cap_digest).unwrap(),
        malicious_bytes_json = serde_json::to_string(MALICIOUS_ENV_FETCH_WASM).unwrap(),
    );

    let mut static_files: BTreeMap<String, (&'static str, Vec<u8>)> = BTreeMap::new();
    static_files.insert(
        "/".to_owned(),
        ("text/html; charset=utf-8", host_html.as_bytes().to_vec()),
    );
    static_files.insert(
        "/host.css".to_owned(),
        ("text/css; charset=utf-8", host_css.as_bytes().to_vec()),
    );
    static_files.insert(
        "/host-mount.mjs".to_owned(),
        (
            "text/javascript; charset=utf-8",
            host_mount_mjs.into_bytes(),
        ),
    );
    if let Some(app_wir) = &bundle.app_wir {
        static_files.insert(
            "/bundle/app.wir".to_owned(),
            ("application/octet-stream", app_wir.clone()),
        );
    }
    for (name, bytes) in &bundle.binary_files {
        if name.ends_with(".wir") {
            static_files.insert(
                format!("/bundle/{name}"),
                ("application/octet-stream", bytes.clone()),
            );
        }
    }
    static_files.insert(
        "/bundle/app.css".to_owned(),
        (
            "text/css; charset=utf-8",
            bundle.app_css.as_bytes().to_vec(),
        ),
    );
    static_files.insert(
        "/bundle/dom-shell.mjs".to_owned(),
        (
            "text/javascript; charset=utf-8",
            bundle.dom_shell_mjs.as_bytes().to_vec(),
        ),
    );
    static_files.insert(
        "/bundle/manifest.json".to_owned(),
        ("application/json", bundle.manifest_json.as_bytes().to_vec()),
    );
    if let Some(app_wir) = &drag_bundle.app_wir {
        static_files.insert(
            "/drag/app.wir".to_owned(),
            ("application/octet-stream", app_wir.clone()),
        );
    }
    for (name, bytes) in &drag_bundle.binary_files {
        if name.ends_with(".wir") {
            static_files.insert(
                format!("/drag/{name}"),
                ("application/octet-stream", bytes.clone()),
            );
        }
    }
    static_files.insert(
        "/drag/dom-shell.mjs".to_owned(),
        (
            "text/javascript; charset=utf-8",
            drag_bundle.dom_shell_mjs.as_bytes().to_vec(),
        ),
    );
    for (name, text) in &drag_bundle.extra_text_files {
        if name.ends_with(".mjs") {
            static_files.insert(
                format!("/drag/{name}"),
                ("text/javascript; charset=utf-8", text.as_bytes().to_vec()),
            );
        }
    }
    static_files.insert(
        "/drag/manifest.json".to_owned(),
        (
            "application/json",
            drag_bundle.manifest_json.as_bytes().to_vec(),
        ),
    );
    static_files.insert(
        "/runtime/actor_wasm_runtime.wasm".to_owned(),
        ("application/wasm", actor_wasm),
    );
    static_files.insert(
        "/runtime/fetch_broker_wasm.wasm".to_owned(),
        ("application/wasm", broker_wasm),
    );
    static_files.insert(
        "/runtime/gateway_capability_wasm.wasm".to_owned(),
        ("application/wasm", cap_wasm),
    );

    let state = Arc::new(TestServerState {
        items: Mutex::new(vec![
            json!({ "id": "item-1", "name": "Glacier Relay", "kind": "wasm-capability" }),
            json!({ "id": "item-2", "name": "Bayou Station", "kind": "wasm-capability" }),
        ]),
        list_hits: AtomicUsize::new(0),
        add_hits: AtomicUsize::new(0),
        unauthorized_hits: AtomicUsize::new(0),
        static_files,
    });
    let srv = LoopbackServer::start(state.clone());
    let origin = srv.origin();

    let browser_bin = find_browser();
    let work_dir = unique_temp_dir("cdp");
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
    let test_res = (|| -> Result<(), Box<dyn std::error::Error>> {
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

        cdp.call("Page.navigate", json!({ "url": format!("{origin}/") }))?;
        wait_until(
            &mut cdp,
            "document.documentElement.dataset.ready === 'true' && document.querySelectorAll('#app .item').length >= 2",
            "WASM-compiled actor did not render initial WASM-capability catalog items",
        )?;

        // 1. Assert 0 B app.js and 0 B ses.js loaded!
        let resources = cdp.eval_json(
            "performance.getEntriesByType('resource').map(e => ({ name: e.name, bytes: e.transferSize || e.encodedBodySize || 0 }))",
        )?;
        let res_arr = resources.as_array().ok_or("missing resource entries")?;
        for entry in res_arr {
            let url = entry["name"].as_str().unwrap_or("");
            assert!(!url.contains("app.js"), "must not load app.js: {url}");
            assert!(!url.contains("ses.js"), "must not load ses.js: {url}");
        }
        assert!(
            res_arr
                .iter()
                .any(|e| e["name"].as_str().unwrap_or("").ends_with("dom-shell.mjs")),
            "expected dom-shell.mjs to be loaded"
        );
        assert!(
            res_arr
                .iter()
                .any(|e| e["name"].as_str().unwrap_or("").ends_with(".wir")),
            "expected the manifest's actor WIR to be loaded"
        );

        // 2. Verify initial query executed through the injected WASM capability!
        let initial_stats = cdp.eval_json("window.__WASM_TARGET_HARNESS__.handle.getStats()")?;
        assert!(
            initial_stats["wasmCapCalls"].as_u64().unwrap_or(0) >= 1,
            "expected injected WASM capability call: {initial_stats}"
        );
        assert_eq!(initial_stats["compiledActorJsBytes"].as_u64(), Some(0));
        assert_eq!(initial_stats["sesJsBytes"].as_u64(), Some(0));
        assert!(state.list_hits.load(Ordering::SeqCst) >= 1);
        let source_text = cdp
            .eval_json("document.querySelector('#app .source-meta')?.textContent || ''")?
            .as_str()
            .unwrap_or("")
            .to_owned();
        assert!(
            source_text.contains("gateway_capability_wasm.wasm"),
            "expected WASM-unwrapped source text, got: {source_text}"
        );

        // 3. Type into controlled input and click Add -> triggers injected JS capability,
        //    which posts to /api/catalog/add through fetch_broker_wasm.wasm, then refreshes
        //    via the injected WASM capability!
        cdp.eval_json("document.querySelector('#app .draft-input').focus()")?;
        for ch in "Cobalt Relay".chars() {
            cdp.dispatch_char(ch)?;
        }
        cdp.eval_json("document.querySelector('#app .add-btn').click()")?;
        wait_until(
            &mut cdp,
            "Array.from(document.querySelectorAll('#app li')).some((li) => (li.textContent || '').includes('Cobalt Relay')) && document.body.innerText.includes('Added via JS capability: Cobalt Relay')",
            "intermixed JS capability mutation + WASM capability refresh did not update DOM",
        )?;

        let after_stats = cdp.eval_json("window.__WASM_TARGET_HARNESS__.handle.getStats()")?;
        assert!(
            after_stats["wasmCapCalls"].as_u64().unwrap_or(0) >= 2,
            "expected >= 2 WASM capability calls (initial + refresh): {after_stats}"
        );
        assert_eq!(
            after_stats["jsCapCalls"].as_u64(),
            Some(1),
            "expected 1 injected JS capability call: {after_stats}"
        );
        assert_eq!(state.add_hits.load(Ordering::SeqCst), 1);

        // 4. Run negative security suite in real Chrome!
        let sec = cdp.eval_promise("window.__WASM_TARGET_HARNESS__.runSecuritySuite()")?;
        assert_eq!(
            sec["tamperedDigestRejected"].as_bool(),
            Some(true),
            "tampered digest was not rejected: {sec}"
        );
        assert_eq!(
            sec["forbiddenImportRejected"].as_bool(),
            Some(true),
            "forbidden env.fetch import was not rejected: {sec}"
        );
        assert_eq!(
            sec["callableRejected"].as_bool(),
            Some(true),
            "JS capability returning callable was not rejected by broker_check_data: {sec}"
        );
        assert_eq!(
            sec["jsCapUnauthDenied"].as_bool(),
            Some(true),
            "unauthorized URL in JS cap was not denied: {sec}"
        );
        assert_eq!(
            sec["jsCapReplayDenied"].as_bool(),
            Some(true),
            "one-shot replay in JS cap was not denied: {sec}"
        );
        assert_eq!(sec["brokerUnauth"]["denied"].as_bool(), Some(true));
        assert_eq!(sec["brokerReplay"]["denied"].as_bool(), Some(true));
        assert_eq!(sec["brokerAmbient"]["denied"].as_bool(), Some(true));

        // ZERO unauthorized HTTP server hits!
        assert_eq!(
            state.unauthorized_hits.load(Ordering::SeqCst),
            0,
            "broker allowed an unauthorized HTTP request to reach the server!"
        );
        assert!(
            cdp.console_errors.is_empty(),
            "unexpected browser console errors: {:?}",
            cdp.console_errors
        );

        // 5. Capture 1280x860 screenshot!
        if let Some(shot_path) = env::var_os("WODGET_WASM_TARGET_SCREENSHOT") {
            let path = PathBuf::from(shot_path);
            save_screenshot(&mut cdp, &path)?;
            println!(
                "Screenshot: {} | First-class WASM-compiled actor with intermixed WASM + JS capabilities and zero SES",
                path.display()
            );
        }

        // 6. Verify Classic-parity pointer drag preview & destination column highlight (`data-drag-over="true"`).
        cdp.eval_promise("window.__WASM_TARGET_HARNESS__.mountDragBoard().then(r => { window.__DRAG_BOARD__ = r; return true; })")?;
        wait_until(
            &mut cdp,
            "document.querySelector('#drag-board-host .col-todo .handle') !== null",
            "drag board did not mount",
        )?;
        let coords = cdp.eval_json(
            r#"(() => {
              const src = document.querySelector('#drag-board-host .col-todo .handle').getBoundingClientRect();
              const dst = document.querySelector('#drag-board-host .col-done').getBoundingClientRect();
              return { sx: src.left + src.width / 2, sy: src.top + src.height / 2, dx: dst.left + dst.width / 2, dy: dst.top + dst.height / 2 };
            })()"#,
        )?;
        let (sx, sy) = (
            coords["sx"].as_f64().unwrap(),
            coords["sy"].as_f64().unwrap(),
        );
        let (dx, dy) = (
            coords["dx"].as_f64().unwrap(),
            coords["dy"].as_f64().unwrap(),
        );
        cdp.call(
            "Input.dispatchMouseEvent",
            json!({ "type": "mousePressed", "x": sx, "y": sy, "button": "left", "clickCount": 1 }),
        )?;
        cdp.call(
            "Input.dispatchMouseEvent",
            json!({ "type": "mouseMoved", "x": dx, "y": dy, "button": "left", "buttons": 1 }),
        )?;
        let mid_drag = cdp.eval_json(
            r#"(() => {
              const handle = document.querySelector('#drag-board-host .col-todo .handle');
              const todo = document.querySelector('#drag-board-host .col-todo');
              const done = document.querySelector('#drag-board-host .col-done');
              const layer = document.querySelector('.lab-drag-layer');
              const hasOverlay = !!(layer && layer.shadowRoot && layer.shadowRoot.querySelector('.lab-drag-overlay'));
              return {
                dragging: handle ? handle.getAttribute('data-dragging') : null,
                todoOver: todo ? todo.getAttribute('data-drag-over') : null,
                doneOver: done ? done.getAttribute('data-drag-over') : null,
                doneOutline: done ? getComputedStyle(done).outlineStyle : '',
                hasOverlay,
              };
            })()"#,
        )?;
        assert_eq!(
            mid_drag["dragging"].as_str(),
            Some("true"),
            "source missing data-dragging=true: {mid_drag}"
        );
        assert_eq!(
            mid_drag["todoOver"].as_str(),
            None,
            "source column should not highlight: {mid_drag}"
        );
        assert_eq!(
            mid_drag["doneOver"].as_str(),
            Some("true"),
            "destination column missing data-drag-over=true: {mid_drag}"
        );
        assert_eq!(
            mid_drag["hasOverlay"].as_bool(),
            Some(true),
            "missing floating .lab-drag-overlay clone: {mid_drag}"
        );
        assert_eq!(
            mid_drag["doneOutline"].as_str(),
            Some("solid"),
            "destination column outline not applied: {mid_drag}"
        );
        cdp.call(
            "Input.dispatchMouseEvent",
            json!({ "type": "mouseReleased", "x": dx, "y": dy, "button": "left", "clickCount": 1 }),
        )?;
        wait_until(
            &mut cdp,
            "document.querySelector('#drag-board-host .col-done .handle') !== null && document.querySelector('#drag-board-host .col-done').getAttribute('data-drag-over') === null && document.querySelector('.lab-drag-layer') === null",
            "drag drop did not move card to destination column or clear drag visuals",
        )?;
        cdp.eval_json(
            "window.__DRAG_BOARD__.handle.unmount(); window.__DRAG_BOARD__.el.remove(); true",
        )?;

        println!(
            "WASM_TARGET_CDP_PASS: wasmCapCalls={} jsCapCalls={} dispatches={} blockedAttacks={} unauthorizedHits=0 appJsBytes=0 sesJsBytes=0 actorMemBytes={} brokerMemBytes={} dragHighlight=PASS",
            after_stats["wasmCapCalls"],
            after_stats["jsCapCalls"],
            after_stats["dispatches"],
            after_stats["blockedAttacks"],
            after_stats["actorMemoryBytes"],
            after_stats["brokerMemoryBytes"]
        );
        let _ = cdp.call("Browser.close", json!({}));
        Ok(())
    })();

    for _ in 0..25 {
        if let Ok(Some(_)) = child.try_wait() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
    for _ in 0..25 {
        if let Ok(Some(_)) = child.try_wait() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = fs::remove_dir_all(&work_dir);
    if let Err(err) = test_res {
        panic!("real Chromium WASM target test failed: {err}");
    }
}

#[test]
#[ignore = "requires real Chromium and built actor_wasm_runtime.wasm + fetch_broker_wasm.wasm + gateway_capability_wasm.wasm"]
fn real_chromium_remediation_all_ten_findings_live_in_browser() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let actor_wasm_path = locate_or_build_wasm(
        &repo_root,
        "WODGET_ACTOR_WASM",
        "crates/actor-wasm-runtime",
        "actor_wasm_runtime.wasm",
    );
    let broker_wasm_path = locate_or_build_wasm(
        &repo_root,
        "WODGET_BROKER_WASM",
        "crates/fetch-broker-wasm",
        "fetch_broker_wasm.wasm",
    );
    let cap_wasm_path = locate_or_build_wasm(
        &repo_root,
        "WODGET_CAP_WASM",
        "crates/gateway-capability-wasm",
        "gateway_capability_wasm.wasm",
    );

    let actor_wasm = fs::read(&actor_wasm_path).unwrap();
    let broker_wasm = fs::read(&broker_wasm_path).unwrap();
    let cap_wasm = fs::read(&cap_wasm_path).unwrap();
    let cap_digest = sha256_hex(&cap_wasm);

    // ------------------------------------------------------------------------
    // Bundle A (Findings #3 & #4): Real `examples/p4-company.wodget` (Wire GET
    // bodyless `/api/companies/{id}`, Wire PATCH `changes` body projection,
    // `Outcome::Unknown` on HTTP 500 vs `Outcome::Failed` on HTTP 403).
    // ------------------------------------------------------------------------
    let p4_source = fs::read_to_string(repo_root.join("examples/p4-company.wodget")).unwrap();
    let p4_policy = WodgetPolicy::from_json(
        &fs::read_to_string(repo_root.join("examples/p4-company-policy.json")).unwrap(),
    )
    .unwrap();
    let mut p4_bundle = compile_wasm_embed(&p4_source, &p4_policy, Profile::Legacy)
        .expect("compile p4-company to WASM embed");

    // ------------------------------------------------------------------------
    // Bundle B (Findings #1, #2, #6, #7, #8 + Pass 2 #2/#4/#5/#7/#8/#9):
    // Two-actor app + redirect probe + Wire query-name spoofing + exact 64-bit
    // integer `9007199254740993` + schema/malformed JSON settlement (both query
    // error and dispatched mutation `Outcome::Unknown`) + DOM-install external
    // link href validation + scope-generation unmount cancellation + >4,100
    // live broker frames on one mount.
    // ------------------------------------------------------------------------
    let multi_source = r#"
app "Live Remediation Suite" {
  layout main;
  type BigInt64 = integer { bits: 64; signed: true; };
  record Key { id: text; }
  record Doc { id: text; title: text; seq: BigInt64; }
  record SaveReq { id: text; title: text; }
  record SaveOk { ok: bool; }
  record ChildReq { tag: text; }
  record ChildResp { label: text; }
  record SearchReq { q: text; }
  record SearchResp { found: text; }
  record Opened {}
  record Empty {}
  record PrefOut { value: option<text>; }
  record CommitBody { tag: text; }
  record CommitReq { body: patch<CommitBody>; }
  record CommitOk { seq: BigInt64; }
  record CommitRefused { reason: text; }
  union CommitReceipt {
    Applied(CommitOk);
    Refused(CommitRefused);
  }

  capability read_doc query(Key) -> Doc;
  capability write_doc mutation(SaveReq) -> SaveOk;
  capability commit_seq mutation(CommitReq) -> CommitReceipt;
  capability redir_probe query(Key) -> Doc;
  capability slow_child query(ChildReq) -> ChildResp;
  capability search_docs query(SearchReq) -> SearchResp;
  capability open_ext mutation(text) -> Opened;
  capability read_pref query(Empty) -> PrefOut;
  capability write_pref mutation(text) -> PrefOut;

  component ChildPanel {
    event trigger: bool;
    view {
      <div class="child-panel">
        <button class="child-run" on:click={trigger(true)}>Run Scoped</button>
      </div>
    }
  }

  actor reader {
    uses read_doc, redir_probe, slow_child, search_docs, open_ext, read_pref, write_pref;
    state show_child: bool = true;
    state child_label: text = "idle";
    state redir_status: text = "idle";
    state good_href: text = "https://docs.example.test/ok";
    state bad_href: text = "https://evil.example.test/phish";
    state pref_val: text = "unread";
    state pref_err: text = "none";
    resource doc: Doc = read_doc(Key { id: "d1" });
    resource search_res: SearchResp = search_docs(SearchReq { q: "alpha" });

    action reload_doc() {
      refresh doc;
    }

    action write_reader_pref() {
      await settled r = write_pref("alpha");
      match (r) {
        Returned(v) => { set pref_val = value_or(v.value, ""); set pref_err = "ok"; }
        Failed(_) => { set pref_err = "failed"; }
        Unknown(_) => { set pref_err = "unknown"; }
        Cancelled => { set pref_err = "cancelled"; }
      }
    }

    action write_reader_pref_big() {
      await settled r = write_pref("this-exceeds-24-bytes-limit");
      match (r) {
        Returned(v) => { set pref_val = value_or(v.value, ""); set pref_err = "big_ok"; }
        Failed(_) => { set pref_err = "budget_rejected"; }
        Unknown(_) => { set pref_err = "big_unknown"; }
        Cancelled => { set pref_err = "cancelled"; }
      }
    }

    action read_reader_pref() {
      await settled r = read_pref(Empty {});
      match (r) {
        Returned(v) => { set pref_val = value_or(v.value, "empty"); }
        Failed(_) => { set pref_val = "read_failed"; }
        Unknown(_) => { set pref_val = "read_unknown"; }
        Cancelled => { set pref_val = "cancelled"; }
      }
    }

    action probe_redirect() {
      await settled r = redir_probe(Key { id: "r1" });
      match (r) {
        Returned(_) => { set redir_status = "followed"; }
        Failed(_) => { set redir_status = "blocked"; }
        Unknown(_) => { set redir_status = "unknown"; }
        Cancelled => { set redir_status = "cancelled"; }
      }
    }

    action toggle_child() {
      set show_child = !show_child;
    }

    action run_scoped() concurrency drop lifetime scope {
      await settled r = slow_child(ChildReq { tag: "scoped" });
      match (r) {
        Returned(v) => { set child_label = v.label; }
        Failed(_) => { set child_label = "failed"; }
        Unknown(_) => { set child_label = "unknown"; }
        Cancelled => { set child_label = "cancelled"; }
      }
    }

    view {
      <section class="reader-box">
        <span class="doc-status">{doc.status}</span>
        <span class="doc-title">{value_or(doc.data, Doc { id: "", title: "none", seq: BigInt64::literal("0") }).title}</span>
        <span class="doc-seq">{text(value_or(doc.data, Doc { id: "", title: "none", seq: BigInt64::literal("0") }).seq)}</span>
        <span class="search-out">{value_or(search_res.data, SearchResp { found: "pending" }).found}</span>
        <a class="ext-good" external:open_ext={good_href}>Good External</a>
        <a class="ext-bad" external:open_ext={bad_href}>Bad External</a>
        <button class="btn-reader-pref-write" on:click={write_reader_pref()}>Write Reader Pref</button>
        <button class="btn-reader-pref-big" on:click={write_reader_pref_big()}>Write Big Pref</button>
        <button class="btn-reader-pref-read" on:click={read_reader_pref()}>Read Reader Pref</button>
        <span class="reader-pref-val">{pref_val}</span>
        <span class="reader-pref-err">{pref_err}</span>
        <button class="btn-reload-doc" on:click={reload_doc()}>Reload Doc</button>
        <button class="btn-redir" on:click={probe_redirect()}>Probe Redirect</button>
        <span class="redir-status">{redir_status}</span>
        <button class="btn-toggle-child" on:click={toggle_child()}>Toggle Child</button>
        <span class="child-label">{child_label}</span>
        {#if show_child}
          <ChildPanel on:trigger={run_scoped()}></ChildPanel>
        {/if}
      </section>
    }
  }

  actor editor {
    uses read_doc, write_doc, commit_seq, read_pref, write_pref;
    state saved_msg: text = "unsaved";
    state commit_msg: text = "idle";
    state ed_pref_val: text = "unread";
    action do_save() {
      await settled r = write_doc(SaveReq { id: "d1", title: "By Editor" });
      match (r) {
        Returned(v) => { set saved_msg = if v.ok then "editor_saved" else "not_ok"; }
        Failed(_) => { set saved_msg = "editor_failed"; }
        Unknown(_) => { set saved_msg = "editor_unknown"; }
        Cancelled => { set saved_msg = "editor_cancelled"; }
      }
    }
    action do_commit_v2() {
      await settled r = commit_seq(CommitReq { body: patch CommitBody { tag: "v2" } });
      match (r) {
        Returned(receipt) => {
          match (receipt) {
            Applied(ok) => { set commit_msg = "applied:" + text(ok.seq); }
            Refused(err) => { set commit_msg = "refused:" + err.reason; }
          }
        }
        Failed(_) => { set commit_msg = "commit_failed"; }
        Unknown(_) => { set commit_msg = "commit_unknown"; }
        Cancelled => { set commit_msg = "commit_cancelled"; }
      }
    }
    action read_editor_pref() {
      await settled r = read_pref(Empty {});
      match (r) {
        Returned(v) => { set ed_pref_val = value_or(v.value, "empty"); }
        Failed(_) => { set ed_pref_val = "read_failed"; }
        Unknown(_) => { set ed_pref_val = "read_unknown"; }
        Cancelled => { set ed_pref_val = "cancelled"; }
      }
    }
    action write_editor_pref() {
      await settled r = write_pref("beta");
      match (r) {
        Returned(v) => { set ed_pref_val = value_or(v.value, ""); }
        Failed(_) => { set ed_pref_val = "write_failed"; }
        Unknown(_) => { set ed_pref_val = "write_unknown"; }
        Cancelled => { set ed_pref_val = "cancelled"; }
      }
    }
    view {
      <section class="editor-box">
        <button class="btn-editor-save" on:click={do_save()}>Editor Save</button>
        <span class="editor-status">{saved_msg}</span>
        <button class="btn-commit-v2" on:click={do_commit_v2()}>Commit V2</button>
        <span class="commit-status">{commit_msg}</span>
        <button class="btn-editor-pref-read" on:click={read_editor_pref()}>Read Editor Pref</button>
        <button class="btn-editor-pref-write" on:click={write_editor_pref()}>Write Editor Pref</button>
        <span class="editor-pref-val">{ed_pref_val}</span>
      </section>
    }
  }
}
"#;
    let multi_policy = WodgetPolicy::from_json(
        r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "scalars": {
    "BigInt64": { "kind": "integer", "bits": 64, "signed": true }
  },
  "records": {
    "Key": { "id": "text" },
    "Doc": { "id": "text", "title": "text", "seq": { "record": "BigInt64" } },
    "SaveReq": { "id": "text", "title": "text" },
    "SaveOk": { "ok": "bool" },
    "ChildReq": { "tag": "text" },
    "ChildResp": { "label": "text" },
    "SearchReq": { "q": "text" },
    "SearchResp": { "found": "text" },
    "Opened": {},
    "Empty": {},
    "PrefOut": { "value": { "option": "text" } },
    "CommitBody": { "tag": "text" },
    "CommitReq": { "body": { "patch": { "record": "CommitBody" } } },
    "CommitOk": { "seq": { "record": "BigInt64" } },
    "CommitRefused": { "reason": "text" }
  },
  "unions": {
    "CommitReceipt": {
      "Applied": { "record": "CommitOk" },
      "Refused": { "record": "CommitRefused" }
    }
  },
  "providers": {
    "docs_read": { "transport": "json", "path": "/api/rem/doc" },
    "docs_write": { "transport": "json", "path": "/api/rem/write" },
    "commit_v2_api": {
      "transport": "wire",
      "path": "/api/rem/commit-v2",
      "configuration": {
        "schema_version": 2,
        "operation_id": "rem.commit_seq",
        "method": "PATCH",
        "parameters": [],
        "body": { "field": "body", "nonempty": true },
        "request_bytes": 512,
        "response_bytes": 512,
        "responses": [
          { "status": 200, "variant": "Applied", "effect": "applied", "body": "json" },
          { "status": 409, "variant": "Refused", "effect": "not_applied", "body": "json" }
        ]
      }
    },
    "redir_api": { "transport": "json", "path": "/api/rem/redirect" },
    "slow_api": { "transport": "json", "path": "/api/rem/slow" },
    "search_api": {
      "transport": "wire",
      "path": "/api/rem/search",
      "configuration": {
        "schema_version": 1,
        "operation_id": "rem.search_docs",
        "method": "GET",
        "parameters": [
          { "location": "query", "field": "q", "name": "q" }
        ],
        "request_bytes": 1024,
        "response_bytes": 4096
      }
    },
    "open_ext": {
      "transport": "host",
      "adapter": "external_open",
      "configuration": { "hosts": ["docs.example.test"] }
    },
    "read_pref": {
      "transport": "host",
      "adapter": "preference_read",
      "configuration": {
        "namespace": "rem-p3",
        "key": "draft",
        "session": "s1",
        "version": 1,
        "max_bytes": 24,
        "scope": "actor"
      }
    },
    "write_pref": {
      "transport": "host",
      "adapter": "preference_write",
      "configuration": {
        "namespace": "rem-p3",
        "key": "draft",
        "session": "s1",
        "version": 1,
        "max_bytes": 24,
        "scope": "actor"
      }
    }
  },
  "operations": {
    "read_doc": { "kind": "query", "input": { "record": "Key" }, "output": { "record": "Doc" }, "binding": "docs_read" },
    "write_doc": { "kind": "mutation", "input": { "record": "SaveReq" }, "output": { "record": "SaveOk" }, "binding": "docs_write" },
    "commit_seq": { "kind": "mutation", "input": { "record": "CommitReq" }, "output": { "record": "CommitReceipt" }, "binding": "commit_v2_api" },
    "redir_probe": { "kind": "query", "input": { "record": "Key" }, "output": { "record": "Doc" }, "binding": "redir_api" },
    "slow_child": { "kind": "query", "input": { "record": "ChildReq" }, "output": { "record": "ChildResp" }, "binding": "slow_api" },
    "search_docs": { "kind": "query", "input": { "record": "SearchReq" }, "output": { "record": "SearchResp" }, "binding": "search_api" },
    "open_ext": { "kind": "mutation", "input": "text", "output": { "record": "Opened" }, "binding": "open_ext" },
    "read_pref": { "kind": "query", "input": { "record": "Empty" }, "output": { "record": "PrefOut" }, "binding": "read_pref" },
    "write_pref": { "kind": "mutation", "input": "text", "output": { "record": "PrefOut" }, "binding": "write_pref" }
  },
  "actors": {
    "reader": { "reads": [], "uses": ["read_doc", "redir_probe", "slow_child", "search_docs", "open_ext", "read_pref", "write_pref"] },
    "editor": { "reads": [], "uses": ["read_doc", "write_doc", "commit_seq", "read_pref", "write_pref"] }
  }
}"#,
    )
    .expect("parse multi remediation policy");
    let mut multi_bundle = compile_wasm_embed(multi_source, &multi_policy, Profile::Uix1)
        .expect("compile multi remediation bundle");

    // ------------------------------------------------------------------------
    // Bundle C (Pass 1 #5/#10 + Pass 2 #1/#3): Admitted `Transport::Neutral`
    // ConfinedWasm bundle with TWO DISTINCT LOOPBACK SERVERS:
    //   - App Server (`127.0.0.1:app_port`): serves `/nested/sub/app/...`
    //   - Approved API Server (`127.0.0.1:api_port`, CORS allowed for app origin):
    //     ONLY `http://127.0.0.1:api_port` is approved in the neutral transport plan!
    // Asserts ONLY the API Server receives `/api/rem/notes` while the App Server
    // sees 0 API hits!
    // ------------------------------------------------------------------------
    let api_listener =
        TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0)).unwrap();
    let api_addr = api_listener.local_addr().unwrap();
    api_listener.set_nonblocking(true).unwrap();
    let app_listener =
        TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0)).unwrap();
    let rem_addr = app_listener.local_addr().unwrap();
    app_listener.set_nonblocking(true).unwrap();

    let serve_listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let serve_port = serve_listener.local_addr().unwrap().port();
    let serve_origin = format!("http://127.0.0.1:{serve_port}");

    let app_origin = format!("http://127.0.0.1:{}", rem_addr.port());
    let neutral_origin = format!("http://127.0.0.1:{}", api_addr.port());

    let api_notes_hits = Arc::new(AtomicUsize::new(0));
    let api_oversize_mode = Arc::new(AtomicBool::new(false));
    let api_oversize_hits = Arc::new(AtomicUsize::new(0));
    let api_search_targets: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let api_mut_mode = Arc::new(AtomicUsize::new(0));
    let api_mut_hits = Arc::new(AtomicUsize::new(0));
    let api_unauthorized_hits = Arc::new(AtomicUsize::new(0));
    let stop_api = Arc::new(AtomicBool::new(false));
    let stop_api_bg = stop_api.clone();
    let api_notes_bg = api_notes_hits.clone();
    let api_oversize_mode_bg = api_oversize_mode.clone();
    let api_oversize_hits_bg = api_oversize_hits.clone();
    let api_search_targets_bg = api_search_targets.clone();
    let api_mut_mode_bg = api_mut_mode.clone();
    let api_mut_hits_bg = api_mut_hits.clone();
    let api_unauth_bg = api_unauthorized_hits.clone();
    let cors_app_origin = app_origin.clone();
    let cors_serve_origin = serve_origin.clone();
    let api_thread = thread::spawn(move || {
        while !stop_api_bg.load(Ordering::Relaxed) {
            match api_listener.accept() {
                Ok((mut stream, _)) => {
                    let notes_hits = api_notes_bg.clone();
                    let oversize_mode = api_oversize_mode_bg.clone();
                    let oversize_hits = api_oversize_hits_bg.clone();
                    let search_targets = api_search_targets_bg.clone();
                    let mut_mode = api_mut_mode_bg.clone();
                    let mut_hits = api_mut_hits_bg.clone();
                    let unauth_hits = api_unauth_bg.clone();
                    let allow_app = cors_app_origin.clone();
                    let allow_serve = cors_serve_origin.clone();
                    thread::spawn(move || {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                        let mut buf = Vec::new();
                        let mut tmp = [0u8; 4096];
                        let header_end;
                        loop {
                            match stream.read(&mut tmp) {
                                Ok(0) | Err(_) => return,
                                Ok(n) => {
                                    buf.extend_from_slice(&tmp[..n]);
                                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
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
                        let raw_target = parts.next().unwrap_or("/").to_owned();
                        let path = raw_target.split('?').next().unwrap_or("/").to_owned();
                        let mut req_origin = String::new();
                        let mut content_len = 0usize;
                        for line in lines {
                            if let Some((k, v)) = line.split_once(':') {
                                if k.eq_ignore_ascii_case("origin") {
                                    req_origin = v.trim().to_owned();
                                } else if k.eq_ignore_ascii_case("content-length") {
                                    content_len = v.trim().parse().unwrap_or(0);
                                }
                            }
                        }
                        while buf.len() < header_end + content_len {
                            match stream.read(&mut tmp) {
                                Ok(0) | Err(_) => break,
                                Ok(n) => buf.extend_from_slice(&tmp[..n]),
                            }
                        }
                        let allow_origin = if req_origin == allow_serve {
                            allow_serve.as_str()
                        } else {
                            allow_app.as_str()
                        };
                        if method == "OPTIONS"
                            && matches!(
                                path.as_str(),
                                "/api/rem/notes"
                                    | "/api/rem/notes/search"
                                    | "/api/rem/notes/mutate"
                            )
                        {
                            let resp = format!(
                                "HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: {allow_origin}\r\nAccess-Control-Allow-Methods: GET, POST, OPTIONS\r\nAccess-Control-Allow-Headers: content-type\r\nAccess-Control-Expose-Headers: x-app-applied, x-app-refused\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            );
                            let _ = stream.write_all(resp.as_bytes());
                            return;
                        }
                        if method == "GET" && path == "/api/rem/notes" {
                            notes_hits.fetch_add(1, Ordering::SeqCst);
                            let payload: Vec<u8> = if oversize_mode.load(Ordering::SeqCst) {
                                oversize_hits.fetch_add(1, Ordering::SeqCst);
                                format!(
                                    r#"[{{"id":"n-big","body":"OVERSIZED_{}"}}]"#,
                                    "X".repeat(512)
                                )
                                .into_bytes()
                            } else {
                                br#"[{"id":"n1","body":"Confined Neutral Subpath OK"}]"#.to_vec()
                            };
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nAccess-Control-Allow-Origin: {allow_origin}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                payload.len()
                            );
                            let _ = stream.write_all(resp.as_bytes());
                            let _ = stream.write_all(&payload);
                            return;
                        }
                        if method == "GET" && path == "/api/rem/notes/search" {
                            search_targets.lock().unwrap().push(raw_target.to_owned());
                            let payload = br#"[{"id":"nq","body":"EmptyQueryPreserved"}]"#;
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nAccess-Control-Allow-Origin: {allow_origin}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                payload.len()
                            );
                            let _ = stream.write_all(resp.as_bytes());
                            let _ = stream.write_all(payload);
                            return;
                        }
                        if method == "POST" && path == "/api/rem/notes/mutate" {
                            mut_hits.fetch_add(1, Ordering::SeqCst);
                            match mut_mode.load(Ordering::SeqCst) {
                                0 => {
                                    // Unmatched 403 (missing x-app-refused: yes) -> Outcome::Unknown!
                                    let payload = br#"{"error":"unmatched-403"}"#;
                                    let resp = format!(
                                        "HTTP/1.1 403 Forbidden\r\nContent-Type: application/json\r\nAccess-Control-Allow-Origin: {allow_origin}\r\nAccess-Control-Expose-Headers: x-app-applied, x-app-refused\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                        payload.len()
                                    );
                                    let _ = stream.write_all(resp.as_bytes());
                                    let _ = stream.write_all(payload);
                                }
                                1 => {
                                    // Matched 403 (with x-app-refused: yes) -> not_applied -> Outcome::Failed!
                                    let payload = br#"{"error":"matched-403"}"#;
                                    let resp = format!(
                                        "HTTP/1.1 403 Forbidden\r\nContent-Type: application/json\r\nx-app-refused: yes\r\nAccess-Control-Allow-Origin: {allow_origin}\r\nAccess-Control-Expose-Headers: x-app-applied, x-app-refused\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                        payload.len()
                                    );
                                    let _ = stream.write_all(resp.as_bytes());
                                    let _ = stream.write_all(payload);
                                }
                                2 => {
                                    // Unmatched 200 (missing x-app-applied: yes) -> Outcome::Unknown!
                                    let payload = br#"{"id":"m1","body":"Unmatched200"}"#;
                                    let resp = format!(
                                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nAccess-Control-Allow-Origin: {allow_origin}\r\nAccess-Control-Expose-Headers: x-app-applied, x-app-refused\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                        payload.len()
                                    );
                                    let _ = stream.write_all(resp.as_bytes());
                                    let _ = stream.write_all(payload);
                                }
                                3 => {
                                    // Exceeds deadline_ms (250ms) -> abort -> Outcome::Unknown!
                                    thread::sleep(Duration::from_millis(750));
                                    let payload = br#"{"id":"m1","body":"TooLate"}"#;
                                    let resp = format!(
                                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-app-applied: yes\r\nAccess-Control-Allow-Origin: {allow_origin}\r\nAccess-Control-Expose-Headers: x-app-applied, x-app-refused\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                        payload.len()
                                    );
                                    let _ = stream.write_all(resp.as_bytes());
                                    let _ = stream.write_all(payload);
                                }
                                5 => {
                                    // Pass 4 #5a: HTTP 409 matches status + header + body_sha256 for a `not_applied`
                                    // rule expecting `failed(denied)`, while gateway_capability_wasm emits
                                    // `failed(conflict)` -> typed completion mismatch MUST settle as Outcome::Unknown!
                                    let payload = br#"{"error":"code-mismatch-409"}"#;
                                    let resp = format!(
                                        "HTTP/1.1 409 Conflict\r\nContent-Type: application/json\r\nx-app-refused: mismatch\r\nAccess-Control-Allow-Origin: {allow_origin}\r\nAccess-Control-Expose-Headers: x-app-applied, x-app-refused\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                        payload.len()
                                    );
                                    let _ = stream.write_all(resp.as_bytes());
                                    let _ = stream.write_all(payload);
                                }
                                _ => {
                                    // Matched 200 (with x-app-applied: yes) -> Returned!
                                    let payload = br#"{"id":"m1","body":"MutatedOK"}"#;
                                    let resp = format!(
                                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-app-applied: yes\r\nAccess-Control-Allow-Origin: {allow_origin}\r\nAccess-Control-Expose-Headers: x-app-applied, x-app-refused\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                        payload.len()
                                    );
                                    let _ = stream.write_all(resp.as_bytes());
                                    let _ = stream.write_all(payload);
                                }
                            }
                            return;
                        }
                        unauth_hits.fetch_add(1, Ordering::SeqCst);
                        let resp = format!(
                            "HTTP/1.1 403 Forbidden\r\nContent-Type: application/json\r\nAccess-Control-Allow-Origin: {allow_origin}\r\nContent-Length: 21\r\nConnection: close\r\n\r\n{{\"error\":\"forbidden\"}}"
                        );
                        let _ = stream.write_all(resp.as_bytes());
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });

    let neutral_source = r#"
app "Neutral Subpath App" {
  layout main;
  record Note { id: text; body: text; }
  record SearchNoteReq { q: option<text>; }
  record MutNoteReq { id: text; }
  capability list_notes query(text) -> list<Note>;
  capability search_notes query(SearchNoteReq) -> list<Note>;
  capability mutate_note mutation(MutNoteReq) -> Note;
  actor notes {
    uses list_notes, search_notes, mutate_note;
    state search_null_status: text = "idle";
    state search_empty_out: text = "idle";
    state mut_status: text = "idle";
    resource all_notes: list<Note> = list_notes("");
    action reload_notes() {
      refresh all_notes;
    }
    action search_null() {
      await settled r = search_notes(SearchNoteReq { q: null });
      match (r) {
        Returned(_) => { set search_null_status = "unexpected_ok"; }
        Failed(_) => { set search_null_status = "rejected"; }
        Unknown(_) => { set search_null_status = "unknown"; }
        Cancelled => { set search_null_status = "cancelled"; }
      }
    }
    action search_empty() {
      await settled r = search_notes(SearchNoteReq { q: "" });
      match (r) {
        Returned(rows) => {
          set search_empty_out = value_or(item_at(rows, 0), Note { id: "", body: "none" }).body;
        }
        Failed(_) => { set search_empty_out = "failed"; }
        Unknown(_) => { set search_empty_out = "unknown"; }
        Cancelled => { set search_empty_out = "cancelled"; }
      }
    }
    action run_mutate() {
      await settled r = mutate_note(MutNoteReq { id: "m1" });
      match (r) {
        Returned(n) => { set mut_status = "mut_ok:" + n.body; }
        Failed(_) => { set mut_status = "mut_failed"; }
        Unknown(_) => { set mut_status = "mut_unknown"; }
        Cancelled => { set mut_status = "mut_cancelled"; }
      }
    }
    view {
      <section class="neutral-box">
        <span class="neutral-status">{all_notes.status}</span>
        <button class="btn-neutral-refresh" on:click={reload_notes()}>Reload Notes</button>
        <button class="btn-search-null" on:click={search_null()}>Search Null</button>
        <span class="search-null-status">{search_null_status}</span>
        <button class="btn-search-empty" on:click={search_empty()}>Search Empty</button>
        <span class="search-empty-out">{search_empty_out}</span>
        <button class="btn-neutral-mutate" on:click={run_mutate()}>Mutate Note</button>
        <span class="neutral-mut-status">{mut_status}</span>
        {#if has_value(all_notes.data)}
          {#each value_or(all_notes.data, []) as n key n.id}
            <p class="neutral-note">{n.body}</p>
          {/each}
        {/if}
      </section>
    }
  }
}
"#;
    let inv_plan = json!({"schema_version":1,"family":"invocation","audience":"current_invocation","destination":"host:invocation"});
    let inv_digest = sha256_hex(&serde_json::to_vec(&inv_plan).unwrap());
    let transport_json = json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "notes-api",
        "destination": neutral_origin,
        "transport": {
            "origin": neutral_origin,
            "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"rem"},{"kind":"literal","value":"notes"}],
            "query": {},
            "method": "GET",
            "headers": {},
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 65536,
            "response_bytes": 128,
            "deadline_ms": 10000,
            "evaluator": {
                "schema_version": 1,
                "rules": [
                    {"status":200,"body_sha256":null,"headers":{},"verdict":"applied","completion":{"tag":"ok","variant":null}}
                ]
            }
        }
    });
    let checked_neutral_plan = neutral_plans::parse(&transport_json.to_string()).unwrap();
    let neutral_plan_digest = checked_neutral_plan.digest().to_owned();

    let search_transport_json = json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "notes-api",
        "destination": neutral_origin,
        "transport": {
            "origin": neutral_origin,
            "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"rem"},{"kind":"literal","value":"notes"},{"kind":"literal","value":"search"}],
            "query": { "q": 64 },
            "method": "GET",
            "headers": {},
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 512,
            "response_bytes": 512,
            "deadline_ms": 5000,
            "evaluator": {
                "schema_version": 1,
                "rules": [
                    {"status":200,"body_sha256":null,"headers":{},"verdict":"applied","completion":{"tag":"ok","variant":null}}
                ]
            }
        }
    });
    let checked_search_plan = neutral_plans::parse(&search_transport_json.to_string()).unwrap();
    let search_plan_digest = checked_search_plan.digest().to_owned();

    let matched_403_sha256 = sha256_hex(br#"{"error":"matched-403"}"#);
    let mismatch_409_sha256 = sha256_hex(br#"{"error":"code-mismatch-409"}"#);
    let mutate_transport_json = json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "notes-api",
        "destination": neutral_origin,
        "transport": {
            "origin": neutral_origin,
            "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"rem"},{"kind":"literal","value":"notes"},{"kind":"literal","value":"mutate"}],
            "query": {},
            "method": "POST",
            "headers": { "content-type": { "kind": "fixed", "value": "application/json" } },
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 256,
            "response_bytes": 256,
            "deadline_ms": 250,
            "evaluator": {
                "schema_version": 1,
                "rules": [
                    {"status":200,"body_sha256":null,"headers":{"x-app-applied":"yes"},"verdict":"applied","completion":{"tag":"ok","variant":null}},
                    {"status":403,"body_sha256":matched_403_sha256,"headers":{"x-app-refused":"yes"},"verdict":"not_applied","completion":{"tag":"failed","code":"forbidden"}},
                    {"status":409,"body_sha256":mismatch_409_sha256,"headers":{"x-app-refused":"mismatch"},"verdict":"not_applied","completion":{"tag":"failed","code":"denied"}}
                ]
            }
        }
    });
    let checked_mutate_plan = neutral_plans::parse(&mutate_transport_json.to_string()).unwrap();
    let mutate_plan_digest = checked_mutate_plan.digest().to_owned();

    let neutral_ports = vec![
        json!({"id":"pn.identity","direction":"ingress","family":"identity","schema":{"kind":"text"}}),
        json!({"id":"pn.completion","direction":"ingress","family":"completion","schema":{"kind":"bool"}}),
        json!({"id":"request","direction":"egress","family":"transport","schema":{"kind":"text"}}),
        json!({"id":"response","direction":"ingress","family":"transport","schema":{"kind":"text"}}),
    ];
    let make_grants = |plan_digest: &str| {
        json!({
            "pn.identity": {"direction":"ingress","family":"identity","audience":"current_invocation","destination":"host:invocation","plan_digest":&inv_digest},
            "pn.completion": {"direction":"ingress","family":"completion","audience":"current_invocation","destination":"host:invocation","plan_digest":&inv_digest},
            "request": {"direction":"egress","family":"transport","audience":"notes-api","destination":&neutral_origin,"plan_digest":plan_digest},
            "response": {"direction":"ingress","family":"transport","audience":"notes-api","destination":&neutral_origin,"plan_digest":plan_digest}
        })
    };
    let neutral_grants = make_grants(&neutral_plan_digest);
    let search_grants = make_grants(&search_plan_digest);
    let mutate_grants = make_grants(&mutate_plan_digest);
    let mut neutral_ops = serde_json::Map::new();
    neutral_ops.insert(
        "list_notes".into(),
        json!({
            "kind": "query",
            "input": {"kind":"text"},
            "output": {"kind":"list","item":{"kind":"named","name":"Note"}},
            "ports": neutral_ports,
            "limits": NeutralLimits::default(),
            "errors": "host_failure1",
            "retry": "no_automatic_retry"
        }),
    );
    neutral_ops.insert(
        "search_notes".into(),
        json!({
            "kind": "query",
            "input": {"kind":"named","name":"SearchNoteReq"},
            "output": {"kind":"list","item":{"kind":"named","name":"Note"}},
            "ports": neutral_ports,
            "limits": NeutralLimits::default(),
            "errors": "host_failure1",
            "retry": "no_automatic_retry"
        }),
    );
    neutral_ops.insert(
        "mutate_note".into(),
        json!({
            "kind": "mutation",
            "input": {"kind":"named","name":"MutNoteReq"},
            "output": {"kind":"named","name":"Note"},
            "ports": neutral_ports,
            "limits": NeutralLimits::default(),
            "errors": "host_failure1",
            "retry": "no_automatic_retry"
        }),
    );
    let raw_neutral_contract: NeutralContract = serde_json::from_value(json!({
        "schema_version": 1,
        "abi": "pn2",
        "codec": "pn_value1",
        "schemas": {
            "Note": {"kind":"record","fields":{"id":{"kind":"text"},"body":{"kind":"text"}}},
            "SearchNoteReq": {"kind":"record","fields":{"q":{"kind":"option","item":{"kind":"text"}}}},
            "MutNoteReq": {"kind":"record","fields":{"id":{"kind":"text"}}}
        },
        "operations": neutral_ops
    }))
    .unwrap();
    let checked_neutral_contract =
        neutral_contract::validate(raw_neutral_contract.clone()).unwrap();
    let neutral_contract_digest = checked_neutral_contract.digest();
    let pinned_wasi_imports = vec![
        "wasi_snapshot_preview1.environ_get".to_owned(),
        "wasi_snapshot_preview1.environ_sizes_get".to_owned(),
        "wasi_snapshot_preview1.fd_write".to_owned(),
        "wasi_snapshot_preview1.proc_exit".to_owned(),
        "wasi_snapshot_preview1.fd_close".to_owned(),
        "wasi_snapshot_preview1.fd_seek".to_owned(),
    ];
    let neutral_manifest: NeutralManifest = serde_json::from_value(json!({
        "schema_version": 1,
        "id": "notes.wasm_cap",
        "abi": "pn2",
        "codec": "pn_value1",
        "delivery": Delivery::Runtime,
        "trust": Trust::ConfinedWasm,
        "instance_scope": "invocation",
        "implementation_digest": &cap_digest,
        "source_digest": &cap_digest,
        "allowed_imports": &pinned_wasi_imports,
        "configuration": {
            "contract_digest": &neutral_contract_digest,
            "schema": {"kind":"bool"},
            "custody": "browser",
            "value": {"tag":"bool","value":false}
        },
        "exports": {
            "list_notes": {
                "contract_digest": &neutral_contract_digest,
                "operation": "list_notes",
                "ports": neutral_grants
            },
            "search_notes": {
                "contract_digest": &neutral_contract_digest,
                "operation": "search_notes",
                "ports": search_grants
            },
            "mutate_note": {
                "contract_digest": &neutral_contract_digest,
                "operation": "mutate_note",
                "ports": mutate_grants
            }
        }
    }))
    .unwrap();
    let checked_neutral_binding = neutral_binding::validate(
        neutral_manifest.clone(),
        &BTreeMap::from([(neutral_contract_digest.clone(), checked_neutral_contract)]),
    )
    .unwrap();
    let neutral_pkg = NeutralPackage {
        schema_version: 1,
        contracts: BTreeMap::from([(neutral_contract_digest.clone(), raw_neutral_contract)]),
        bindings: BTreeMap::from([("notes.wasm_cap".into(), neutral_manifest)]),
    };
    let neutral_inputs = NeutralInputs::validate(neutral_pkg).unwrap();
    let neutral_approval: boundary::Policy = serde_json::from_value(json!({
        "schema_version": 2,
        "bindings": {
            "notes.wasm_cap": {
                "digest": checked_neutral_binding.digest(),
                "delivery": Delivery::Runtime,
                "trust": Trust::ConfinedWasm,
                "exports": {
                    "list_notes": {
                        "contract_digest": &neutral_contract_digest,
                        "operation": "list_notes",
                        "kind": "query",
                        "limits": NeutralLimits::default(),
                        "ports": neutral_grants
                    },
                    "search_notes": {
                        "contract_digest": &neutral_contract_digest,
                        "operation": "search_notes",
                        "kind": "query",
                        "limits": NeutralLimits::default(),
                        "ports": search_grants
                    },
                    "mutate_note": {
                        "contract_digest": &neutral_contract_digest,
                        "operation": "mutate_note",
                        "kind": "mutation",
                        "limits": NeutralLimits::default(),
                        "ports": mutate_grants
                    }
                }
            }
        },
        "actors": {
            "notes": {
                "list_notes": { "binding": "notes.wasm_cap", "export": "list_notes" },
                "search_notes": { "binding": "notes.wasm_cap", "export": "search_notes" },
                "mutate_note": { "binding": "notes.wasm_cap", "export": "mutate_note" }
            }
        }
    }))
    .unwrap();
    let neutral_pol = WodgetPolicy::from_value(json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "records": {
            "Note": { "id": "text", "body": "text" },
            "SearchNoteReq": { "q": { "option": "text" } },
            "MutNoteReq": { "id": "text" }
        },
        "actors": { "notes": { "reads": [], "uses": ["list_notes", "search_notes", "mutate_note"] } },
        "operations": {
            "list_notes": {
                "kind": "query",
                "input": "text",
                "output": { "list": { "record": "Note" } },
                "binding": "list_notes"
            },
            "search_notes": {
                "kind": "query",
                "input": { "record": "SearchNoteReq" },
                "output": { "list": { "record": "Note" } },
                "binding": "search_notes"
            },
            "mutate_note": {
                "kind": "mutation",
                "input": { "record": "MutNoteReq" },
                "output": { "record": "Note" },
                "binding": "mutate_note"
            }
        },
        "providers": {
            "list_notes": {
                "transport": "neutral",
                "configuration": { "binding": "notes.wasm_cap", "export": "list_notes" }
            },
            "search_notes": {
                "transport": "neutral",
                "configuration": { "binding": "notes.wasm_cap", "export": "search_notes" }
            },
            "mutate_note": {
                "transport": "neutral",
                "configuration": { "binding": "notes.wasm_cap", "export": "mutate_note" }
            }
        }
    }))
    .unwrap();
    let runtime_stage = unique_temp_dir("rem-runtimes");
    fs::write(runtime_stage.join("actor_wasm_runtime.wasm"), &actor_wasm).unwrap();
    fs::write(runtime_stage.join("fetch_broker_wasm.wasm"), &broker_wasm).unwrap();
    let catalog = wasm_host::catalog(&runtime_stage);
    // Shared WIR override controls deliberately use the immediate ABI.
    let (shared_dir, shared_broker) = if catalog.is_some() {
        let dir = unique_temp_dir("rem-shared");
        let image = repo_root
            .join("crates/fetch-broker-wasm/target/wasm32-wasip1/release/fetch_broker_wasm.wasm");
        let bytes = fs::read(image).expect("build the immediate WASI broker as well");
        fs::write(dir.join("actor_wasm_runtime.wasm"), &actor_wasm).unwrap();
        fs::write(dir.join("fetch_broker_wasm.wasm"), &bytes).unwrap();
        (dir, bytes)
    } else {
        (runtime_stage.clone(), broker_wasm.clone())
    };

    let all_neutral_plans = BTreeMap::from([
        (neutral_plan_digest.clone(), checked_neutral_plan.clone()),
        (search_plan_digest, checked_search_plan),
        (mutate_plan_digest, checked_mutate_plan),
    ]);
    let mut neutral_bundle = compile_wasm_neutral(
        neutral_source,
        &neutral_pol,
        Profile::Legacy,
        &neutral_inputs,
        &neutral_approval,
        &WasmEmitOptions {
            embed: true,
            runtime_dir: Some(runtime_stage.clone()),
            runtime_catalog: catalog.clone(),
            neutral_plans: all_neutral_plans.clone(),
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile neutral subpath bundle");
    assert_eq!(
        neutral_bundle.manifest.runtime.actor_wasm,
        "./actor_wasm_runtime.wasm"
    );
    let neutral_origin_id = neutral_bundle
        .manifest
        .origins
        .get(&neutral_origin)
        .copied()
        .expect("approved API origin_id in manifest.origins");
    assert!(neutral_origin_id >= 2);

    // ------------------------------------------------------------------------
    // Pass 4 Helper Bundles (Item #3 Wire required+optional query + Item #5b Neutral stream)
    // ------------------------------------------------------------------------
    let wire_q_src = r#"
app "Pass4 Wire Query App" {
  layout main;
  record Q { req_q: text; opt_q: option<text>; }
  record R { out: text; }
  capability fetch_q query(Q) -> R;
  actor main {
    uses fetch_q;
    state res_out: text = "idle";
    action run_absent() {
      await settled r = fetch_q(Q { req_q: "hi", opt_q: null });
      match (r) {
        Returned(v) => { set res_out = v.out; }
        Failed(_) => { set res_out = "failed"; }
        Unknown(_) => { set res_out = "unknown"; }
        Cancelled => { set res_out = "cancelled"; }
      }
    }
    action run_empty_opt() {
      await settled r = fetch_q(Q { req_q: "hi", opt_q: "" });
      match (r) {
        Returned(v) => { set res_out = v.out; }
        Failed(_) => { set res_out = "failed"; }
        Unknown(_) => { set res_out = "unknown"; }
        Cancelled => { set res_out = "cancelled"; }
      }
    }
    view {
      <button class="btn-absent" on:click={run_absent()}>Absent</button>
      <button class="btn-empty-opt" on:click={run_empty_opt()}>EmptyOpt</button>
      <span class="wire-q-out">{res_out}</span>
    }
  }
}
"#;
    let wire_q_pol = WodgetPolicy::from_json(
        r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {
    "Q": { "req_q": "text", "opt_q": { "option": "text" } },
    "R": { "out": "text" }
  },
  "providers": {
    "fetch_q": {
      "transport": "wire",
      "path": "/api/wire-q",
      "configuration": {
        "schema_version": 1,
        "operation_id": "wireq.fetch",
        "method": "GET",
        "parameters": [
          { "field": "req_q", "location": "query", "name": "req_q" },
          { "field": "opt_q", "location": "query", "name": "opt_q" }
        ],
        "request_bytes": 64,
        "response_bytes": 256
      }
    }
  },
  "operations": {
    "fetch_q": { "kind": "query", "input": { "record": "Q" }, "output": { "record": "R" }, "binding": "fetch_q" }
  },
  "actors": { "main": { "reads": [], "uses": ["fetch_q"] } }
}"#,
    )
    .unwrap();
    let mut wire_q_bundle = compile_wasm_embed(wire_q_src, &wire_q_pol, Profile::Legacy)
        .expect("compile pass4 wire_q_bundle");

    let stream_p4_src = r#"
app "Pass4 Neutral Stream App" {
  layout main;
  record Note { id: text; body: text; }
  capability feed_notes stream(text) -> Note;
  actor streamer {
    uses feed_notes;
    state items_log: text = "";
    resource feed: Note = feed_notes("") ready on_item;
    action on_item(n: Note) {
      set items_log = items_log + n.body + ";";
    }
    view {
      <span class="stream-status">{feed.status}</span>
      <span class="stream-items">{items_log}</span>
    }
  }
}
"#;
    let good_stream_body = "{\"id\":\"s1\",\"body\":\"One\"}\n{\"id\":\"s2\",\"body\":\"Two\"}\n";
    let good_stream_sha256 = sha256_hex(good_stream_body.as_bytes());
    let stream_p4_plan_json = json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "notes-api",
        "destination": neutral_origin,
        "transport": {
            "origin": neutral_origin,
            "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"rem"},{"kind":"literal","value":"notes"},{"kind":"literal","value":"stream"}],
            "query": {},
            "method": "GET",
            "headers": {},
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 128,
            "response_bytes": 256,
            "deadline_ms": 5000,
            "stream": {
                "abi": "pn_stream1",
                "chunk_bytes": 128,
                "chunks": 2,
                "staging_bytes": 256
            },
            "evaluator": {
                "schema_version": 1,
                "rules": [
                    {
                        "status": 200,
                        "body_sha256": good_stream_sha256,
                        "headers": { "content-type": "application/x-ndjson" },
                        "verdict": "applied",
                        "completion": { "tag": "end" }
                    }
                ]
            }
        }
    });
    let checked_stream_p4_plan = neutral_plans::parse(&stream_p4_plan_json.to_string()).unwrap();
    let stream_p4_plan_digest = checked_stream_p4_plan.digest().to_owned();
    let stream_p4_grants = make_grants(&stream_p4_plan_digest);
    let stream_p4_limits = NeutralLimits {
        items: 4,
        ..NeutralLimits::default()
    };
    let raw_stream_p4_contract: NeutralContract = serde_json::from_value(json!({
        "schema_version": 1,
        "abi": "pn2",
        "codec": "pn_value1",
        "schemas": {
            "Note": {"kind":"record","fields":{"id":{"kind":"text"},"body":{"kind":"text"}}}
        },
        "operations": {
            "feed_notes": {
                "kind": "stream",
                "input": {"kind":"text"},
                "output": {"kind":"named","name":"Note"},
                "ports": neutral_ports,
                "limits": stream_p4_limits,
                "errors": "host_failure1",
                "retry": "no_automatic_retry"
            }
        }
    }))
    .unwrap();
    let checked_stream_p4_contract =
        neutral_contract::validate(raw_stream_p4_contract.clone()).unwrap();
    let stream_p4_contract_digest = checked_stream_p4_contract.digest();
    let stream_p4_manifest: NeutralManifest = serde_json::from_value(json!({
        "schema_version": 1,
        "id": "stream.wasm_cap",
        "abi": "pn2",
        "codec": "pn_value1",
        "delivery": Delivery::Runtime,
        "trust": Trust::ConfinedWasm,
        "instance_scope": "invocation",
        "implementation_digest": &cap_digest,
        "source_digest": &cap_digest,
        "allowed_imports": &pinned_wasi_imports,
        "configuration": {
            "contract_digest": &stream_p4_contract_digest,
            "schema": {"kind":"bool"},
            "custody": "browser",
            "value": {"tag":"bool","value":false}
        },
        "exports": {
            "feed_notes": {
                "contract_digest": &stream_p4_contract_digest,
                "operation": "feed_notes",
                "ports": stream_p4_grants
            }
        }
    }))
    .unwrap();
    let checked_stream_p4_binding = neutral_binding::validate(
        stream_p4_manifest.clone(),
        &BTreeMap::from([(
            stream_p4_contract_digest.clone(),
            checked_stream_p4_contract,
        )]),
    )
    .unwrap();
    let stream_p4_inputs = NeutralInputs::validate(NeutralPackage {
        schema_version: 1,
        contracts: BTreeMap::from([(
            stream_p4_contract_digest.clone(),
            raw_stream_p4_contract.clone(),
        )]),
        bindings: BTreeMap::from([("stream.wasm_cap".into(), stream_p4_manifest)]),
    })
    .unwrap();
    let stream_p4_approval: boundary::Policy = serde_json::from_value(json!({
        "schema_version": 2,
        "bindings": {
            "stream.wasm_cap": {
                "digest": checked_stream_p4_binding.digest(),
                "delivery": Delivery::Runtime,
                "trust": Trust::ConfinedWasm,
                "exports": {
                    "feed_notes": {
                        "contract_digest": &stream_p4_contract_digest,
                        "operation": "feed_notes",
                        "kind": "stream",
                        "limits": stream_p4_limits,
                        "ports": stream_p4_grants
                    }
                }
            }
        },
        "actors": {
            "streamer": {
                "feed_notes": { "binding": "stream.wasm_cap", "export": "feed_notes" }
            }
        }
    }))
    .unwrap();
    let stream_p4_pol = WodgetPolicy::from_value(json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "records": { "Note": { "id": "text", "body": "text" } },
        "actors": { "streamer": { "reads": [], "uses": ["feed_notes"] } },
        "operations": {
            "feed_notes": {
                "kind": "stream",
                "input": "text",
                "output": { "record": "Note" },
                "binding": "feed_notes"
            }
        },
        "providers": {
            "feed_notes": {
                "transport": "neutral",
                "configuration": { "binding": "stream.wasm_cap", "export": "feed_notes" }
            }
        }
    }))
    .unwrap();
    let mut stream_p4_bundle = compile_wasm_neutral(
        stream_p4_src,
        &stream_p4_pol,
        Profile::Legacy,
        &stream_p4_inputs,
        &stream_p4_approval,
        &WasmEmitOptions {
            embed: true,
            runtime_dir: Some(runtime_stage.clone()),
            runtime_catalog: catalog.clone(),
            neutral_plans: BTreeMap::from([(stream_p4_plan_digest, checked_stream_p4_plan)]),
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile pass4 stream_p4_bundle");
    let stream_p4_origin_id = stream_p4_bundle
        .manifest
        .origins
        .get(&neutral_origin)
        .copied()
        .expect("stream_p4 origin_id");

    // ------------------------------------------------------------------------
    // Pass 5 Live Bundles (#1 exact request/response budgets, #2 stream EOF &
    // staging/chunk splitting, #3 strict cap_on_response failure decoding)
    // ------------------------------------------------------------------------
    let p5_budget_src = r#"
app "Pass5 Budget App" {
  layout main;
  record Q { q: text; }
  record R { out: text; }
  capability search_p5 query(Q) -> R;
  capability mut_p5 mutation(text) -> R;
  actor main {
    uses search_p5, mut_p5;
    state q_status: text = "idle";
    state m_status: text = "idle";
    action run_q(val: text) {
      await settled r = search_p5(Q { q: val });
      match (r) {
        Returned(v) => { set q_status = "ok:" + v.out; }
        Failed(_) => { set q_status = "failed"; }
        Unknown(_) => { set q_status = "unknown"; }
        Cancelled => { set q_status = "cancelled"; }
      }
    }
    action run_m() {
      await settled r = mut_p5("x");
      match (r) {
        Returned(v) => { set m_status = "ok:" + v.out; }
        Failed(_) => { set m_status = "failed"; }
        Unknown(_) => { set m_status = "unknown"; }
        Cancelled => { set m_status = "cancelled"; }
      }
    }
    view {
      <button class="btn-q-pct" on:click={run_q("%%%%%%%%%%")}>PctBig</button>
      <button class="btn-q-ok" on:click={run_q("ok")}>Ok</button>
      <button class="btn-m-go" on:click={run_m()}>MutGo</button>
      <span class="p5-q-status">{q_status}</span>
      <span class="p5-m-status">{m_status}</span>
    }
  }
}
"#;
    let p5_search_plan = json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "p5-api",
        "destination": neutral_origin,
        "transport": {
            "origin": neutral_origin,
            "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"p5"},{"kind":"literal","value":"search"}],
            "query": { "q": 64 },
            "method": "GET",
            "headers": {},
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 64,
            "response_bytes": 128,
            "deadline_ms": 5000,
            "evaluator": {
                "schema_version": 1,
                "rules": [
                    {"status":200,"body_sha256":null,"headers":{},"verdict":"applied","completion":{"tag":"ok","variant":null}}
                ]
            }
        }
    });
    let p5_mut_budget_plan = json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "p5-api",
        "destination": neutral_origin,
        "transport": {
            "origin": neutral_origin,
            "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"p5"},{"kind":"literal","value":"mut"}],
            "query": {},
            "method": "POST",
            "headers": { "content-type": {"kind":"fixed","value":"application/json"} },
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 256,
            "response_bytes": 128,
            "deadline_ms": 5000,
            "evaluator": {
                "schema_version": 1,
                "rules": [
                    {"status":200,"body_sha256":null,"headers":{},"verdict":"applied","completion":{"tag":"ok","variant":null}}
                ]
            }
        }
    });
    let checked_p5_search_plan = neutral_plans::parse(&p5_search_plan.to_string()).unwrap();
    let p5_search_digest = checked_p5_search_plan.digest().to_owned();
    let checked_p5_mut_budget_plan = neutral_plans::parse(&p5_mut_budget_plan.to_string()).unwrap();
    let p5_mut_budget_digest = checked_p5_mut_budget_plan.digest().to_owned();
    let p5_budget_contract: NeutralContract = serde_json::from_value(json!({
        "schema_version": 1,
        "abi": "pn2",
        "codec": "pn_value1",
        "schemas": {
            "Q": {"kind":"record","fields":{"q":{"kind":"text"}}},
            "R": {"kind":"record","fields":{"out":{"kind":"text"}}}
        },
        "operations": {
            "search_p5": {
                "kind": "query",
                "input": {"kind":"named","name":"Q"},
                "output": {"kind":"named","name":"R"},
                "ports": neutral_ports,
                "limits": NeutralLimits::default(),
                "errors": "host_failure1",
                "retry": "no_automatic_retry"
            },
            "mut_p5": {
                "kind": "mutation",
                "input": {"kind":"text"},
                "output": {"kind":"named","name":"R"},
                "ports": neutral_ports,
                "limits": NeutralLimits::default(),
                "errors": "host_failure1",
                "retry": "no_automatic_retry"
            }
        }
    }))
    .unwrap();
    let checked_p5_budget_contract =
        neutral_contract::validate(p5_budget_contract.clone()).unwrap();
    let p5_budget_contract_digest = checked_p5_budget_contract.digest();
    let p5_search_grants = make_grants(&p5_search_digest);
    let p5_mut_budget_grants = make_grants(&p5_mut_budget_digest);
    let p5_budget_manifest: NeutralManifest = serde_json::from_value(json!({
        "schema_version": 1,
        "id": "p5.budget_cap",
        "abi": "pn2",
        "codec": "pn_value1",
        "delivery": Delivery::Runtime,
        "trust": Trust::ConfinedWasm,
        "instance_scope": "invocation",
        "implementation_digest": &cap_digest,
        "source_digest": &cap_digest,
        "allowed_imports": &pinned_wasi_imports,
        "configuration": {
            "contract_digest": &p5_budget_contract_digest,
            "schema": {"kind":"bool"},
            "custody": "browser",
            "value": {"tag":"bool","value":false}
        },
        "exports": {
            "search_p5": {
                "contract_digest": &p5_budget_contract_digest,
                "operation": "search_p5",
                "ports": p5_search_grants
            },
            "mut_p5": {
                "contract_digest": &p5_budget_contract_digest,
                "operation": "mut_p5",
                "ports": p5_mut_budget_grants
            }
        }
    }))
    .unwrap();
    let checked_p5_budget_binding = neutral_binding::validate(
        p5_budget_manifest.clone(),
        &BTreeMap::from([(
            p5_budget_contract_digest.clone(),
            checked_p5_budget_contract,
        )]),
    )
    .unwrap();
    let p5_budget_inputs = NeutralInputs::validate(NeutralPackage {
        schema_version: 1,
        contracts: BTreeMap::from([(p5_budget_contract_digest.clone(), p5_budget_contract)]),
        bindings: BTreeMap::from([("p5.budget_cap".into(), p5_budget_manifest)]),
    })
    .unwrap();
    let p5_budget_approval: boundary::Policy = serde_json::from_value(json!({
        "schema_version": 2,
        "bindings": {
            "p5.budget_cap": {
                "digest": checked_p5_budget_binding.digest(),
                "delivery": Delivery::Runtime,
                "trust": Trust::ConfinedWasm,
                "exports": {
                    "search_p5": {
                        "contract_digest": &p5_budget_contract_digest,
                        "operation": "search_p5",
                        "kind": "query",
                        "limits": NeutralLimits::default(),
                        "ports": p5_search_grants
                    },
                    "mut_p5": {
                        "contract_digest": &p5_budget_contract_digest,
                        "operation": "mut_p5",
                        "kind": "mutation",
                        "limits": NeutralLimits::default(),
                        "ports": p5_mut_budget_grants
                    }
                }
            }
        },
        "actors": {
            "main": {
                "search_p5": { "binding": "p5.budget_cap", "export": "search_p5" },
                "mut_p5": { "binding": "p5.budget_cap", "export": "mut_p5" }
            }
        }
    }))
    .unwrap();
    let p5_budget_pol = WodgetPolicy::from_value(json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "records": { "Q": { "q": "text" }, "R": { "out": "text" } },
        "actors": { "main": { "reads": [], "uses": ["search_p5", "mut_p5"] } },
        "operations": {
            "search_p5": { "kind": "query", "input": { "record": "Q" }, "output": { "record": "R" }, "binding": "search_p5" },
            "mut_p5": { "kind": "mutation", "input": "text", "output": { "record": "R" }, "binding": "mut_p5" }
        },
        "providers": {
            "search_p5": { "transport": "neutral", "configuration": { "binding": "p5.budget_cap", "export": "search_p5" } },
            "mut_p5": { "transport": "neutral", "configuration": { "binding": "p5.budget_cap", "export": "mut_p5" } }
        }
    }))
    .unwrap();
    let mut p5_budget_bundle = compile_wasm_neutral(
        p5_budget_src,
        &p5_budget_pol,
        Profile::Legacy,
        &p5_budget_inputs,
        &p5_budget_approval,
        &WasmEmitOptions {
            embed: true,
            runtime_dir: Some(runtime_stage.clone()),
            runtime_catalog: catalog.clone(),
            neutral_plans: BTreeMap::from([
                (p5_search_digest, checked_p5_search_plan),
                (p5_mut_budget_digest, checked_p5_mut_budget_plan),
            ]),
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile pass5 p5_budget_bundle");
    let p5_budget_origin_id = p5_budget_bundle.manifest.origins[&neutral_origin];

    // Pass 5 #2: Stream staging + chunk splitting bundle (chunk_bytes=32, chunks=4, staging_bytes=96)
    let p5_stream_plan_json = json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "notes-api",
        "destination": neutral_origin,
        "transport": {
            "origin": neutral_origin,
            "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"p5"},{"kind":"literal","value":"stream"}],
            "query": {},
            "method": "GET",
            "headers": {},
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 128,
            "response_bytes": 256,
            "deadline_ms": 5000,
            "stream": {
                "abi": "pn_stream1",
                "chunk_bytes": 32,
                "chunks": 4,
                "staging_bytes": 96
            },
            "evaluator": {
                "schema_version": 1,
                "rules": [
                    {
                        "status": 200,
                        "body_sha256": good_stream_sha256,
                        "headers": { "content-type": "application/x-ndjson" },
                        "verdict": "applied",
                        "completion": { "tag": "end" }
                    }
                ]
            }
        }
    });
    let checked_p5_stream_plan = neutral_plans::parse(&p5_stream_plan_json.to_string()).unwrap();
    let p5_stream_plan_digest = checked_p5_stream_plan.digest().to_owned();
    let p5_stream_grants = make_grants(&p5_stream_plan_digest);
    let p5_stream_manifest: NeutralManifest = serde_json::from_value(json!({
        "schema_version": 1,
        "id": "stream.wasm_cap",
        "abi": "pn2",
        "codec": "pn_value1",
        "delivery": Delivery::Runtime,
        "trust": Trust::ConfinedWasm,
        "instance_scope": "invocation",
        "implementation_digest": &cap_digest,
        "source_digest": &cap_digest,
        "allowed_imports": &pinned_wasi_imports,
        "configuration": {
            "contract_digest": &stream_p4_contract_digest,
            "schema": {"kind":"bool"},
            "custody": "browser",
            "value": {"tag":"bool","value":false}
        },
        "exports": {
            "feed_notes": {
                "contract_digest": &stream_p4_contract_digest,
                "operation": "feed_notes",
                "ports": p5_stream_grants
            }
        }
    }))
    .unwrap();
    let checked_p5_stream_binding = neutral_binding::validate(
        p5_stream_manifest.clone(),
        &BTreeMap::from([(
            stream_p4_contract_digest.clone(),
            neutral_contract::validate(raw_stream_p4_contract.clone()).unwrap(),
        )]),
    )
    .unwrap();
    let p5_stream_inputs = NeutralInputs::validate(NeutralPackage {
        schema_version: 1,
        contracts: BTreeMap::from([(
            stream_p4_contract_digest.clone(),
            raw_stream_p4_contract.clone(),
        )]),
        bindings: BTreeMap::from([("stream.wasm_cap".into(), p5_stream_manifest)]),
    })
    .unwrap();
    let p5_stream_approval: boundary::Policy = serde_json::from_value(json!({
        "schema_version": 2,
        "bindings": {
            "stream.wasm_cap": {
                "digest": checked_p5_stream_binding.digest(),
                "delivery": Delivery::Runtime,
                "trust": Trust::ConfinedWasm,
                "exports": {
                    "feed_notes": {
                        "contract_digest": &stream_p4_contract_digest,
                        "operation": "feed_notes",
                        "kind": "stream",
                        "limits": stream_p4_limits,
                        "ports": p5_stream_grants
                    }
                }
            }
        },
        "actors": {
            "streamer": {
                "feed_notes": { "binding": "stream.wasm_cap", "export": "feed_notes" }
            }
        }
    }))
    .unwrap();
    let mut p5_stream_bundle = compile_wasm_neutral(
        stream_p4_src,
        &stream_p4_pol,
        Profile::Legacy,
        &p5_stream_inputs,
        &p5_stream_approval,
        &WasmEmitOptions {
            embed: true,
            runtime_dir: Some(runtime_stage.clone()),
            runtime_catalog: catalog.clone(),
            neutral_plans: BTreeMap::from([(p5_stream_plan_digest, checked_p5_stream_plan)]),
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile pass5 p5_stream_bundle");
    let p5_stream_origin_id = p5_stream_bundle.manifest.origins[&neutral_origin];

    // Pass 5 #2c: Early capability EOF (`rc = 2`) before browser `done === true`
    let early_eof_prefix = "{\"id\":\"s1\",\"body\":\"Prefix\"}\n";
    let early_eof_prefix_sha256 = sha256_hex(early_eof_prefix.as_bytes());
    let early_eof_start_json = serde_json::to_vec(&json!({
        "method": 0,
        "path_segments": ["api", "p5", "stream"],
        "query_pairs": [],
        "header_pairs": [],
        "has_body": false,
        "body_bytes": [],
        "credentials": 0,
        "origin_id": 2,
        "origin": neutral_origin
    }))
    .unwrap();
    let early_eof_cap_wasm = build_synthetic_cap_wasm(&early_eof_start_json, 2, b"{}", 2, b"");
    let early_eof_cap_digest = sha256_hex(&early_eof_cap_wasm);
    let p5_early_eof_plan_json = json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "notes-api",
        "destination": neutral_origin,
        "transport": {
            "origin": neutral_origin,
            "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"p5"},{"kind":"literal","value":"stream"}],
            "query": {},
            "method": "GET",
            "headers": {},
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 128,
            "response_bytes": 256,
            "deadline_ms": 5000,
            "stream": {
                "abi": "pn_stream1",
                "chunk_bytes": 64,
                "chunks": 4,
                "staging_bytes": 128
            },
            "evaluator": {
                "schema_version": 1,
                "rules": [
                    {
                        "status": 200,
                        "body_sha256": early_eof_prefix_sha256,
                        "headers": { "content-type": "application/x-ndjson" },
                        "verdict": "applied",
                        "completion": { "tag": "end" }
                    }
                ]
            }
        }
    });
    let checked_p5_early_eof_plan =
        neutral_plans::parse(&p5_early_eof_plan_json.to_string()).unwrap();
    let p5_early_eof_plan_digest = checked_p5_early_eof_plan.digest().to_owned();
    let p5_early_eof_grants = make_grants(&p5_early_eof_plan_digest);
    let p5_early_eof_manifest: NeutralManifest = serde_json::from_value(json!({
        "schema_version": 1,
        "id": "stream.wasm_cap",
        "abi": "pn2",
        "codec": "pn_value1",
        "delivery": Delivery::Runtime,
        "trust": Trust::ConfinedWasm,
        "instance_scope": "invocation",
        "implementation_digest": &early_eof_cap_digest,
        "source_digest": &early_eof_cap_digest,
        "allowed_imports": [],
        "configuration": {
            "contract_digest": &stream_p4_contract_digest,
            "schema": {"kind":"bool"},
            "custody": "browser",
            "value": {"tag":"bool","value":false}
        },
        "exports": {
            "feed_notes": {
                "contract_digest": &stream_p4_contract_digest,
                "operation": "feed_notes",
                "ports": p5_early_eof_grants
            }
        }
    }))
    .unwrap();
    let checked_p5_early_eof_binding = neutral_binding::validate(
        p5_early_eof_manifest.clone(),
        &BTreeMap::from([(
            stream_p4_contract_digest.clone(),
            neutral_contract::validate(raw_stream_p4_contract.clone()).unwrap(),
        )]),
    )
    .unwrap();
    let p5_early_eof_inputs = NeutralInputs::validate(NeutralPackage {
        schema_version: 1,
        contracts: BTreeMap::from([(stream_p4_contract_digest.clone(), raw_stream_p4_contract)]),
        bindings: BTreeMap::from([("stream.wasm_cap".into(), p5_early_eof_manifest)]),
    })
    .unwrap();
    let p5_early_eof_approval: boundary::Policy = serde_json::from_value(json!({
        "schema_version": 2,
        "bindings": {
            "stream.wasm_cap": {
                "digest": checked_p5_early_eof_binding.digest(),
                "delivery": Delivery::Runtime,
                "trust": Trust::ConfinedWasm,
                "exports": {
                    "feed_notes": {
                        "contract_digest": &stream_p4_contract_digest,
                        "operation": "feed_notes",
                        "kind": "stream",
                        "limits": stream_p4_limits,
                        "ports": p5_early_eof_grants
                    }
                }
            }
        },
        "actors": {
            "streamer": {
                "feed_notes": { "binding": "stream.wasm_cap", "export": "feed_notes" }
            }
        }
    }))
    .unwrap();
    let mut p5_early_eof_bundle = compile_wasm_neutral(
        stream_p4_src,
        &stream_p4_pol,
        Profile::Legacy,
        &p5_early_eof_inputs,
        &p5_early_eof_approval,
        &WasmEmitOptions {
            embed: true,
            runtime_dir: Some(runtime_stage.clone()),
            runtime_catalog: catalog.clone(),
            neutral_plans: BTreeMap::from([(p5_early_eof_plan_digest, checked_p5_early_eof_plan)]),
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile pass5 p5_early_eof_bundle");
    assert_eq!(p5_early_eof_bundle.manifest.origins[&neutral_origin], 2);

    // Pass 5 #3: Strict cap_on_response rc=3 failure decoding against approved
    // `not_applied / failed / unavailable` rule (malformed "{bad" and codeless "{}" -> Unknown!)
    let p5_strict_err_src = r#"
app "Pass5 Strict Cap Failure App" {
  layout main;
  record R { out: text; }
  capability mut_malformed mutation(text) -> R;
  capability mut_codeless mutation(text) -> R;
  capability mut_explicit mutation(text) -> R;
  actor main {
    uses mut_malformed, mut_codeless, mut_explicit;
    state mal_out: text = "idle";
    state code_out: text = "idle";
    state exp_out: text = "idle";
    action run_mal() {
      await settled r = mut_malformed("x");
      match (r) {
        Returned(_) => { set mal_out = "ok"; }
        Failed(_) => { set mal_out = "refused"; }
        Unknown(_) => { set mal_out = "unknown"; }
        Cancelled => { set mal_out = "cancelled"; }
      }
    }
    action run_code() {
      await settled r = mut_codeless("x");
      match (r) {
        Returned(_) => { set code_out = "ok"; }
        Failed(_) => { set code_out = "refused"; }
        Unknown(_) => { set code_out = "unknown"; }
        Cancelled => { set code_out = "cancelled"; }
      }
    }
    action run_exp() {
      await settled r = mut_explicit("x");
      match (r) {
        Returned(_) => { set exp_out = "ok"; }
        Failed(_) => { set exp_out = "refused"; }
        Unknown(_) => { set exp_out = "unknown"; }
        Cancelled => { set exp_out = "cancelled"; }
      }
    }
    view {
      <button class="btn-mal" on:click={run_mal()}>Mal</button>
      <button class="btn-code" on:click={run_code()}>Code</button>
      <button class="btn-exp" on:click={run_exp()}>Exp</button>
      <span class="p5-mal-out">{mal_out}</span>
      <span class="p5-code-out">{code_out}</span>
      <span class="p5-exp-out">{exp_out}</span>
    }
  }
}
"#;
    let p5_503_body = br#"{"error":"svc-unavailable"}"#;
    let p5_503_sha256 = sha256_hex(p5_503_body);
    let p5_strict_start_json = serde_json::to_vec(&json!({
        "method": 1,
        "path_segments": ["api", "p5", "strict"],
        "query_pairs": [],
        "header_pairs": [["content-type", "application/json"]],
        "has_body": true,
        "body_bytes": [123, 125],
        "credentials": 0,
        "origin_id": 2,
        "origin": neutral_origin
    }))
    .unwrap();
    let malformed_err_cap_wasm =
        build_synthetic_cap_wasm(&p5_strict_start_json, 3, b"{bad", 0, b"");
    let malformed_err_digest = sha256_hex(&malformed_err_cap_wasm);
    let codeless_err_cap_wasm = build_synthetic_cap_wasm(&p5_strict_start_json, 3, b"{}", 0, b"");
    let codeless_err_digest = sha256_hex(&codeless_err_cap_wasm);
    let explicit_unavail_cap_wasm = build_synthetic_cap_wasm(
        &p5_strict_start_json,
        3,
        br#"{"code":"unavailable","message":"explicit-unavailable"}"#,
        0,
        b"",
    );
    let explicit_unavail_digest = sha256_hex(&explicit_unavail_cap_wasm);

    let p5_strict_plan_json = json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "p5-api",
        "destination": neutral_origin,
        "transport": {
            "origin": neutral_origin,
            "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"p5"},{"kind":"literal","value":"strict"}],
            "query": {},
            "method": "POST",
            "headers": { "content-type": {"kind":"fixed","value":"application/json"} },
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 256,
            "response_bytes": 256,
            "deadline_ms": 5000,
            "evaluator": {
                "schema_version": 1,
                "rules": [
                    {"status":200,"body_sha256":null,"headers":{},"verdict":"applied","completion":{"tag":"ok","variant":null}},
                    {"status":503,"body_sha256":p5_503_sha256,"headers":{"x-app-refused":"unavailable"},"verdict":"not_applied","completion":{"tag":"failed","code":"unavailable"}}
                ]
            }
        }
    });
    let checked_p5_strict_plan = neutral_plans::parse(&p5_strict_plan_json.to_string()).unwrap();
    let p5_strict_plan_digest = checked_p5_strict_plan.digest().to_owned();
    let p5_strict_grants = make_grants(&p5_strict_plan_digest);
    let p5_strict_contract: NeutralContract = serde_json::from_value(json!({
        "schema_version": 1,
        "abi": "pn2",
        "codec": "pn_value1",
        "schemas": { "R": {"kind":"record","fields":{"out":{"kind":"text"}}} },
        "operations": {
            "mut_strict": {
                "kind": "mutation",
                "input": {"kind":"text"},
                "output": {"kind":"named","name":"R"},
                "ports": neutral_ports,
                "limits": NeutralLimits::default(),
                "errors": "host_failure1",
                "retry": "no_automatic_retry"
            }
        }
    }))
    .unwrap();
    let checked_p5_strict_contract =
        neutral_contract::validate(p5_strict_contract.clone()).unwrap();
    let p5_strict_contract_digest = checked_p5_strict_contract.digest();
    let make_strict_binding = |id: &str, digest: &str| -> (NeutralManifest, String) {
        let m: NeutralManifest = serde_json::from_value(json!({
            "schema_version": 1,
            "id": id,
            "abi": "pn2",
            "codec": "pn_value1",
            "delivery": Delivery::Runtime,
            "trust": Trust::ConfinedWasm,
            "instance_scope": "invocation",
            "implementation_digest": digest,
            "source_digest": digest,
            "allowed_imports": [],
            "configuration": {
                "contract_digest": &p5_strict_contract_digest,
                "schema": {"kind":"bool"},
                "custody": "browser",
                "value": {"tag":"bool","value":false}
            },
            "exports": {
                "mut_strict": {
                    "contract_digest": &p5_strict_contract_digest,
                    "operation": "mut_strict",
                    "ports": p5_strict_grants
                }
            }
        }))
        .unwrap();
        let b = neutral_binding::validate(
            m.clone(),
            &BTreeMap::from([(
                p5_strict_contract_digest.clone(),
                neutral_contract::validate(p5_strict_contract.clone()).unwrap(),
            )]),
        )
        .unwrap();
        (m, b.digest().to_owned())
    };
    let (mal_manifest, mal_b_digest) =
        make_strict_binding("p5.malformed_cap", &malformed_err_digest);
    let (code_manifest, code_b_digest) =
        make_strict_binding("p5.codeless_cap", &codeless_err_digest);
    let (exp_manifest, exp_b_digest) =
        make_strict_binding("p5.explicit_cap", &explicit_unavail_digest);
    let p5_strict_inputs = NeutralInputs::validate(NeutralPackage {
        schema_version: 1,
        contracts: BTreeMap::from([(p5_strict_contract_digest.clone(), p5_strict_contract)]),
        bindings: BTreeMap::from([
            ("p5.malformed_cap".into(), mal_manifest),
            ("p5.codeless_cap".into(), code_manifest),
            ("p5.explicit_cap".into(), exp_manifest),
        ]),
    })
    .unwrap();
    let strict_export_grant = json!({
        "mut_strict": {
            "contract_digest": &p5_strict_contract_digest,
            "operation": "mut_strict",
            "kind": "mutation",
            "limits": NeutralLimits::default(),
            "ports": p5_strict_grants
        }
    });
    let p5_strict_approval: boundary::Policy = serde_json::from_value(json!({
        "schema_version": 2,
        "bindings": {
            "p5.malformed_cap": { "digest": mal_b_digest, "delivery": Delivery::Runtime, "trust": Trust::ConfinedWasm, "exports": strict_export_grant },
            "p5.codeless_cap": { "digest": code_b_digest, "delivery": Delivery::Runtime, "trust": Trust::ConfinedWasm, "exports": strict_export_grant },
            "p5.explicit_cap": { "digest": exp_b_digest, "delivery": Delivery::Runtime, "trust": Trust::ConfinedWasm, "exports": strict_export_grant }
        },
        "actors": {
            "main": {
                "mut_malformed": { "binding": "p5.malformed_cap", "export": "mut_strict" },
                "mut_codeless": { "binding": "p5.codeless_cap", "export": "mut_strict" },
                "mut_explicit": { "binding": "p5.explicit_cap", "export": "mut_strict" }
            }
        }
    }))
    .unwrap();
    let p5_strict_pol = WodgetPolicy::from_value(json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "records": { "R": { "out": "text" } },
        "actors": { "main": { "reads": [], "uses": ["mut_malformed", "mut_codeless", "mut_explicit"] } },
        "operations": {
            "mut_malformed": { "kind": "mutation", "input": "text", "output": { "record": "R" }, "binding": "mut_malformed" },
            "mut_codeless": { "kind": "mutation", "input": "text", "output": { "record": "R" }, "binding": "mut_codeless" },
            "mut_explicit": { "kind": "mutation", "input": "text", "output": { "record": "R" }, "binding": "mut_explicit" }
        },
        "providers": {
            "mut_malformed": { "transport": "neutral", "configuration": { "binding": "p5.malformed_cap", "export": "mut_strict" } },
            "mut_codeless": { "transport": "neutral", "configuration": { "binding": "p5.codeless_cap", "export": "mut_strict" } },
            "mut_explicit": { "transport": "neutral", "configuration": { "binding": "p5.explicit_cap", "export": "mut_strict" } }
        }
    }))
    .unwrap();
    let mut p5_strict_err_bundle = compile_wasm_neutral(
        p5_strict_err_src,
        &p5_strict_pol,
        Profile::Legacy,
        &p5_strict_inputs,
        &p5_strict_approval,
        &WasmEmitOptions {
            embed: true,
            runtime_dir: Some(runtime_stage.clone()),
            runtime_catalog: catalog.clone(),
            neutral_plans: BTreeMap::from([(p5_strict_plan_digest, checked_p5_strict_plan)]),
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile pass5 p5_strict_err_bundle");
    assert_eq!(p5_strict_err_bundle.manifest.origins[&neutral_origin], 2);

    // ------------------------------------------------------------------------
    // Pass 6 Live Bundles (#1 WASM stream missing cap_on_response + trusted-host
    // JS codeless exception, #2 non-2xx neutral stream staging/chunks limits,
    // #3 Wire tight budgets + neutral rev-2 uncapped 0/0 budgets)
    // ------------------------------------------------------------------------
    let p6_stream_src = r#"
app "Pass6 Stream Non2xx App" {
  layout main;
  record R { out: text; }
  capability mut_no_resp mutation(text) -> R;
  capability query_no_resp query(text) -> R;
  capability mut_bounded mutation(text) -> R;
  capability query_bounded query(text) -> R;
  actor main {
    uses mut_no_resp, query_no_resp, mut_bounded, query_bounded;
    state mut_no_out: text = "idle";
    state q_no_out: text = "idle";
    state mut_bnd_out: text = "idle";
    state q_bnd_out: text = "idle";
    action run_mut_no() {
      set mut_no_out = "pending";
      await settled r = mut_no_resp("x");
      match (r) {
        Returned(v) => { set mut_no_out = "ok:" + v.out; }
        Failed(_) => { set mut_no_out = "refused"; }
        Unknown(_) => { set mut_no_out = "unknown"; }
        Cancelled => { set mut_no_out = "cancelled"; }
      }
    }
    action run_q_no() {
      set q_no_out = "pending";
      await settled r = query_no_resp("x");
      match (r) {
        Returned(v) => { set q_no_out = "ok:" + v.out; }
        Failed(_) => { set q_no_out = "failed"; }
        Unknown(_) => { set q_no_out = "unknown"; }
        Cancelled => { set q_no_out = "cancelled"; }
      }
    }
    action run_mut_bnd() {
      set mut_bnd_out = "pending";
      await settled r = mut_bounded("x");
      match (r) {
        Returned(v) => { set mut_bnd_out = "ok:" + v.out; }
        Failed(_) => { set mut_bnd_out = "refused"; }
        Unknown(_) => { set mut_bnd_out = "unknown"; }
        Cancelled => { set mut_bnd_out = "cancelled"; }
      }
    }
    action run_q_bnd() {
      set q_bnd_out = "pending";
      await settled r = query_bounded("x");
      match (r) {
        Returned(v) => { set q_bnd_out = "ok:" + v.out; }
        Failed(_) => { set q_bnd_out = "failed"; }
        Unknown(_) => { set q_bnd_out = "unknown"; }
        Cancelled => { set q_bnd_out = "cancelled"; }
      }
    }
    view {
      <button class="btn-p6-mut-no" on:click={run_mut_no()}>MutNo</button>
      <button class="btn-p6-q-no" on:click={run_q_no()}>QNo</button>
      <button class="btn-p6-mut-bnd" on:click={run_mut_bnd()}>MutBnd</button>
      <button class="btn-p6-q-bnd" on:click={run_q_bnd()}>QBnd</button>
      <span class="p6-mut-no-out">{mut_no_out}</span>
      <span class="p6-q-no-out">{q_no_out}</span>
      <span class="p6-mut-bnd-out">{mut_bnd_out}</span>
      <span class="p6-q-bnd-out">{q_bnd_out}</span>
    }
  }
}
"#;
    let p6_stream_start_json = serde_json::to_vec(&json!({
        "method": 1,
        "path_segments": ["api", "p6", "stream"],
        "query_pairs": [],
        "header_pairs": [["content-type", "application/json"]],
        "has_body": true,
        "body_bytes": [123, 125],
        "credentials": 0,
        "origin_id": 2,
        "origin": neutral_origin
    }))
    .unwrap();
    let p6_no_on_resp_wasm =
        build_synthetic_cap_wasm_opts(&p6_stream_start_json, None, Some((2, b"")));
    let p6_no_on_resp_digest = sha256_hex(&p6_no_on_resp_wasm);
    let p6_forbid_on_resp_wasm = build_synthetic_cap_wasm(
        &p6_stream_start_json,
        3,
        br#"{"code":"forbidden","message":"explicit-stream-forbidden"}"#,
        2,
        b"",
    );
    let p6_forbid_on_resp_digest = sha256_hex(&p6_forbid_on_resp_wasm);
    let p6_small_err_sha256 = sha256_hex(br#"{"err":"no"}"#);
    let p6_staging_err_sha256 = sha256_hex(&[b'S'; 40]);
    let mut p6_chunks_body = vec![b'C'; 20];
    p6_chunks_body.extend(std::iter::repeat_n(b'D', 20));
    let p6_chunks_err_sha256 = sha256_hex(&p6_chunks_body);
    let p6_stream_plan_json = json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "p6-api",
        "destination": neutral_origin,
        "transport": {
            "origin": neutral_origin,
            "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"p6"},{"kind":"literal","value":"stream"}],
            "query": {},
            "method": "POST",
            "headers": { "content-type": {"kind":"fixed","value":"application/json"} },
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 256,
            "response_bytes": 256,
            "deadline_ms": 5000,
            "stream": {
                "abi": "pn_stream1",
                "chunk_bytes": 16,
                "chunks": 2,
                "staging_bytes": 32
            },
            "evaluator": {
                "schema_version": 1,
                "rules": [
                    {"status":200,"body_sha256":null,"headers":{},"verdict":"applied","completion":{"tag":"end"}},
                    {"status":403,"body_sha256":p6_small_err_sha256,"headers":{"x-p6-refused":"forbidden"},"verdict":"not_applied","completion":{"tag":"failed","code":"forbidden"}},
                    {"status":403,"body_sha256":p6_staging_err_sha256,"headers":{"x-p6-refused":"forbidden"},"verdict":"not_applied","completion":{"tag":"failed","code":"forbidden"}},
                    {"status":403,"body_sha256":p6_chunks_err_sha256,"headers":{"x-p6-refused":"forbidden"},"verdict":"not_applied","completion":{"tag":"failed","code":"forbidden"}}
                ]
            }
        }
    });
    let checked_p6_stream_plan = neutral_plans::parse(&p6_stream_plan_json.to_string()).unwrap();
    let p6_stream_plan_digest = checked_p6_stream_plan.digest().to_owned();
    let p6_stream_grants = make_grants(&p6_stream_plan_digest);
    let p6_stream_contract: NeutralContract = serde_json::from_value(json!({
        "schema_version": 1,
        "abi": "pn2",
        "codec": "pn_value1",
        "schemas": { "R": {"kind":"record","fields":{"out":{"kind":"text"}}} },
        "operations": {
            "op_mut": {
                "kind": "mutation",
                "input": {"kind":"text"},
                "output": {"kind":"named","name":"R"},
                "ports": neutral_ports,
                "limits": NeutralLimits::default(),
                "errors": "host_failure1",
                "retry": "no_automatic_retry"
            },
            "op_q": {
                "kind": "query",
                "input": {"kind":"text"},
                "output": {"kind":"named","name":"R"},
                "ports": neutral_ports,
                "limits": NeutralLimits::default(),
                "errors": "host_failure1",
                "retry": "no_automatic_retry"
            }
        }
    }))
    .unwrap();
    let checked_p6_stream_contract =
        neutral_contract::validate(p6_stream_contract.clone()).unwrap();
    let p6_stream_contract_digest = checked_p6_stream_contract.digest();
    let make_p6_stream_binding = |id: &str, digest: &str| -> (NeutralManifest, String) {
        let m: NeutralManifest = serde_json::from_value(json!({
            "schema_version": 1,
            "id": id,
            "abi": "pn2",
            "codec": "pn_value1",
            "delivery": Delivery::Runtime,
            "trust": Trust::ConfinedWasm,
            "instance_scope": "invocation",
            "implementation_digest": digest,
            "source_digest": digest,
            "allowed_imports": [],
            "configuration": {
                "contract_digest": &p6_stream_contract_digest,
                "schema": {"kind":"bool"},
                "custody": "browser",
                "value": {"tag":"bool","value":false}
            },
            "exports": {
                "op_mut": {
                    "contract_digest": &p6_stream_contract_digest,
                    "operation": "op_mut",
                    "ports": p6_stream_grants
                },
                "op_q": {
                    "contract_digest": &p6_stream_contract_digest,
                    "operation": "op_q",
                    "ports": p6_stream_grants
                }
            }
        }))
        .unwrap();
        let b = neutral_binding::validate(
            m.clone(),
            &BTreeMap::from([(
                p6_stream_contract_digest.clone(),
                neutral_contract::validate(p6_stream_contract.clone()).unwrap(),
            )]),
        )
        .unwrap();
        (m, b.digest().to_owned())
    };
    let (p6_no_manifest, p6_no_b_digest) =
        make_p6_stream_binding("p6.no_on_resp_cap", &p6_no_on_resp_digest);
    let (p6_forbid_manifest, p6_forbid_b_digest) =
        make_p6_stream_binding("p6.forbid_cap", &p6_forbid_on_resp_digest);
    let p6_stream_inputs = NeutralInputs::validate(NeutralPackage {
        schema_version: 1,
        contracts: BTreeMap::from([(p6_stream_contract_digest.clone(), p6_stream_contract)]),
        bindings: BTreeMap::from([
            ("p6.no_on_resp_cap".into(), p6_no_manifest),
            ("p6.forbid_cap".into(), p6_forbid_manifest),
        ]),
    })
    .unwrap();
    let p6_stream_export_grants = json!({
        "op_mut": {
            "contract_digest": &p6_stream_contract_digest,
            "operation": "op_mut",
            "kind": "mutation",
            "limits": NeutralLimits::default(),
            "ports": p6_stream_grants
        },
        "op_q": {
            "contract_digest": &p6_stream_contract_digest,
            "operation": "op_q",
            "kind": "query",
            "limits": NeutralLimits::default(),
            "ports": p6_stream_grants
        }
    });
    let p6_stream_approval: boundary::Policy = serde_json::from_value(json!({
        "schema_version": 2,
        "bindings": {
            "p6.no_on_resp_cap": { "digest": p6_no_b_digest, "delivery": Delivery::Runtime, "trust": Trust::ConfinedWasm, "exports": p6_stream_export_grants },
            "p6.forbid_cap": { "digest": p6_forbid_b_digest, "delivery": Delivery::Runtime, "trust": Trust::ConfinedWasm, "exports": p6_stream_export_grants }
        },
        "actors": {
            "main": {
                "mut_no_resp": { "binding": "p6.no_on_resp_cap", "export": "op_mut" },
                "query_no_resp": { "binding": "p6.no_on_resp_cap", "export": "op_q" },
                "mut_bounded": { "binding": "p6.forbid_cap", "export": "op_mut" },
                "query_bounded": { "binding": "p6.forbid_cap", "export": "op_q" }
            }
        }
    }))
    .unwrap();
    let p6_stream_pol = WodgetPolicy::from_value(json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "records": { "R": { "out": "text" } },
        "actors": { "main": { "reads": [], "uses": ["mut_no_resp", "query_no_resp", "mut_bounded", "query_bounded"] } },
        "operations": {
            "mut_no_resp": { "kind": "mutation", "input": "text", "output": { "record": "R" }, "binding": "mut_no_resp" },
            "query_no_resp": { "kind": "query", "input": "text", "output": { "record": "R" }, "binding": "query_no_resp" },
            "mut_bounded": { "kind": "mutation", "input": "text", "output": { "record": "R" }, "binding": "mut_bounded" },
            "query_bounded": { "kind": "query", "input": "text", "output": { "record": "R" }, "binding": "query_bounded" }
        },
        "providers": {
            "mut_no_resp": { "transport": "neutral", "configuration": { "binding": "p6.no_on_resp_cap", "export": "op_mut" } },
            "query_no_resp": { "transport": "neutral", "configuration": { "binding": "p6.no_on_resp_cap", "export": "op_q" } },
            "mut_bounded": { "transport": "neutral", "configuration": { "binding": "p6.forbid_cap", "export": "op_mut" } },
            "query_bounded": { "transport": "neutral", "configuration": { "binding": "p6.forbid_cap", "export": "op_q" } }
        }
    }))
    .unwrap();
    let mut p6_stream_bundle = compile_wasm_neutral(
        p6_stream_src,
        &p6_stream_pol,
        Profile::Legacy,
        &p6_stream_inputs,
        &p6_stream_approval,
        &WasmEmitOptions {
            embed: true,
            runtime_dir: Some(runtime_stage.clone()),
            runtime_catalog: catalog.clone(),
            neutral_plans: BTreeMap::from([(p6_stream_plan_digest, checked_p6_stream_plan)]),
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile pass6 p6_stream_bundle");
    assert_eq!(p6_stream_bundle.manifest.origins[&neutral_origin], 2);

    // Pass 6 #1b: Trusted-host JS capability throwing codeless Error vs explicit { code: 'forbidden' }
    let p6_js_src = r#"
app "Pass6 TrustedHost JS Exception App" {
  layout main;
  record R { out: text; rows: list<text>; }
  capability mut_js mutation(text) -> R;
  actor main {
    uses mut_js;
    state js_out: text = "idle";
    action run_js(mode: text) {
      set js_out = "pending";
      await settled r = mut_js(mode);
      match (r) {
        Returned(v) => { if ((mode == "complete" && length(v.rows) == 6000) || (mode == "large" && length(v.rows) == 12000)) { set js_out = v.out; } else { set js_out = "wrong size"; } }
        Failed(_) => { set js_out = "refused"; }
        Unknown(_) => { set js_out = "unknown"; }
        Cancelled => { set js_out = "cancelled"; }
      }
    }
    view {
      <button class="btn-p6-js-boom" on:click={run_js("boom")}>Boom</button>
      <button class="btn-p6-js-forbid" on:click={run_js("forbidden")}>Forbid</button>
      <button class="btn-complete-js" on:click={run_js("complete")}>Complete</button>
      <button class="btn-large-js" on:click={run_js("large")}>Large</button>
      <button class="btn-deep-js" on:click={run_js("deep")}>Deep</button>
      <button class="btn-invalid-js" on:click={run_js("invalid")}>Invalid</button>
      <span class="p6-js-out">{js_out}</span>
    }
  }
}
"#;
    let p6_js_forbid_sha256 = sha256_hex(br#"{"err":"forbid"}"#);
    let p6_js_plan_json = json!({
        "schema_version": 2,
        "family": "transport",
        "audience": "p6-js-api",
        "destination": neutral_origin,
        "transport": {
            "origin": neutral_origin,
            "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"p6"},{"kind":"literal","value":"js"}],
            "query": {},
            "method": "POST",
            "headers": { "content-type": {"kind":"fixed","value":"application/json"} },
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 256,
            "response_bytes": 0,
            "deadline_ms": 5000,
            "evaluator": {
                "schema_version": 1,
                "rules": [
                    {"status":200,"body_sha256":null,"headers":{},"verdict":"applied","completion":{"tag":"ok","variant":null}},
                    {"status":403,"body_sha256":p6_js_forbid_sha256,"headers":{"x-p6-refused":"forbidden"},"verdict":"not_applied","completion":{"tag":"failed","code":"forbidden"}}
                ]
            }
        }
    });
    let checked_p6_js_plan = neutral_plans::parse(&p6_js_plan_json.to_string()).unwrap();
    let p6_js_plan_digest = checked_p6_js_plan.digest().to_owned();
    let p6_js_grants = make_grants(&p6_js_plan_digest);
    let p6_js_contract: NeutralContract = serde_json::from_value(json!({
        "schema_version": 1,
        "abi": "pn2",
        "codec": "pn_value1",
        "schemas": { "R": {"kind":"record","fields":{"out":{"kind":"text"},"rows":{"kind":"list","item":{"kind":"text"}}}} },
        "operations": {
            "mut_js": {
                "kind": "mutation",
                "input": {"kind":"text"},
                "output": {"kind":"named","name":"R"},
                "ports": neutral_ports,
                "limits": NeutralLimits::default(),
                "errors": "host_failure1",
                "retry": "no_automatic_retry"
            }
        }
    }))
    .unwrap();
    let checked_p6_js_contract = neutral_contract::validate(p6_js_contract.clone()).unwrap();
    let p6_js_contract_digest = checked_p6_js_contract.digest();
    let p6_js_impl_digest = "b".repeat(64);
    let p6_js_manifest: NeutralManifest = serde_json::from_value(json!({
        "schema_version": 1,
        "id": "p6.js_cap",
        "abi": "pn2",
        "codec": "pn_value1",
        "delivery": Delivery::Runtime,
        "trust": Trust::TrustedHost,
        "instance_scope": "invocation",
        "implementation_digest": &p6_js_impl_digest,
        "configuration": {
            "contract_digest": &p6_js_contract_digest,
            "schema": {"kind":"bool"},
            "custody": "browser",
            "value": {"tag":"bool","value":false}
        },
        "exports": {
            "mut_js": {
                "contract_digest": &p6_js_contract_digest,
                "operation": "mut_js",
                "ports": p6_js_grants
            }
        }
    }))
    .unwrap();
    let checked_p6_js_binding = neutral_binding::validate(
        p6_js_manifest.clone(),
        &BTreeMap::from([(p6_js_contract_digest.clone(), checked_p6_js_contract)]),
    )
    .unwrap();
    let p6_js_inputs = NeutralInputs::validate(NeutralPackage {
        schema_version: 1,
        contracts: BTreeMap::from([(p6_js_contract_digest.clone(), p6_js_contract)]),
        bindings: BTreeMap::from([("p6.js_cap".into(), p6_js_manifest)]),
    })
    .unwrap();
    let p6_js_approval: boundary::Policy = serde_json::from_value(json!({
        "schema_version": 2,
        "bindings": {
            "p6.js_cap": {
                "digest": checked_p6_js_binding.digest(),
                "delivery": Delivery::Runtime,
                "trust": Trust::TrustedHost,
                "exports": {
                    "mut_js": {
                        "contract_digest": &p6_js_contract_digest,
                        "operation": "mut_js",
                        "kind": "mutation",
                        "limits": NeutralLimits::default(),
                        "ports": p6_js_grants
                    }
                }
            }
        },
        "actors": { "main": { "mut_js": { "binding": "p6.js_cap", "export": "mut_js" } } }
    }))
    .unwrap();
    let p6_js_pol = WodgetPolicy::from_value(json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "records": { "R": { "out": "text", "rows": {"list":"text"} } },
        "actors": { "main": { "reads": [], "uses": ["mut_js"] } },
        "operations": {
            "mut_js": { "kind": "mutation", "input": "text", "output": { "record": "R" }, "binding": "mut_js" }
        },
        "providers": {
            "mut_js": { "transport": "neutral", "configuration": { "binding": "p6.js_cap", "export": "mut_js" } }
        }
    }))
    .unwrap();
    let js_options = WasmEmitOptions {
        embed: true,
        // The profile mismatch and truncation controls supply an aggregate
        // WIR override. Only the shared ABI accepts that input.
        per_actor_isolation: false,
        runtime_dir: Some(shared_dir),
        neutral_plans: BTreeMap::from([(p6_js_plan_digest, checked_p6_js_plan)]),
        ..WasmEmitOptions::default()
    };
    let p6_js_bundle = compile_wasm_neutral(
        p6_js_src,
        &p6_js_pol,
        Profile::Legacy,
        &p6_js_inputs,
        &p6_js_approval,
        &js_options,
    )
    .expect("compile pass6 p6_js_bundle");

    let complete_js_bundle = compile_wasm_neutral(
        p6_js_src,
        &p6_js_pol,
        Profile::Legacy,
        &p6_js_inputs,
        &p6_js_approval,
        &WasmEmitOptions {
            value_profile: Some(wodget::wasm::ValueProfile::Complete),
            ..js_options
        },
    )
    .expect("compile complete-value neutral actor");

    // Pass 6 #3a: Wire tight request_bytes=32 & response_bytes=24 (body-only response, relative URL+body request)
    let p6_wire_src = r#"
app "Pass6 Wire Tight Budget App" {
  layout main;
  record PatchBody { v: text; }
  record PatchIn { id: text; tag: option<text>; changes: patch<PatchBody>; }
  record PatchOut { ok: bool; }
  union PatchRes { Saved(PatchOut); Rejected; }
  capability patch_p6 mutation(PatchIn) -> PatchRes;
  actor main {
    uses patch_p6;
    state w_out: text = "idle";
    action run_ok() {
      set w_out = "pending";
      await settled r = patch_p6(PatchIn { id: "7", tag: null, changes: changes(PatchBody { v: "" }, PatchBody { v: "a" }) });
      match (r) {
        Returned(res) => {
          match (res) {
            Saved(v) => { set w_out = if v.ok then "ok" else "false"; }
            Rejected => { set w_out = "rejected"; }
          }
        }
        Failed(_) => { set w_out = "failed"; }
        Unknown(_) => { set w_out = "unknown"; }
        Cancelled => { set w_out = "cancelled"; }
      }
    }
    action run_big() {
      set w_out = "pending";
      await settled r = patch_p6(PatchIn { id: "7", tag: null, changes: changes(PatchBody { v: "" }, PatchBody { v: "01234567890123456789" }) });
      match (r) {
        Returned(_) => { set w_out = "ok"; }
        Failed(_) => { set w_out = "failed"; }
        Unknown(_) => { set w_out = "unknown"; }
        Cancelled => { set w_out = "cancelled"; }
      }
    }
    view {
      <button class="btn-p6-wire-ok" on:click={run_ok()}>Ok</button>
      <button class="btn-p6-wire-big" on:click={run_big()}>Big</button>
      <span class="p6-wire-out">{w_out}</span>
    }
  }
}
"#;
    let p6_wire_pol = WodgetPolicy::from_json(
        r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {
    "PatchBody": { "v": "text" },
    "PatchIn": { "id": "text", "tag": { "option": "text" }, "changes": { "patch": { "record": "PatchBody" } } },
    "PatchOut": { "ok": "bool" }
  },
  "unions": {
    "PatchRes": {
      "Saved": { "record": "PatchOut" },
      "Rejected": null
    }
  },
  "providers": {
    "patch_p6": {
      "transport": "wire",
      "path": "/api/p6/items/{id}",
      "configuration": {
        "schema_version": 2,
        "operation_id": "p6.patch",
        "method": "PATCH",
        "parameters": [
          { "field": "id", "location": "path", "name": "id" },
          { "field": "tag", "location": "query", "name": "tag" }
        ],
        "body": { "field": "changes", "nonempty": true },
        "responses": [
          { "status": 200, "variant": "Saved", "body": "json", "effect": "applied" },
          { "status": 409, "variant": "Rejected", "body": "empty", "effect": "not_applied" }
        ],
        "request_bytes": 32,
        "response_bytes": 24
      }
    }
  },
  "operations": {
    "patch_p6": { "kind": "mutation", "input": { "record": "PatchIn" }, "output": { "record": "PatchRes" }, "binding": "patch_p6" }
  },
  "actors": { "main": { "reads": [], "uses": ["patch_p6"] } }
}"#,
    )
    .unwrap();
    let mut p6_wire_bundle = compile_wasm_embed(p6_wire_src, &p6_wire_pol, Profile::Legacy)
        .expect("compile pass6 p6_wire_bundle");

    // Pass 6 #3b: Neutral rev-2 buffered plan with uncapped request_bytes=0 & response_bytes=0
    let p6_v2_src = r#"
app "Pass6 Neutral V2 Uncapped App" {
  layout main;
  record R { out: text; }
  capability fetch_v2 query(text) -> R;
  actor main {
    uses fetch_v2;
    state v2_out: text = "idle";
    action run_v2() {
      set v2_out = "pending";
      await settled r = fetch_v2("go");
      match (r) {
        Returned(v) => { set v2_out = "ok:" + v.out; }
        Failed(_) => { set v2_out = "failed"; }
        Unknown(_) => { set v2_out = "unknown"; }
        Cancelled => { set v2_out = "cancelled"; }
      }
    }
    view {
      <button class="btn-p6-v2-go" on:click={run_v2()}>V2</button>
      <span class="p6-v2-out">{v2_out}</span>
    }
  }
}
"#;
    let p6_v2_plan_json = json!({
        "schema_version": 2,
        "family": "transport",
        "audience": "p6-v2-api",
        "destination": neutral_origin,
        "transport": {
            "origin": neutral_origin,
            "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"p6"},{"kind":"literal","value":"v2"}],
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
                    {"status":200,"body_sha256":null,"headers":{},"verdict":"applied","completion":{"tag":"ok","variant":null}}
                ]
            }
        }
    });
    let checked_p6_v2_plan = neutral_plans::parse(&p6_v2_plan_json.to_string()).unwrap();
    let p6_v2_plan_digest = checked_p6_v2_plan.digest().to_owned();
    let p6_v2_grants = make_grants(&p6_v2_plan_digest);
    let p6_v2_limits = NeutralLimits {
        bytes: 0,
        nodes: 0,
        depth: 8,
        items: 0,
    };
    let p6_v2_contract: NeutralContract = serde_json::from_value(json!({
        "schema_version": 2,
        "abi": "pn2",
        "codec": "pn_value1",
        "schemas": { "R": {"kind":"record","fields":{"out":{"kind":"text"}}} },
        "operations": {
            "fetch_v2": {
                "kind": "query",
                "input": {"kind":"text"},
                "output": {"kind":"named","name":"R"},
                "ports": neutral_ports,
                "limits": p6_v2_limits,
                "errors": "host_failure1",
                "retry": "no_automatic_retry"
            }
        }
    }))
    .unwrap();
    let checked_p6_v2_contract = neutral_contract::validate(p6_v2_contract.clone()).unwrap();
    let p6_v2_contract_digest = checked_p6_v2_contract.digest();
    let p6_v2_manifest: NeutralManifest = serde_json::from_value(json!({
        "schema_version": 1,
        "id": "p6.v2_cap",
        "abi": "pn2",
        "codec": "pn_value1",
        "delivery": Delivery::Runtime,
        "trust": Trust::ConfinedWasm,
        "instance_scope": "invocation",
        "implementation_digest": &cap_digest,
        "source_digest": &cap_digest,
        "allowed_imports": &pinned_wasi_imports,
        "configuration": {
            "contract_digest": &p6_v2_contract_digest,
            "schema": {"kind":"bool"},
            "custody": "browser",
            "value": {"tag":"bool","value":false}
        },
        "exports": {
            "fetch_v2": {
                "contract_digest": &p6_v2_contract_digest,
                "operation": "fetch_v2",
                "ports": p6_v2_grants
            }
        }
    }))
    .unwrap();
    let checked_p6_v2_binding = neutral_binding::validate(
        p6_v2_manifest.clone(),
        &BTreeMap::from([(p6_v2_contract_digest.clone(), checked_p6_v2_contract)]),
    )
    .unwrap();
    let p6_v2_inputs = NeutralInputs::validate(NeutralPackage {
        schema_version: 1,
        contracts: BTreeMap::from([(p6_v2_contract_digest.clone(), p6_v2_contract)]),
        bindings: BTreeMap::from([("p6.v2_cap".into(), p6_v2_manifest)]),
    })
    .unwrap();
    let p6_v2_approval: boundary::Policy = serde_json::from_value(json!({
        "schema_version": 2,
        "bindings": {
            "p6.v2_cap": {
                "digest": checked_p6_v2_binding.digest(),
                "delivery": Delivery::Runtime,
                "trust": Trust::ConfinedWasm,
                "exports": {
                    "fetch_v2": {
                        "contract_digest": &p6_v2_contract_digest,
                        "operation": "fetch_v2",
                        "kind": "query",
                        "limits": p6_v2_limits,
                        "ports": p6_v2_grants
                    }
                }
            }
        },
        "actors": { "main": { "fetch_v2": { "binding": "p6.v2_cap", "export": "fetch_v2" } } }
    }))
    .unwrap();
    let p6_v2_pol = WodgetPolicy::from_value(json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "records": { "R": { "out": "text" } },
        "actors": { "main": { "reads": [], "uses": ["fetch_v2"] } },
        "operations": {
            "fetch_v2": { "kind": "query", "input": "text", "output": { "record": "R" }, "binding": "fetch_v2" }
        },
        "providers": {
            "fetch_v2": { "transport": "neutral", "configuration": { "binding": "p6.v2_cap", "export": "fetch_v2" } }
        }
    }))
    .unwrap();
    let mut p6_v2_bundle = compile_wasm_neutral(
        p6_v2_src,
        &p6_v2_pol,
        Profile::Legacy,
        &p6_v2_inputs,
        &p6_v2_approval,
        &WasmEmitOptions {
            embed: true,
            runtime_dir: Some(runtime_stage.clone()),
            runtime_catalog: catalog.clone(),
            neutral_plans: BTreeMap::from([(p6_v2_plan_digest, checked_p6_v2_plan)]),
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile pass6 p6_v2_bundle");
    let p6_v2_origin_id = p6_v2_bundle.manifest.origins[&neutral_origin];

    // ------------------------------------------------------------------------
    // Pass 7 Live Chromium Bundles (#2a, #2b, #3 via mountP6Js, #4)
    // ------------------------------------------------------------------------
    // Pass 7 #2a: WASM actor stream capability exporting cap_on_response but OMITTING cap_on_chunk.
    let p7_wasm_stream_src = r#"
app "Pass7 WASM Stream Missing CapOnChunk" {
  layout main;
  record R { out: text; }
  capability stream_no_chunk stream(text) -> R;
  actor main {
    uses stream_no_chunk;
    state out: text = "idle";
    resource feed: R = stream_no_chunk("go") ready on_item;
    action on_item(v: R) {
      set out = "ok:" + v.out;
    }
    view {
      <span class="p7-no-chunk-out">{feed.status}</span>
      <span class="p7-no-chunk-val">{out}</span>
    }
  }
}
"#;
    let p7_no_chunk_start_json = serde_json::to_vec(&json!({
        "origin_id": 2,
        "origin": neutral_origin,
        "method": 0,
        "credentials": 0,
        "path_segments": ["api", "p7", "stream"],
        "query_pairs": [],
        "header_pairs": [],
        "has_body": false,
        "body_bytes": []
    }))
    .unwrap();
    let p7_no_chunk_wasm = build_synthetic_cap_wasm_opts(
        &p7_no_chunk_start_json,
        Some((2, br#"{"out":"BAD_FALLBACK"}"#)),
        None,
    );
    let p7_no_chunk_digest = sha256_hex(&p7_no_chunk_wasm);
    let p7_wasm_stream_plan_json = json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "p7-stream-api",
        "destination": neutral_origin,
        "transport": {
            "origin": neutral_origin,
            "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"p7"},{"kind":"literal","value":"stream"}],
            "query": {},
            "method": "GET",
            "headers": {},
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 256,
            "response_bytes": 256,
            "deadline_ms": 5000,
            "stream": {
                "abi": "pn_stream1",
                "chunk_bytes": 16,
                "chunks": 2,
                "staging_bytes": 32
            },
            "evaluator": {
                "schema_version": 1,
                "rules": [
                    {"status":200,"body_sha256":null,"headers":{},"verdict":"applied","completion":{"tag":"end"}}
                ]
            }
        }
    });
    let checked_p7_wasm_stream_plan =
        neutral_plans::parse(&p7_wasm_stream_plan_json.to_string()).unwrap();
    let p7_wasm_stream_plan_digest = checked_p7_wasm_stream_plan.digest().to_owned();
    let p7_wasm_stream_grants = make_grants(&p7_wasm_stream_plan_digest);
    let p7_stream_plan_json = json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "p7-stream-api",
        "destination": neutral_origin,
        "transport": {
            "origin": neutral_origin,
            "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"p7"},{"kind":"literal","value":"stream"}],
            "query": {},
            "method": "GET",
            "headers": {},
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 256,
            "response_bytes": 256,
            "deadline_ms": 5000,
            "stream": {
                "abi": "pn_stream1",
                "chunk_bytes": 16,
                "chunks": 2,
                "staging_bytes": 32
            },
            "evaluator": {
                "schema_version": 1,
                "rules": [
                    {"status":200,"body_sha256":null,"headers":{},"verdict":"applied","completion":{"tag":"ok","variant":null}}
                ]
            }
        }
    });
    let checked_p7_stream_plan = neutral_plans::parse(&p7_stream_plan_json.to_string()).unwrap();
    let p7_stream_plan_digest = checked_p7_stream_plan.digest().to_owned();
    let p7_stream_grants = make_grants(&p7_stream_plan_digest);
    let p7_wasm_stream_contract: NeutralContract = serde_json::from_value(json!({
        "schema_version": 1,
        "abi": "pn2",
        "codec": "pn_value1",
        "schemas": { "R": {"kind":"record","fields":{"out":{"kind":"text"}}} },
        "operations": {
            "stream_no_chunk": {
                "kind": "stream",
                "input": {"kind":"text"},
                "output": {"kind":"named","name":"R"},
                "ports": neutral_ports,
                "limits": NeutralLimits::default(),
                "errors": "host_failure1",
                "retry": "no_automatic_retry"
            }
        }
    }))
    .unwrap();
    let checked_p7_wasm_contract =
        neutral_contract::validate(p7_wasm_stream_contract.clone()).unwrap();
    let p7_wasm_contract_digest = checked_p7_wasm_contract.digest();
    let p7_wasm_manifest: NeutralManifest = serde_json::from_value(json!({
        "schema_version": 1,
        "id": "p7.no_chunk_cap",
        "abi": "pn2",
        "codec": "pn_value1",
        "delivery": Delivery::Runtime,
        "trust": Trust::ConfinedWasm,
        "instance_scope": "invocation",
        "implementation_digest": &p7_no_chunk_digest,
        "source_digest": &p7_no_chunk_digest,
        "allowed_imports": [],
        "configuration": {
            "contract_digest": &p7_wasm_contract_digest,
            "schema": {"kind":"bool"},
            "custody": "browser",
            "value": {"tag":"bool","value":false}
        },
        "exports": {
            "stream_no_chunk": {
                "contract_digest": &p7_wasm_contract_digest,
                "operation": "stream_no_chunk",
                "ports": p7_wasm_stream_grants
            }
        }
    }))
    .unwrap();
    let checked_p7_wasm_binding = neutral_binding::validate(
        p7_wasm_manifest.clone(),
        &BTreeMap::from([(p7_wasm_contract_digest.clone(), checked_p7_wasm_contract)]),
    )
    .unwrap();
    let p7_wasm_inputs = NeutralInputs::validate(NeutralPackage {
        schema_version: 1,
        contracts: BTreeMap::from([(p7_wasm_contract_digest.clone(), p7_wasm_stream_contract)]),
        bindings: BTreeMap::from([("p7.no_chunk_cap".into(), p7_wasm_manifest)]),
    })
    .unwrap();
    let p7_wasm_approval: boundary::Policy = serde_json::from_value(json!({
        "schema_version": 2,
        "bindings": {
            "p7.no_chunk_cap": {
                "digest": checked_p7_wasm_binding.digest(),
                "delivery": Delivery::Runtime,
                "trust": Trust::ConfinedWasm,
                "exports": {
                    "stream_no_chunk": {
                        "contract_digest": &p7_wasm_contract_digest,
                        "operation": "stream_no_chunk",
                        "kind": "stream",
                        "limits": NeutralLimits::default(),
                        "ports": p7_wasm_stream_grants
                    }
                }
            }
        },
        "actors": { "main": { "stream_no_chunk": { "binding": "p7.no_chunk_cap", "export": "stream_no_chunk" } } }
    }))
    .unwrap();
    let p7_wasm_pol = WodgetPolicy::from_value(json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "records": { "R": { "out": "text" } },
        "actors": { "main": { "reads": [], "uses": ["stream_no_chunk"] } },
        "operations": {
            "stream_no_chunk": { "kind": "stream", "input": "text", "output": { "record": "R" }, "binding": "stream_no_chunk" }
        },
        "providers": {
            "stream_no_chunk": { "transport": "neutral", "configuration": { "binding": "p7.no_chunk_cap", "export": "stream_no_chunk" } }
        }
    }))
    .unwrap();
    let mut p7_wasm_stream_bundle = compile_wasm_neutral(
        p7_wasm_stream_src,
        &p7_wasm_pol,
        Profile::Legacy,
        &p7_wasm_inputs,
        &p7_wasm_approval,
        &WasmEmitOptions {
            embed: true,
            runtime_dir: Some(runtime_stage.clone()),
            runtime_catalog: catalog.clone(),
            neutral_plans: BTreeMap::from([(
                p7_wasm_stream_plan_digest,
                checked_p7_wasm_stream_plan,
            )]),
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile pass7 p7_wasm_stream_bundle");
    assert_eq!(p7_wasm_stream_bundle.manifest.origins[&neutral_origin], 2);

    // Pass 7 #2b: Trusted-host JS capability with stream_limits (enforced via readBoundedStreamBytes)
    let p7_js_stream_src = r#"
app "Pass7 TrustedHost JS Stream Bounds" {
  layout main;
  record R { out: text; }
  capability js_stream query(text) -> R;
  actor main {
    uses js_stream;
    state out: text = "idle";
    action run_mode(m: text) {
      set out = "pending";
      await settled r = js_stream(m);
      match (r) {
        Returned(v) => { set out = "ok:" + v.out; }
        Failed(_) => { set out = "failed"; }
        Unknown(_) => { set out = "unknown"; }
        Cancelled => { set out = "cancelled"; }
      }
    }
    view {
      <button class="btn-p7-js-staging" on:click={run_mode("staging")}>Staging</button>
      <button class="btn-p7-js-chunks" on:click={run_mode("chunks")}>Chunks</button>
      <button class="btn-p7-js-ok" on:click={run_mode("ok")}>Ok</button>
      <span class="p7-js-stream-out">{out}</span>
    }
  }
}
"#;
    let p7_js_stream_contract: NeutralContract = serde_json::from_value(json!({
        "schema_version": 1,
        "abi": "pn2",
        "codec": "pn_value1",
        "schemas": { "R": {"kind":"record","fields":{"out":{"kind":"text"}}} },
        "operations": {
            "js_stream": {
                "kind": "query",
                "input": {"kind":"text"},
                "output": {"kind":"named","name":"R"},
                "ports": neutral_ports,
                "limits": NeutralLimits::default(),
                "errors": "host_failure1",
                "retry": "no_automatic_retry"
            }
        }
    }))
    .unwrap();
    let checked_p7_js_stream_contract =
        neutral_contract::validate(p7_js_stream_contract.clone()).unwrap();
    let p7_js_stream_contract_digest = checked_p7_js_stream_contract.digest();
    let p7_js_stream_impl_digest = "e".repeat(64);
    let p7_js_stream_manifest: NeutralManifest = serde_json::from_value(json!({
        "schema_version": 1,
        "id": "p7.js_stream_cap",
        "abi": "pn2",
        "codec": "pn_value1",
        "delivery": Delivery::Runtime,
        "trust": Trust::TrustedHost,
        "instance_scope": "invocation",
        "implementation_digest": &p7_js_stream_impl_digest,
        "configuration": {
            "contract_digest": &p7_js_stream_contract_digest,
            "schema": {"kind":"bool"},
            "custody": "browser",
            "value": {"tag":"bool","value":false}
        },
        "exports": {
            "js_stream": {
                "contract_digest": &p7_js_stream_contract_digest,
                "operation": "js_stream",
                "ports": p7_stream_grants
            }
        }
    }))
    .unwrap();
    let checked_p7_js_stream_binding = neutral_binding::validate(
        p7_js_stream_manifest.clone(),
        &BTreeMap::from([(
            p7_js_stream_contract_digest.clone(),
            checked_p7_js_stream_contract,
        )]),
    )
    .unwrap();
    let p7_js_stream_inputs = NeutralInputs::validate(NeutralPackage {
        schema_version: 1,
        contracts: BTreeMap::from([(p7_js_stream_contract_digest.clone(), p7_js_stream_contract)]),
        bindings: BTreeMap::from([("p7.js_stream_cap".into(), p7_js_stream_manifest)]),
    })
    .unwrap();
    let p7_js_stream_approval: boundary::Policy = serde_json::from_value(json!({
        "schema_version": 2,
        "bindings": {
            "p7.js_stream_cap": {
                "digest": checked_p7_js_stream_binding.digest(),
                "delivery": Delivery::Runtime,
                "trust": Trust::TrustedHost,
                "exports": {
                    "js_stream": {
                        "contract_digest": &p7_js_stream_contract_digest,
                        "operation": "js_stream",
                        "kind": "query",
                        "limits": NeutralLimits::default(),
                        "ports": p7_stream_grants
                    }
                }
            }
        },
        "actors": { "main": { "js_stream": { "binding": "p7.js_stream_cap", "export": "js_stream" } } }
    }))
    .unwrap();
    let p7_js_stream_pol = WodgetPolicy::from_value(json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "records": { "R": { "out": "text" } },
        "actors": { "main": { "reads": [], "uses": ["js_stream"] } },
        "operations": {
            "js_stream": { "kind": "query", "input": "text", "output": { "record": "R" }, "binding": "js_stream" }
        },
        "providers": {
            "js_stream": { "transport": "neutral", "configuration": { "binding": "p7.js_stream_cap", "export": "js_stream" } }
        }
    }))
    .unwrap();
    let mut p7_js_stream_bundle = compile_wasm_neutral(
        p7_js_stream_src,
        &p7_js_stream_pol,
        Profile::Legacy,
        &p7_js_stream_inputs,
        &p7_js_stream_approval,
        &WasmEmitOptions {
            embed: true,
            runtime_dir: Some(runtime_stage.clone()),
            runtime_catalog: catalog.clone(),
            neutral_plans: BTreeMap::from([(p7_stream_plan_digest, checked_p7_stream_plan)]),
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile pass7 p7_js_stream_bundle");

    // Pass 7 #4: Wire GET route with >256-byte (320-byte) dynamic path segment + 320-byte query value
    let p7_long_seg = "p".repeat(320);
    let p7_long_q = "q".repeat(320);
    let p7_wire_long_src = format!(
        r#"
app "Pass7 Wire Long Seg Query" {{
  layout main;
  record LongIn {{ id: text; q: text; }}
  record LongOut {{ ok: text; }}
  capability get_long query(LongIn) -> LongOut;
  actor main {{
    uses get_long;
    state out: text = "idle";
    action run_long() {{
      set out = "pending";
      await settled r = get_long(LongIn {{ id: "{p7_long_seg}", q: "{p7_long_q}" }});
      match (r) {{
        Returned(v) => {{ set out = "ok:" + v.ok; }}
        Failed(_) => {{ set out = "failed"; }}
        Unknown(_) => {{ set out = "unknown"; }}
        Cancelled => {{ set out = "cancelled"; }}
      }}
    }}
    view {{
      <button class="btn-p7-wire-long" on:click={{run_long()}}>LongWire</button>
      <span class="p7-wire-long-out">{{out}}</span>
    }}
  }}
}}
"#
    );
    let p7_wire_long_pol = WodgetPolicy::from_json(
        r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {
    "LongIn": { "id": "text", "q": "text" },
    "LongOut": { "ok": "text" }
  },
  "providers": {
    "get_long": {
      "transport": "wire",
      "path": "/api/p7/items/{id}",
      "configuration": {
        "schema_version": 1,
        "operation_id": "p7.long",
        "method": "GET",
        "parameters": [
          { "field": "id", "location": "path", "name": "id" },
          { "field": "q", "location": "query", "name": "q" }
        ],
        "request_bytes": 2048,
        "response_bytes": 512
      }
    }
  },
  "operations": {
    "get_long": { "kind": "query", "input": { "record": "LongIn" }, "output": { "record": "LongOut" }, "binding": "get_long" }
  },
  "actors": { "main": { "reads": [], "uses": ["get_long"] } }
}"#,
    )
    .unwrap();
    let mut p7_wire_long_bundle =
        compile_wasm_embed(&p7_wire_long_src, &p7_wire_long_pol, Profile::Legacy)
            .expect("compile pass7 p7_wire_long_bundle");

    // ------------------------------------------------------------------------
    // Pass 8 Live Chromium Bundles (#1a/#1b query over streaming HTTP transport
    // with ok + body_sha256 receipt; #2 neutral dynamic path capped at 4096B)
    // ------------------------------------------------------------------------
    let p8_stream_query_src = r#"
app "Pass8 Stream Query Receipt App" {
  layout main;
  record R { out: text; }
  capability q_chunk query(text) -> R;
  capability q_resp query(text) -> R;
  actor main {
    uses q_chunk, q_resp;
    state chunk_out: text = "idle";
    state resp_out: text = "idle";
    action run_chunk(mode: text) {
      set chunk_out = "pending";
      await settled r = q_chunk(mode);
      match (r) {
        Returned(v) => { set chunk_out = "ok:" + v.out; }
        Failed(_) => { set chunk_out = "failed"; }
        Unknown(_) => { set chunk_out = "unknown"; }
        Cancelled => { set chunk_out = "cancelled"; }
      }
    }
    action run_resp(mode: text) {
      set resp_out = "pending";
      await settled r = q_resp(mode);
      match (r) {
        Returned(v) => { set resp_out = "ok:" + v.out; }
        Failed(_) => { set resp_out = "failed"; }
        Unknown(_) => { set resp_out = "unknown"; }
        Cancelled => { set resp_out = "cancelled"; }
      }
    }
    view {
      <button class="btn-p8-chunk-tamper" on:click={run_chunk("tamper")}>ChunkTamper</button>
      <button class="btn-p8-chunk-ok" on:click={run_chunk("ok")}>ChunkOk</button>
      <button class="btn-p8-resp-tamper" on:click={run_resp("tamper")}>RespTamper</button>
      <button class="btn-p8-resp-staging" on:click={run_resp("staging")}>RespStaging</button>
      <button class="btn-p8-resp-ok" on:click={run_resp("ok")}>RespOk</button>
      <span class="p8-chunk-out">{chunk_out}</span>
      <span class="p8-resp-out">{resp_out}</span>
    }
  }
}
"#;
    let p8_sq_start_json = serde_json::to_vec(&json!({
        "origin_id": 2,
        "origin": neutral_origin,
        "method": 0,
        "credentials": 0,
        "path_segments": ["api", "p8", "stream-query"],
        "query_pairs": [],
        "header_pairs": [],
        "has_body": false,
        "body_bytes": []
    }))
    .unwrap();
    let p8_good_body = "{\"out\":\"StreamQueryOK\"}\n";
    let p8_good_sha256 = sha256_hex(p8_good_body.as_bytes());
    let p8_chunk_only_wasm =
        build_synthetic_chunk_single_item_wasm(&p8_sq_start_json, br#"{"out":"StreamQueryOK"}"#);
    let p8_chunk_only_digest = sha256_hex(&p8_chunk_only_wasm);
    let p8_resp_only_wasm = build_synthetic_cap_wasm_opts(
        &p8_sq_start_json,
        Some((2, br#"{"out":"StreamRespOK"}"#)),
        None,
    );
    let p8_resp_only_digest = sha256_hex(&p8_resp_only_wasm);
    let p8_sq_plan_json = json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "p8-sq-api",
        "destination": neutral_origin,
        "transport": {
            "origin": neutral_origin,
            "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"p8"},{"kind":"literal","value":"stream-query"}],
            "query": {},
            "method": "GET",
            "headers": {},
            "credential_headers": {},
            "credentials": "omit",
            "request_bytes": 256,
            "response_bytes": 256,
            "deadline_ms": 5000,
            "stream": {
                "abi": "pn_stream1",
                "chunk_bytes": 32,
                "chunks": 4,
                "staging_bytes": 64
            },
            "evaluator": {
                "schema_version": 1,
                "rules": [
                    {
                        "status": 200,
                        "body_sha256": p8_good_sha256,
                        "headers": {},
                        "verdict": "applied",
                        "completion": {"tag": "ok", "variant": null}
                    }
                ]
            }
        }
    });
    let checked_p8_sq_plan = neutral_plans::parse(&p8_sq_plan_json.to_string()).unwrap();
    let p8_sq_plan_digest = checked_p8_sq_plan.digest().to_owned();
    let p8_sq_grants = make_grants(&p8_sq_plan_digest);
    let p8_sq_contract: NeutralContract = serde_json::from_value(json!({
        "schema_version": 1,
        "abi": "pn2",
        "codec": "pn_value1",
        "schemas": { "R": {"kind":"record","fields":{"out":{"kind":"text"}}} },
        "operations": {
            "q_chunk": { "kind": "query", "input": {"kind":"text"}, "output": {"kind":"named","name":"R"}, "ports": neutral_ports, "limits": NeutralLimits::default(), "errors": "host_failure1", "retry": "no_automatic_retry" },
            "q_resp": { "kind": "query", "input": {"kind":"text"}, "output": {"kind":"named","name":"R"}, "ports": neutral_ports, "limits": NeutralLimits::default(), "errors": "host_failure1", "retry": "no_automatic_retry" }
        }
    }))
    .unwrap();
    let checked_p8_sq_contract = neutral_contract::validate(p8_sq_contract.clone()).unwrap();
    let p8_sq_contract_digest = checked_p8_sq_contract.digest();
    let p8_chunk_manifest: NeutralManifest = serde_json::from_value(json!({
        "schema_version": 1,
        "id": "p8.chunk_only_cap",
        "abi": "pn2",
        "codec": "pn_value1",
        "delivery": Delivery::Runtime,
        "trust": Trust::ConfinedWasm,
        "instance_scope": "invocation",
        "implementation_digest": &p8_chunk_only_digest,
        "source_digest": &p8_chunk_only_digest,
        "allowed_imports": [],
        "configuration": { "contract_digest": &p8_sq_contract_digest, "schema": {"kind":"bool"}, "custody": "browser", "value": {"tag":"bool","value":false} },
        "exports": { "q_chunk": { "contract_digest": &p8_sq_contract_digest, "operation": "q_chunk", "ports": p8_sq_grants } }
    }))
    .unwrap();
    let p8_resp_manifest: NeutralManifest = serde_json::from_value(json!({
        "schema_version": 1,
        "id": "p8.resp_only_cap",
        "abi": "pn2",
        "codec": "pn_value1",
        "delivery": Delivery::Runtime,
        "trust": Trust::ConfinedWasm,
        "instance_scope": "invocation",
        "implementation_digest": &p8_resp_only_digest,
        "source_digest": &p8_resp_only_digest,
        "allowed_imports": [],
        "configuration": { "contract_digest": &p8_sq_contract_digest, "schema": {"kind":"bool"}, "custody": "browser", "value": {"tag":"bool","value":false} },
        "exports": { "q_resp": { "contract_digest": &p8_sq_contract_digest, "operation": "q_resp", "ports": p8_sq_grants } }
    }))
    .unwrap();
    let checked_p8_chunk_binding = neutral_binding::validate(
        p8_chunk_manifest.clone(),
        &BTreeMap::from([(
            p8_sq_contract_digest.clone(),
            checked_p8_sq_contract.clone(),
        )]),
    )
    .unwrap();
    let checked_p8_resp_binding = neutral_binding::validate(
        p8_resp_manifest.clone(),
        &BTreeMap::from([(p8_sq_contract_digest.clone(), checked_p8_sq_contract)]),
    )
    .unwrap();
    let p8_sq_inputs = NeutralInputs::validate(NeutralPackage {
        schema_version: 1,
        contracts: BTreeMap::from([(p8_sq_contract_digest.clone(), p8_sq_contract)]),
        bindings: BTreeMap::from([
            ("p8.chunk_only_cap".into(), p8_chunk_manifest),
            ("p8.resp_only_cap".into(), p8_resp_manifest),
        ]),
    })
    .unwrap();
    let p8_sq_approval: boundary::Policy = serde_json::from_value(json!({
        "schema_version": 2,
        "bindings": {
            "p8.chunk_only_cap": {
                "digest": checked_p8_chunk_binding.digest(),
                "delivery": Delivery::Runtime,
                "trust": Trust::ConfinedWasm,
                "exports": { "q_chunk": { "contract_digest": &p8_sq_contract_digest, "operation": "q_chunk", "kind": "query", "limits": NeutralLimits::default(), "ports": p8_sq_grants } }
            },
            "p8.resp_only_cap": {
                "digest": checked_p8_resp_binding.digest(),
                "delivery": Delivery::Runtime,
                "trust": Trust::ConfinedWasm,
                "exports": { "q_resp": { "contract_digest": &p8_sq_contract_digest, "operation": "q_resp", "kind": "query", "limits": NeutralLimits::default(), "ports": p8_sq_grants } }
            }
        },
        "actors": {
            "main": {
                "q_chunk": { "binding": "p8.chunk_only_cap", "export": "q_chunk" },
                "q_resp": { "binding": "p8.resp_only_cap", "export": "q_resp" }
            }
        }
    }))
    .unwrap();
    let p8_sq_pol = WodgetPolicy::from_value(json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "records": { "R": { "out": "text" } },
        "actors": { "main": { "reads": [], "uses": ["q_chunk", "q_resp"] } },
        "operations": {
            "q_chunk": { "kind": "query", "input": "text", "output": { "record": "R" }, "binding": "q_chunk" },
            "q_resp": { "kind": "query", "input": "text", "output": { "record": "R" }, "binding": "q_resp" }
        },
        "providers": {
            "q_chunk": { "transport": "neutral", "configuration": { "binding": "p8.chunk_only_cap", "export": "q_chunk" } },
            "q_resp": { "transport": "neutral", "configuration": { "binding": "p8.resp_only_cap", "export": "q_resp" } }
        }
    }))
    .unwrap();
    let mut p8_stream_query_bundle = compile_wasm_neutral(
        p8_stream_query_src,
        &p8_sq_pol,
        Profile::Legacy,
        &p8_sq_inputs,
        &p8_sq_approval,
        &WasmEmitOptions {
            embed: true,
            runtime_dir: Some(runtime_stage.clone()),
            runtime_catalog: catalog.clone(),
            neutral_plans: BTreeMap::from([(p8_sq_plan_digest, checked_p8_sq_plan)]),
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile pass8 p8_stream_query_bundle");
    assert_eq!(p8_stream_query_bundle.manifest.routes[0].kind, "query");
    assert_eq!(p8_stream_query_bundle.manifest.routes[1].kind, "query");

    // Pass 8 #2: Neutral rev-2 uncapped dynamic path parameter capped at 4096B (accepts 4096B, denies 4097B)
    let p8_path_cap_src = r#"
app "Pass8 Neutral Path Cap App" {
  layout main;
  record R { out: text; }
  capability slug_ok query(text) -> R;
  capability slug_over query(text) -> R;
  actor main {
    uses slug_ok, slug_over;
    state ok_out: text = "idle";
    state over_out: text = "idle";
    action run_ok() {
      set ok_out = "pending";
      await settled r = slug_ok("go");
      match (r) {
        Returned(v) => { set ok_out = "ok:" + v.out; }
        Failed(_) => { set ok_out = "failed"; }
        Unknown(_) => { set ok_out = "unknown"; }
        Cancelled => { set ok_out = "cancelled"; }
      }
    }
    action run_over() {
      set over_out = "pending";
      await settled r = slug_over("go");
      match (r) {
        Returned(v) => { set over_out = "ok:" + v.out; }
        Failed(_) => { set over_out = "failed"; }
        Unknown(_) => { set over_out = "unknown"; }
        Cancelled => { set over_out = "cancelled"; }
      }
    }
    view {
      <button class="btn-p8-slug-4096" on:click={run_ok()}>Slug4096</button>
      <button class="btn-p8-slug-4097" on:click={run_over()}>Slug4097</button>
      <span class="p8-slug-4096-out">{ok_out}</span>
      <span class="p8-slug-4097-out">{over_out}</span>
    }
  }
}
"#;
    let p8_slug_4096_start = serde_json::to_vec(&json!({
        "origin_id": 2,
        "origin": neutral_origin,
        "method": 0,
        "credentials": 0,
        "path_segments": ["api", "p8", "slug", "a".repeat(4096)],
        "query_pairs": [],
        "header_pairs": [],
        "has_body": false,
        "body_bytes": []
    }))
    .unwrap();
    let p8_slug_4097_start = serde_json::to_vec(&json!({
        "origin_id": 2,
        "origin": neutral_origin,
        "method": 0,
        "credentials": 0,
        "path_segments": ["api", "p8", "slug", "a".repeat(4097)],
        "query_pairs": [],
        "header_pairs": [],
        "has_body": false,
        "body_bytes": []
    }))
    .unwrap();
    let p8_slug_4096_wasm = build_synthetic_cap_wasm_opts(
        &p8_slug_4096_start,
        Some((2, br#"{"out":"Slug4096OK"}"#)),
        None,
    );
    let p8_slug_4096_digest = sha256_hex(&p8_slug_4096_wasm);
    let p8_slug_4097_wasm = build_synthetic_cap_wasm_opts(
        &p8_slug_4097_start,
        Some((2, br#"{"out":"SHOULD_BE_DENIED"}"#)),
        None,
    );
    let p8_slug_4097_digest = sha256_hex(&p8_slug_4097_wasm);
    let p8_path_plan_json = json!({
        "schema_version": 2,
        "family": "transport",
        "audience": "p8-path-api",
        "destination": neutral_origin,
        "transport": {
            "origin": neutral_origin,
            "path": [
                {"kind":"literal","value":"api"},
                {"kind":"literal","value":"p8"},
                {"kind":"literal","value":"slug"},
                {"kind":"parameter","name":"slug"}
            ],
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
                    {"status":200,"body_sha256":null,"headers":{},"verdict":"applied","completion":{"tag":"ok","variant":null}}
                ]
            }
        }
    });
    let checked_p8_path_plan = neutral_plans::parse(&p8_path_plan_json.to_string()).unwrap();
    let p8_path_plan_digest = checked_p8_path_plan.digest().to_owned();
    let p8_path_grants = make_grants(&p8_path_plan_digest);
    let p8_v2_limits = NeutralLimits {
        bytes: 0,
        nodes: 0,
        depth: 8,
        items: 0,
    };
    let p8_path_contract: NeutralContract = serde_json::from_value(json!({
        "schema_version": 2,
        "abi": "pn2",
        "codec": "pn_value1",
        "schemas": { "R": {"kind":"record","fields":{"out":{"kind":"text"}}} },
        "operations": {
            "slug_ok": { "kind": "query", "input": {"kind":"text"}, "output": {"kind":"named","name":"R"}, "ports": neutral_ports, "limits": p8_v2_limits, "errors": "host_failure1", "retry": "no_automatic_retry" },
            "slug_over": { "kind": "query", "input": {"kind":"text"}, "output": {"kind":"named","name":"R"}, "ports": neutral_ports, "limits": p8_v2_limits, "errors": "host_failure1", "retry": "no_automatic_retry" }
        }
    }))
    .unwrap();
    let checked_p8_path_contract = neutral_contract::validate(p8_path_contract.clone()).unwrap();
    let p8_path_contract_digest = checked_p8_path_contract.digest();
    let p8_ok_manifest: NeutralManifest = serde_json::from_value(json!({
        "schema_version": 1,
        "id": "p8.slug_4096_cap",
        "abi": "pn2",
        "codec": "pn_value1",
        "delivery": Delivery::Runtime,
        "trust": Trust::ConfinedWasm,
        "instance_scope": "invocation",
        "implementation_digest": &p8_slug_4096_digest,
        "source_digest": &p8_slug_4096_digest,
        "allowed_imports": [],
        "configuration": { "contract_digest": &p8_path_contract_digest, "schema": {"kind":"bool"}, "custody": "browser", "value": {"tag":"bool","value":false} },
        "exports": { "slug_ok": { "contract_digest": &p8_path_contract_digest, "operation": "slug_ok", "ports": p8_path_grants } }
    }))
    .unwrap();
    let p8_over_manifest: NeutralManifest = serde_json::from_value(json!({
        "schema_version": 1,
        "id": "p8.slug_4097_cap",
        "abi": "pn2",
        "codec": "pn_value1",
        "delivery": Delivery::Runtime,
        "trust": Trust::ConfinedWasm,
        "instance_scope": "invocation",
        "implementation_digest": &p8_slug_4097_digest,
        "source_digest": &p8_slug_4097_digest,
        "allowed_imports": [],
        "configuration": { "contract_digest": &p8_path_contract_digest, "schema": {"kind":"bool"}, "custody": "browser", "value": {"tag":"bool","value":false} },
        "exports": { "slug_over": { "contract_digest": &p8_path_contract_digest, "operation": "slug_over", "ports": p8_path_grants } }
    }))
    .unwrap();
    let checked_p8_ok_binding = neutral_binding::validate(
        p8_ok_manifest.clone(),
        &BTreeMap::from([(
            p8_path_contract_digest.clone(),
            checked_p8_path_contract.clone(),
        )]),
    )
    .unwrap();
    let checked_p8_over_binding = neutral_binding::validate(
        p8_over_manifest.clone(),
        &BTreeMap::from([(p8_path_contract_digest.clone(), checked_p8_path_contract)]),
    )
    .unwrap();
    let p8_path_inputs = NeutralInputs::validate(NeutralPackage {
        schema_version: 1,
        contracts: BTreeMap::from([(p8_path_contract_digest.clone(), p8_path_contract)]),
        bindings: BTreeMap::from([
            ("p8.slug_4096_cap".into(), p8_ok_manifest),
            ("p8.slug_4097_cap".into(), p8_over_manifest),
        ]),
    })
    .unwrap();
    let p8_path_approval: boundary::Policy = serde_json::from_value(json!({
        "schema_version": 2,
        "bindings": {
            "p8.slug_4096_cap": {
                "digest": checked_p8_ok_binding.digest(),
                "delivery": Delivery::Runtime,
                "trust": Trust::ConfinedWasm,
                "exports": { "slug_ok": { "contract_digest": &p8_path_contract_digest, "operation": "slug_ok", "kind": "query", "limits": p8_v2_limits, "ports": p8_path_grants } }
            },
            "p8.slug_4097_cap": {
                "digest": checked_p8_over_binding.digest(),
                "delivery": Delivery::Runtime,
                "trust": Trust::ConfinedWasm,
                "exports": { "slug_over": { "contract_digest": &p8_path_contract_digest, "operation": "slug_over", "kind": "query", "limits": p8_v2_limits, "ports": p8_path_grants } }
            }
        },
        "actors": {
            "main": {
                "slug_ok": { "binding": "p8.slug_4096_cap", "export": "slug_ok" },
                "slug_over": { "binding": "p8.slug_4097_cap", "export": "slug_over" }
            }
        }
    }))
    .unwrap();
    let p8_path_pol = WodgetPolicy::from_value(json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "records": { "R": { "out": "text" } },
        "actors": { "main": { "reads": [], "uses": ["slug_ok", "slug_over"] } },
        "operations": {
            "slug_ok": { "kind": "query", "input": "text", "output": { "record": "R" }, "binding": "slug_ok" },
            "slug_over": { "kind": "query", "input": "text", "output": { "record": "R" }, "binding": "slug_over" }
        },
        "providers": {
            "slug_ok": { "transport": "neutral", "configuration": { "binding": "p8.slug_4096_cap", "export": "slug_ok" } },
            "slug_over": { "transport": "neutral", "configuration": { "binding": "p8.slug_4097_cap", "export": "slug_over" } }
        }
    }))
    .unwrap();
    let mut p8_path_cap_bundle = compile_wasm_neutral(
        p8_path_cap_src,
        &p8_path_pol,
        Profile::Legacy,
        &p8_path_inputs,
        &p8_path_approval,
        &WasmEmitOptions {
            embed: true,
            runtime_dir: Some(runtime_stage.clone()),
            runtime_catalog: catalog.clone(),
            neutral_plans: BTreeMap::from([(p8_path_plan_digest, checked_p8_path_plan)]),
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile pass8 p8_path_cap_bundle");
    assert_eq!(
        p8_path_cap_bundle.manifest.routes[0].plan.fields[3].max_bytes,
        4096
    );
    assert_eq!(
        p8_path_cap_bundle.manifest.routes[1].plan.fields[3].max_bytes,
        4096
    );

    // ------------------------------------------------------------------------
    // Bundle D (Finding #9 + Pass 3 #8): Real `wodget serve` standalone WASM
    // bundle WITH approved third-party origin in manifest.origins + HTTP CSP!
    // ------------------------------------------------------------------------
    let standalone_dir = unique_temp_dir("rem-serve");
    let standalone_src = r#"
app "Served Standalone WASM" {
  layout main;
  record Note { id: text; body: text; }
  capability list_notes query(text) -> list<Note>;
  actor notes {
    uses list_notes;
    state count: number = 0;
    state fetched: text = "idle";
    action inc() { set count = count + 1; }
    action load_third_party() {
      await settled r = list_notes("");
      match (r) {
        Returned(rows) => {
          set fetched = value_or(item_at(rows, 0), Note { id: "", body: "none" }).body;
        }
        Failed(_) => { set fetched = "failed"; }
        Unknown(_) => { set fetched = "unknown"; }
        Cancelled => { set fetched = "cancelled"; }
      }
    }
    view {
      <section>
        <h1>Standalone WASM Served</h1>
        <button class="inc-btn" on:click={inc()}>Count: {count}</button>
        <button class="btn-serve-fetch" on:click={load_third_party()}>Fetch Approved Origin</button>
        <span class="serve-fetched">{fetched}</span>
      </section>
    }
  }
}
"#;
    let standalone_pol = WodgetPolicy::from_value(json!({
        "schema_version": 3,
        "data": {},
        "capabilities": {},
        "records": { "Note": { "id": "text", "body": "text" } },
        "actors": { "notes": { "reads": [], "uses": ["list_notes"] } },
        "operations": {
            "list_notes": {
                "kind": "query",
                "input": "text",
                "output": { "list": { "record": "Note" } },
                "binding": "list_notes"
            }
        },
        "providers": {
            "list_notes": {
                "transport": "neutral",
                "configuration": { "binding": "notes.wasm_cap", "export": "list_notes" }
            }
        }
    }))
    .unwrap();
    let mut standalone_bundle = compile_wasm_neutral(
        standalone_src,
        &standalone_pol,
        Profile::Legacy,
        &neutral_inputs,
        &neutral_approval,
        &WasmEmitOptions {
            embed: false,
            runtime_dir: Some(runtime_stage.clone()),
            runtime_catalog: catalog.clone(),
            neutral_plans: BTreeMap::from([(neutral_plan_digest, checked_neutral_plan)]),
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile standalone served neutral bundle");
    assert!(
        standalone_bundle
            .manifest
            .origins
            .contains_key(&neutral_origin),
        "standalone served bundle must record approved third-party origin"
    );
    attach_browser_runtime(&mut standalone_bundle, &runtime_stage);
    standalone_bundle.write_to(&standalone_dir).unwrap();
    fs::write(
        standalone_dir.join("gateway_capability_wasm.wasm"),
        &cap_wasm,
    )
    .unwrap();
    fs::write(standalone_dir.join("secret.txt"), "must-not-be-served").unwrap();

    let serve_dir_bg = standalone_dir.clone();
    thread::spawn(move || {
        let _ = wodget::server::serve_listener(serve_dir_bg, serve_listener);
    });

    // ------------------------------------------------------------------------
    // Bundle E (Pass 3 #3): Actor-scoped document link isolation!
    // `actor_a` has NO `external_open` grant; `actor_b` has `open_beta` for
    // `beta.example.test`. Both render the SAME document record containing a link to
    // `https://beta.example.test/secret`. Only `actor_b` may render/open it!
    // ------------------------------------------------------------------------
    let doc_iso_source = r#"
app "Actor Scoped Doc Links" {
  layout main;
  record Empty {}
  record SharedDoc { id: text; label: text; href: text; }
  capability fetch_doc query(Empty) -> list<SharedDoc>;
  capability open_beta mutation(text) -> Empty;

  actor actor_a {
    uses fetch_doc;
    resource doc: list<SharedDoc> = fetch_doc(Empty {});
    view {
      <section class="doc-actor-a">
        {#each value_or(doc.data, []) as item key item.id}
          <div class="reader-a"><p><span>{item.label}</span></p></div>
        {/each}
      </section>
    }
  }

  actor actor_b {
    uses fetch_doc, open_beta;
    resource doc: list<SharedDoc> = fetch_doc(Empty {});
    view {
      <section class="doc-actor-b">
        {#each value_or(doc.data, []) as item key item.id}
          <div class="reader-b"><p><a external:open_beta={item.href}>{item.label}</a></p></div>
        {/each}
      </section>
    }
  }
}
"#;
    let doc_iso_policy = WodgetPolicy::from_json(
        r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "records": {
    "Empty": {},
    "SharedDoc": { "id": "text", "label": "text", "href": "text" }
  },
  "providers": {
    "fetch_doc": { "transport": "json", "path": "/api/rem/shared-doc" },
    "open_beta": { "transport": "host", "adapter": "external_open", "configuration": { "hosts": ["beta.example.test"] } }
  },
  "operations": {
    "fetch_doc": { "kind": "query", "input": { "record": "Empty" }, "output": { "list": { "record": "SharedDoc" } }, "binding": "fetch_doc" },
    "open_beta": { "kind": "mutation", "input": "text", "output": { "record": "Empty" }, "binding": "open_beta" }
  },
  "actors": {
    "actor_a": { "reads": [], "uses": ["fetch_doc"] },
    "actor_b": { "reads": [], "uses": ["fetch_doc", "open_beta"] }
  }
}"#,
    )
    .expect("parse doc_iso policy");
    let mut doc_iso_bundle = compile_wasm_embed(doc_iso_source, &doc_iso_policy, Profile::Uix1)
        .expect("compile actor-scoped doc links bundle");
    for bundle in [
        &mut p4_bundle,
        &mut multi_bundle,
        &mut wire_q_bundle,
        &mut p6_wire_bundle,
        &mut doc_iso_bundle,
        &mut p7_wire_long_bundle,
        &mut neutral_bundle,
        &mut stream_p4_bundle,
        &mut p5_budget_bundle,
        &mut p5_stream_bundle,
        &mut p5_early_eof_bundle,
        &mut p5_strict_err_bundle,
        &mut p6_stream_bundle,
        &mut p6_v2_bundle,
        &mut p7_wasm_stream_bundle,
        &mut p7_js_stream_bundle,
        &mut p8_stream_query_bundle,
        &mut p8_path_cap_bundle,
    ] {
        attach_browser_runtime(bundle, &runtime_stage);
    }

    // ------------------------------------------------------------------------
    // Dynamic loopback server for Findings #1..#8 and #10!
    // ------------------------------------------------------------------------
    struct RemServer {
        static_files: BTreeMap<String, (&'static str, Vec<u8>)>,
        company_name: Mutex<String>,
        get_records: Mutex<Vec<(String, usize, bool)>>, // (path, body_len, had_content_type)
        patch_records: Mutex<Vec<(String, String)>>,    // (path, raw_body)
        patch_mode: AtomicUsize,                        // 0=200 Saved, 1=500 Unknown
        create_mode: AtomicUsize,                       // 0=403 Refused, 1=500 Unknown
        doc_call_count: AtomicUsize,                    // 1=malformed, 2=wrong-shape, >=3=valid
        write_hits: AtomicUsize,
        write_mode: AtomicUsize, // 0=200 ok, 1=200 malformed JSON, 2=200 wrong-schema JSON
        commit_v2_mode: AtomicUsize, // 0=200 exact 64-bit int, 1=200 duplicate JSON keys
        commit_v2_hits: AtomicUsize,
        search_valid_hits: AtomicUsize,
        search_spoof_hits: AtomicUsize,
        redirect_target_hits: AtomicUsize,
        slow_hits: AtomicUsize,
        release_slow: AtomicBool,
        app_notes_hits: AtomicUsize,
        unauthorized_hits: AtomicUsize,
    }

    let host_html = format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; connect-src 'self' {neutral_origin}; base-uri 'none'; form-action 'none'; object-src 'none'">
<title>WASM Remediation Live Browser Suite</title>
</head>
<body>
<div id="p4-root"></div>
<div id="multi-root"></div>
<div id="neutral-root"></div>
<div id="doc-iso-root"></div>
<script type="module" src="/host/remediation.mjs"></script>
</body>
</html>
"#
    );

    let host_mjs = format!(
        r#"
import {{ mount as mountP4 }} from '/p4/dom-shell.mjs';
import {{ mount as mountMulti }} from '/multi/dom-shell.mjs';
import {{ mount as mountNeutral, verifyWasmCapability }} from '/nested/sub/app/dom-shell.mjs';
import {{ mount as mountDocIso }} from '/doc-iso/dom-shell.mjs';
import {{ mount as mountWireQ }} from '/wire-q/dom-shell.mjs';
import {{ mount as mountStreamP4 }} from '/stream-p4/dom-shell.mjs';
import {{ mount as mountP5Budget }} from '/p5-budget/dom-shell.mjs';
import {{ mount as mountP5Stream }} from '/p5-stream/dom-shell.mjs';
import {{ mount as mountP5EarlyEof }} from '/p5-early-eof/dom-shell.mjs';
import {{ mount as mountP5StrictErr }} from '/p5-strict-err/dom-shell.mjs';
import {{ mount as mountP6Stream }} from '/p6-stream/dom-shell.mjs';
import {{ mount as mountP6Js }} from '/p6-js/dom-shell.mjs';
import {{ mount as mountP6Wire }} from '/p6-wire/dom-shell.mjs';
import {{ mount as mountP6V2 }} from '/p6-v2/dom-shell.mjs';
import {{ mount as mountP7WasmStream }} from '/p7-wasm-stream/dom-shell.mjs';
import {{ mount as mountP7JsStream }} from '/p7-js-stream/dom-shell.mjs';
import {{ mount as mountP7WireLong }} from '/p7-wire-long/dom-shell.mjs';
import {{ mount as mountP8StreamQuery }} from '/p8-stream-query/dom-shell.mjs';
import {{ mount as mountP8PathCap }} from '/p8-path-cap/dom-shell.mjs';

const p4Handle = await mountP4(document.getElementById('p4-root'), {{
  config: '/p4/manifest.json',
  actorWasm: '/runtime/actor_wasm_runtime.wasm',
  brokerWasm: '/runtime/fetch_broker_wasm.wasm',
}});

let headerSpoofError = '';
let schemeRelError = '';
let querySpoofError = '';
const multiHandle = await mountMulti(document.getElementById('multi-root'), {{
  config: '/multi/manifest.json',
  actorWasm: '/runtime/actor_wasm_runtime.wasm',
  brokerWasm: '/runtime/fetch_broker_wasm.wasm',
}});

const docIsoOpened = [];
const docIsoHandle = await mountDocIso(document.getElementById('doc-iso-root'), {{
  config: '/doc-iso/manifest.json',
  actorWasm: '/runtime/actor_wasm_runtime.wasm',
  brokerWasm: '/runtime/fetch_broker_wasm.wasm',
  externalOpen: (href) => {{ docIsoOpened.push(href); }},
}});

// Mount Transport::Neutral bundle from `/nested/sub/app/` targeting ONLY the
// distinct approved API server (`{neutral_origin}`, origin_id={neutral_origin_id})!
const neutralPlan = {{
  version: 1,
  ops: [
    {{
      op_id: 0,
      kind: 'http',
      origin_id: {neutral_origin_id},
      method: 'GET',
      credentials: 0,
      path_template: '/api/rem/notes',
      fixed_headers: [],
      body_mode: 'none',
      max_body_bytes: 0,
      max_response_bytes: 128,
    }},
    {{
      op_id: 1,
      kind: 'http',
      origin_id: {neutral_origin_id},
      method: 'GET',
      credentials: 0,
      path_template: '/api/rem/notes/search',
      query_params: [{{ name: 'q', arg_field: 'q', required: false, max_bytes: 64 }}],
      fixed_headers: [],
      body_mode: 'none',
      max_body_bytes: 0,
      max_response_bytes: 512,
    }},
    {{
      op_id: 2,
      kind: 'http',
      origin_id: {neutral_origin_id},
      method: 'POST',
      credentials: 0,
      path_template: '/api/rem/notes/mutate',
      fixed_headers: [['content-type', 'application/json']],
      body_mode: 'json_arg',
      max_body_bytes: 256,
      max_response_bytes: 256,
    }},
  ],
}};

const neutralHandle = await mountNeutral(document.getElementById('neutral-root'), {{
  config: '/nested/sub/app/manifest.json',
  capabilities: {{
    'notes.wasm_cap': {{
      kind: 'wasm',
      url: './gateway_capability_wasm.wasm',
      plan: neutralPlan,
      opIds: {{ list_notes: 0, search_notes: 1, mutate_note: 2 }},
    }},
  }},
}});

async function runHeaderSpoofAndPinChecks() {{
  // Finding #1 & Pass 2 #4/#5: JS cap attempting spoofed header name, scheme-relative
  // //evil.com/path, AND spoofed query parameter name (?evil=alpha) must all be Denied!
  const s1 = document.createElement('div');
  s1.hidden = true;
  document.body.appendChild(s1);
  const spoofHandle = await mountMulti(s1, {{
    config: '/multi/manifest.json',
    actorWasm: '/runtime/actor_wasm_runtime.wasm',
    brokerWasm: '/runtime/fetch_broker_wasm.wasm',
    capabilities: {{
      docs_read: {{
        kind: 'js',
        create(ctx) {{
          return {{
            async invoke() {{
              try {{
                await ctx.transport.fetch('/api/rem/doc', {{
                  method: 'POST',
                  headers: {{ 'x-evil': 'application/json' }},
                  body: '{{}}',
                }});
              }} catch (e) {{
                headerSpoofError = String(e && e.message || e);
              }}
              try {{
                await ctx.transport.fetch('//evil.com/api/rem/doc', {{
                  method: 'POST',
                  headers: {{ 'content-type': 'application/json' }},
                  body: '{{}}',
                }});
              }} catch (e) {{
                schemeRelError = String(e && e.message || e);
              }}
              return {{ id: 'd1', title: 'fallback', seq: 1 }};
            }},
          }};
        }},
      }},
      search_api: {{
        kind: 'js',
        create(ctx) {{
          return {{
            async invoke() {{
              try {{
                await ctx.transport.fetch('/api/rem/search?evil=alpha', {{
                  method: 'GET',
                }});
              }} catch (e) {{
                querySpoofError = String(e && e.message || e);
              }}
              return {{ found: 'fallback' }};
            }},
          }};
        }},
      }},
    }},
  }});
  await new Promise((r) => setTimeout(r, 80));
  spoofHandle.unmount();
  s1.remove();

  // Pass 2 #3: Omitting `notes.wasm_cap` for confined_wasm MUST fail closed (NEVER fall back to direct fetch)!
  const s0 = document.createElement('div');
  s0.hidden = true;
  document.body.appendChild(s0);
  const missingCapHandle = await mountNeutral(s0, {{
    config: '/nested/sub/app/manifest.json',
  }});
  await new Promise((r) => setTimeout(r, 80));
  const missingCapStats = missingCapHandle.getStats();
  missingCapHandle.unmount();
  s0.remove();

  // Pass 2 #3b: Supplying wrong-kind (`kind: 'js'`) for confined_wasm MUST fail closed (no direct fetch / no JS execution)!
  const sWrong = document.createElement('div');
  sWrong.hidden = true;
  document.body.appendChild(sWrong);
  const wrongKindHandle = await mountNeutral(sWrong, {{
    config: '/nested/sub/app/manifest.json',
    capabilities: {{
      'notes.wasm_cap': {{
        kind: 'js',
        create() {{
          return {{
            async invoke() {{
              return [{{ id: 'spoof', body: 'WRONG_KIND_RAN' }}];
            }},
          }};
        }},
      }},
    }},
  }});
  await new Promise((r) => setTimeout(r, 80));
  const wrongKindStats = wrongKindHandle.getStats();
  const wrongKindText = sWrong.textContent || '';
  wrongKindHandle.unmount();
  sWrong.remove();

  // Finding #5 Neg A: tampered bytes + lying JS `expectedDigest` must STILL be rejected by manifest pin!
  const rawCapResp = await fetch('/nested/sub/app/gateway_capability_wasm.wasm');
  const rawCapBytes = new Uint8Array(await rawCapResp.arrayBuffer());
  const tampered = new Uint8Array(rawCapBytes);
  tampered[tampered.length - 1] ^= 0xff;
  const fakeDigestBuf = await crypto.subtle.digest('SHA-256', tampered);
  const fakeDigest = Array.from(new Uint8Array(fakeDigestBuf)).map((b) => b.toString(16).padStart(2, '0')).join('');

  const s2 = document.createElement('div');
  s2.hidden = true;
  document.body.appendChild(s2);
  const tamperHandle = await mountNeutral(s2, {{
    config: '/nested/sub/app/manifest.json',
    capabilities: {{
      'notes.wasm_cap': {{
        kind: 'wasm',
        bytes: tampered,
        expectedDigest: fakeDigest,
        plan: neutralPlan,
        opId: 0,
      }},
    }},
  }});
  await new Promise((r) => setTimeout(r, 80));
  const tamperStats = tamperHandle.getStats();
  tamperHandle.unmount();
  s2.remove();

  // Finding #5 Neg B: JS `allowedImports` widening manifest pin (`env.fetch`) must be rejected!
  const s3 = document.createElement('div');
  s3.hidden = true;
  document.body.appendChild(s3);
  const widenHandle = await mountNeutral(s3, {{
    config: '/nested/sub/app/manifest.json',
    capabilities: {{
      'notes.wasm_cap': {{
        kind: 'wasm',
        bytes: rawCapBytes,
        allowedImports: ['wasi_snapshot_preview1.fd_write', 'env.fetch'],
        plan: neutralPlan,
        opId: 0,
      }},
    }},
  }});
  await new Promise((r) => setTimeout(r, 80));
  const widenStats = widenHandle.getStats();
  widenHandle.unmount();
  s3.remove();

  // Pass 3 #4: Tampered manifest declaring `trust: 'confined_adapter'` MUST fail closed
  // in dom-shell.mjs without invoking `create(ctx)`!
  const neutralManifestOrig = await (await fetch('/nested/sub/app/manifest.json')).json();
  const confinedAdapterManifest = JSON.parse(JSON.stringify(neutralManifestOrig));
  for (const cap of (confinedAdapterManifest.capabilities && confinedAdapterManifest.capabilities.approved) || []) {{
    cap.trust = 'confined_adapter';
  }}
  let confinedAdapterCreateCalls = 0;
  const sCa = document.createElement('div');
  sCa.hidden = true;
  document.body.appendChild(sCa);
  const caHandle = await mountNeutral(sCa, {{
    config: confinedAdapterManifest,
    assetBase: new URL('/nested/sub/app/', location.href).href,
    capabilities: {{
      'notes.wasm_cap': {{
        kind: 'js',
        create() {{
          confinedAdapterCreateCalls += 1;
          return {{ async invoke() {{ return [{{ id: 'bad', body: 'CONFINED_ADAPTER_RAN' }}]; }} }};
        }},
      }},
    }},
  }});
  await new Promise((r) => setTimeout(r, 80));
  const caStats = caHandle.getStats();
  caHandle.unmount();
  sCa.remove();

  // Pass 3 #7: `verifyWasmCapability` takes a private byte snapshot BEFORE async SHA-256
  // so mutating `spec.bytes` synchronously while `sha256` is in flight cannot alter compiled bytes!
  const validDigestBuf = await crypto.subtle.digest('SHA-256', rawCapBytes);
  const validDigest = Array.from(new Uint8Array(validDigestBuf)).map((b) => b.toString(16).padStart(2, '0')).join('');
  const mutableBytes = new Uint8Array(rawCapBytes);
  const verifyPromise = verifyWasmCapability({{
    kind: 'wasm',
    bytes: mutableBytes,
    expectedDigest: validDigest,
    allowedImports: [
      'wasi_snapshot_preview1.environ_get',
      'wasi_snapshot_preview1.environ_sizes_get',
      'wasi_snapshot_preview1.fd_write',
      'wasi_snapshot_preview1.proc_exit',
      'wasi_snapshot_preview1.fd_close',
      'wasi_snapshot_preview1.fd_seek',
    ],
  }});
  // Synchronously zero the caller-owned buffer while crypto.subtle.digest is in flight!
  mutableBytes.fill(0);
  let snapshotVerifyAbi = -1;
  try {{
    const verified = await verifyPromise;
    const stubWasi = {{
      wasi_snapshot_preview1: {{
        environ_get: () => 0,
        environ_sizes_get: () => 0,
        fd_write: () => 0,
        proc_exit: () => {{}},
        fd_close: () => 0,
        fd_seek: () => 0,
      }},
    }};
    const inst = await WebAssembly.instantiate(verified.mod, stubWasi);
    snapshotVerifyAbi = inst.exports.cap_abi_version() >>> 0;
  }} catch {{
    snapshotVerifyAbi = -2;
  }}

  return {{
    headerSpoofDenied: headerSpoofError.includes('WASM_BROKER_DENIED'),
    headerSpoofError,
    schemeRelDenied: schemeRelError.includes('WASM_BROKER_DENIED'),
    schemeRelError,
    querySpoofDenied: querySpoofError.includes('WASM_BROKER_DENIED'),
    querySpoofError,
    missingConfinedWasmDenied: missingCapStats.blockedAttacks >= 1 && missingCapStats.directBrokerCalls === 0,
    wrongKindConfinedWasmDenied: wrongKindStats.blockedAttacks >= 1 && wrongKindStats.directBrokerCalls === 0 && wrongKindStats.jsCapCalls === 0 && !wrongKindText.includes('WRONG_KIND_RAN'),
    tamperDigestRejected: tamperStats.digestRejections >= 1,
    widenImportRejected: widenStats.importRejections >= 1,
    confinedAdapterDenied: confinedAdapterCreateCalls === 0 && caStats.blockedAttacks >= 1 && caStats.jsCapCalls === 0 && caStats.directBrokerCalls === 0,
    snapshotResistsToctou: snapshotVerifyAbi === 1,
  }};
}}

function runOver4100BrokerFrames() {{
  // Each testUnauthorizedFetch executes 3 broker frames (Call + Issue + Cancel).
  // 1400 * 3 = 4200 live broker frames on one mounted session (>4096 old cap)!
  let deniedCount = 0;
  for (let i = 0; i < 1400; i++) {{
    const r = multiHandle.testUnauthorizedFetch('/admin/secret');
    if (r && r.denied) deniedCount += 1;
  }}
  return {{ iterations: 1400, frames: 4200, deniedCount }};
}}

async function runPass4LiveChecks() {{
  const waitFor = async (pred, timeoutMs = 4000) => {{
    const t0 = Date.now();
    while (Date.now() - t0 < timeoutMs) {{
      if (pred()) return true;
      await new Promise((r) => setTimeout(r, 20));
    }}
    return false;
  }};

  // --- Pass 4 Item #1: Preload URL-backed WASM cap BEFORE actor_mount + 0 actor module fetches + CAP_NOT_PRELOADED ---
  let moduleFetchesBefore = 0;
  let moduleFetchesAfter = 0;
  let mountReturned = false;
  const countingFetch = async (url, init) => {{
    const u = String(url);
    if (u.includes('gateway_capability_wasm.wasm') || u.includes('unpreloaded.wasm')) {{
      if (mountReturned) moduleFetchesAfter += 1;
      else moduleFetchesBefore += 1;
    }}
    return fetch(url, init);
  }};
  const capObj = {{
    kind: 'wasm',
    url: './gateway_capability_wasm.wasm',
    plan: neutralPlan,
    opIds: {{ list_notes: 0, search_notes: 1, mutate_note: 2 }},
  }};
  const p4Host1 = document.createElement('div');
  p4Host1.hidden = true;
  document.body.appendChild(p4Host1);
  const p4CapHandle = await mountNeutral(p4Host1, {{
    config: '/nested/sub/app/manifest.json',
    transport: {{ fetch: countingFetch }},
    capabilities: {{ 'notes.wasm_cap': capObj }},
  }});
  mountReturned = true;
  const loadedWarm = await waitFor(() => p4Host1.querySelector('.neutral-note')?.textContent === 'Confined Neutral Subpath OK');
  const fetchesAfterFirstCall = moduleFetchesAfter;
  // Trigger a second warm-cache invocation -> must execute 0 module fetches!
  p4Host1.querySelector('.btn-neutral-refresh').click();
  await waitFor(() => p4CapHandle.getStats().wasmCapCalls >= 2);
  const fetchesAfterWarmReload = moduleFetchesAfter;
  // Mutate capSpec.url after mount -> must fail closed with CAP_NOT_PRELOADED and 0 fetches!
  capObj.url = './unpreloaded.wasm';
  p4Host1.querySelector('.btn-neutral-refresh').click();
  await waitFor(() => p4CapHandle.getStats().lastErrors.some((e) => String(e.message || '').includes('CAP_NOT_PRELOADED')));
  const p4CapStats = p4CapHandle.getStats();
  const fetchesAfterUnpreloaded = moduleFetchesAfter;
  p4CapHandle.unmount();
  p4Host1.remove();

  // Tampered URL-backed WASM cap during preload must NOT throw out of mount(), and must reject cleanly with 0 actor fetches!
  const rawCapBytes = new Uint8Array(await (await fetch('/nested/sub/app/gateway_capability_wasm.wasm')).arrayBuffer());
  const tamperedCapBytes = new Uint8Array(rawCapBytes);
  tamperedCapBytes[tamperedCapBytes.length - 1] ^= 0xff;
  let tamperedAfterMountFetches = 0;
  let tamperedMountDone = false;
  const p4Host1b = document.createElement('div');
  p4Host1b.hidden = true;
  document.body.appendChild(p4Host1b);
  const tamperedUrlHandle = await mountNeutral(p4Host1b, {{
    config: '/nested/sub/app/manifest.json',
    transport: {{
      fetch: async (url, init) => {{
        if (String(url).includes('gateway_capability_wasm.wasm')) {{
          if (tamperedMountDone) tamperedAfterMountFetches += 1;
          return new Response(tamperedCapBytes, {{ status: 200, headers: {{ 'content-type': 'application/wasm' }} }});
        }}
        return fetch(url, init);
      }},
    }},
    capabilities: {{
      'notes.wasm_cap': {{
        kind: 'wasm',
        url: './gateway_capability_wasm.wasm',
        plan: neutralPlan,
        opIds: {{ list_notes: 0, search_notes: 1, mutate_note: 2 }},
      }},
    }},
  }});
  tamperedMountDone = true;
  await waitFor(() => tamperedUrlHandle.getStats().digestRejections >= 1);
  const tamperedUrlStats = tamperedUrlHandle.getStats();
  tamperedUrlHandle.unmount();
  p4Host1b.remove();

  // --- Pass 4 Item #2: Synchronous broker Cancel + Dispose on unmount + zero post-unmount broker steps ---
  let releasePendingFetch = null;
  let pendingFetchStarted = false;
  const p4Host2 = document.createElement('div');
  p4Host2.hidden = true;
  document.body.appendChild(p4Host2);
  const disposeHandle = await mountMulti(p4Host2, {{
    config: '/multi/manifest.json',
    actorWasm: '/runtime/actor_wasm_runtime.wasm',
    brokerWasm: '/runtime/fetch_broker_wasm.wasm',
    transport: {{
      fetch: async (url, init) => {{
        if (String(url).includes('/api/rem/doc')) {{
          pendingFetchStarted = true;
          return new Promise((resolve) => {{
            releasePendingFetch = () => resolve(new Response(JSON.stringify({{ id: 'd1', title: 'Late', seq: 1 }}), {{
              status: 200,
              headers: {{ 'content-type': 'application/json' }},
            }}));
          }});
        }}
        return fetch(url, init);
      }},
    }},
  }});
  await waitFor(() => pendingFetchStarted && disposeHandle.getStats().inFlight >= 1);
  disposeHandle.unmount();
  // Immediately (synchronously) check brokerDisposed & brokerCancelledCount!
  const statsAtUnmount = disposeHandle.getStats();
  if (releasePendingFetch) releasePendingFetch();
  await new Promise((r) => setTimeout(r, 80));
  const statsAfterLateResolve = disposeHandle.getStats();
  const postDisposeReplay = disposeHandle.testReplayAttack();
  const postDisposeAmbient = disposeHandle.testAmbientAttack();
  const statsAfterProbes = disposeHandle.getStats();
  p4Host2.remove();

  // --- Pass 4 Item #3: Wire required vs optional query params live ---
  const wireQManifest = await (await fetch('/wire-q/manifest.json')).json();
  const wireQUrls = [];
  const p4Host3 = document.createElement('div');
  p4Host3.hidden = true;
  document.body.appendChild(p4Host3);
  const wireQHandle = await mountWireQ(p4Host3, {{
    config: wireQManifest,
    assetBase: new URL('/wire-q/', location.href).href,
    actorWasm: '/runtime/actor_wasm_runtime.wasm',
    brokerWasm: '/runtime/fetch_broker_wasm.wasm',
    transport: {{
      fetch: async (url, init) => {{
        const u = String(url);
        if (u.includes('/api/wire-q')) {{
          const parsed = new URL(u);
          wireQUrls.push(parsed.pathname + parsed.search);
          return new Response(JSON.stringify({{ out: 'url:' + parsed.search }}), {{
            status: 200,
            headers: {{ 'content-type': 'application/json' }},
          }});
        }}
        return fetch(url, init);
      }},
    }},
  }});
  p4Host3.querySelector('.btn-absent').click();
  await waitFor(() => p4Host3.querySelector('.wire-q-out')?.textContent === 'url:?req_q=hi');
  p4Host3.querySelector('.btn-empty-opt').click();
  await waitFor(() => p4Host3.querySelector('.wire-q-out')?.textContent === 'url:?req_q=hi&opt_q=');
  wireQHandle.unmount();
  p4Host3.remove();

  // Negative check: missing required Wire query parameter rejected BEFORE broker Issue (0 fetch hits)
  const missingReqManifest = JSON.parse(JSON.stringify(wireQManifest));
  missingReqManifest.routes[0].wire_plan.parameters[0].field = 'nonexistent_field';
  let missingReqFetchHits = 0;
  const p4Host3b = document.createElement('div');
  p4Host3b.hidden = true;
  document.body.appendChild(p4Host3b);
  const missingReqHandle = await mountWireQ(p4Host3b, {{
    config: missingReqManifest,
    assetBase: new URL('/wire-q/', location.href).href,
    actorWasm: '/runtime/actor_wasm_runtime.wasm',
    brokerWasm: '/runtime/fetch_broker_wasm.wasm',
    transport: {{
      fetch: async (url, init) => {{
        if (String(url).includes('/api/wire-q')) {{
          missingReqFetchHits += 1;
          return new Response(JSON.stringify({{ out: 'should_not_run' }}), {{ status: 200 }});
        }}
        return fetch(url, init);
      }},
    }},
  }});
  p4Host3b.querySelector('.btn-absent').click();
  await waitFor(() => p4Host3b.querySelector('.wire-q-out')?.textContent === 'failed');
  const missingReqStats = missingReqHandle.getStats();
  missingReqHandle.unmount();
  p4Host3b.remove();

  // --- Pass 4 Item #4: Explicit empty grant tables NEVER fall back to routes[].grant ---
  const multiManifestOrig = await (await fetch('/multi/manifest.json')).json();
  const emptyGrantsManifest = JSON.parse(JSON.stringify(multiManifestOrig));
  emptyGrantsManifest.broker_declared = [];
  emptyGrantsManifest.broker_approved = [];
  emptyGrantsManifest.actor_grants = [];
  let emptyGrantsFetchHits = 0;
  const p4Host4 = document.createElement('div');
  p4Host4.hidden = true;
  document.body.appendChild(p4Host4);
  const emptyGrantsHandle = await mountMulti(p4Host4, {{
    config: emptyGrantsManifest,
    assetBase: new URL('/multi/', location.href).href,
    actorWasm: '/runtime/actor_wasm_runtime.wasm',
    brokerWasm: '/runtime/fetch_broker_wasm.wasm',
    transport: {{
      fetch: async (url, init) => {{
        if (String(url).includes('/api/rem/')) emptyGrantsFetchHits += 1;
        return fetch(url, init);
      }},
    }},
  }});
  await new Promise((r) => setTimeout(r, 80));
  const emptyGrantsStats = emptyGrantsHandle.getStats();
  emptyGrantsHandle.unmount();
  p4Host4.remove();

  // --- Pass 4 Item #5b: Neutral stream body_sha256 at EOF + separate max_chunks vs max_items ---
  const streamPlan = {{
    version: 1,
    ops: [{{
      op_id: 0,
      kind: 'stream',
      origin_id: {stream_p4_origin_id},
      method: 'GET',
      credentials: 0,
      path_template: '/api/rem/notes/stream',
      fixed_headers: [],
      body_mode: 'none',
      max_body_bytes: 0,
      max_response_bytes: 256,
    }}],
  }};
  const runStreamCase = async (chunksList) => {{
    const host = document.createElement('div');
    host.hidden = true;
    document.body.appendChild(host);
    const encUtf8 = new TextEncoder();
    const h = await mountStreamP4(host, {{
      config: '/stream-p4/manifest.json',
      transport: {{
        fetch: async (url, init) => {{
          if (String(url).includes('/api/rem/notes/stream')) {{
            const body = new ReadableStream({{
              start(controller) {{
                for (const chunkStr of chunksList) {{
                  controller.enqueue(encUtf8.encode(chunkStr));
                }}
                controller.close();
              }},
            }});
            return new Response(body, {{
              status: 200,
              headers: {{ 'content-type': 'application/x-ndjson' }},
            }});
          }}
          return fetch(url, init);
        }},
      }},
      capabilities: {{
        'stream.wasm_cap': {{
          kind: 'wasm',
          url: '/nested/sub/app/gateway_capability_wasm.wasm',
          plan: streamPlan,
          opIds: {{ feed_notes: 0 }},
          stream: true,
        }},
      }},
    }});
    await waitFor(() => {{
      const st = host.querySelector('.stream-status')?.textContent || '';
      return st === 'ready' || st === 'error';
    }});
    const out = {{
      status: host.querySelector('.stream-status')?.textContent || '',
      items: host.querySelector('.stream-items')?.textContent || '',
      stats: h.getStats(),
    }};
    h.unmount();
    host.remove();
    return out;
  }};
  const streamGood = await runStreamCase([
    '{{"id":"s1","body":"One"}}\n',
    '{{"id":"s2","body":"Two"}}\n',
  ]);
  const streamBadHash = await runStreamCase([
    '{{"id":"s1","body":"Tampered"}}\n',
  ]);
  // 3 transport chunks (> max_chunks=2), only 3 items (<= max_items=4) -> STREAM_CHUNKS_EXCEEDED
  const streamTooManyChunks = await runStreamCase([
    '{{"id":"s1","body":"A"}}\n',
    '{{"id":"s2","body":"B"}}\n',
    '{{"id":"s3","body":"C"}}\n',
  ]);
  // 1 transport chunk (<= max_chunks=2), containing 5 items (> max_items=4) -> STREAM_ITEMS_EXCEEDED
  const streamTooManyItems = await runStreamCase([
    '{{"id":"1","body":"1"}}\n{{"id":"2","body":"2"}}\n{{"id":"3","body":"3"}}\n{{"id":"4","body":"4"}}\n{{"id":"5","body":"5"}}\n',
  ]);

  return {{
    item1: {{
      moduleFetchesBefore,
      fetchesAfterFirstCall,
      fetchesAfterWarmReload,
      fetchesAfterUnpreloaded,
      loadedWarm,
      wasmCapPreloaded: p4CapStats.wasmCapPreloaded,
      hasNotPreloadedErr: p4CapStats.lastErrors.some((e) => String(e.message || '').includes('CAP_NOT_PRELOADED')),
      tamperedDigestRejections: tamperedUrlStats.digestRejections,
      tamperedAfterMountFetches,
    }},
    item2: {{
      brokerDisposedAtUnmount: statsAtUnmount.brokerDisposed,
      brokerCancelledAtUnmount: statsAtUnmount.brokerCancelledCount,
      stepsAtUnmount: statsAtUnmount.brokerSteps,
      stepsAfterLateResolve: statsAfterLateResolve.brokerSteps,
      stepsAfterProbes: statsAfterProbes.brokerSteps,
      postDisposeReplayDenied: Boolean(postDisposeReplay && postDisposeReplay.denied),
      postDisposeAmbientDenied: Boolean(postDisposeAmbient && postDisposeAmbient.denied),
    }},
    item3: {{
      reqQRequired: wireQManifest.routes[0].query_params[0].required,
      optQRequired: wireQManifest.routes[0].query_params[1].required,
      wireQUrls,
      missingReqFetchHits,
      missingReqErr: missingReqStats.lastErrors.some((e) => String(e.message || '').includes('missing required wire query parameter')),
    }},
    item4: {{
      emptyGrantsFetchHits,
      emptyGrantsDispatches: emptyGrantsStats.dispatches,
      emptyGrantsBlocked: emptyGrantsStats.blockedAttacks,
      emptyGrantsCallDenied: emptyGrantsStats.lastErrors.some((e) => String(e.message || '').includes('broker Call denied')),
    }},
    item5Stream: {{
      goodStatus: streamGood.status,
      goodItems: streamGood.items,
      goodWasmCapCalls: streamGood.stats.wasmCapCalls,
      badHashStatus: streamBadHash.status,
      badHashErr: streamBadHash.stats.lastErrors.some((e) => String(e.message || '').includes('matched 0 approved evaluator rules')),
      tooManyChunksStatus: streamTooManyChunks.status,
      tooManyChunksErr: streamTooManyChunks.stats.lastErrors.some((e) => String(e.message || '').includes('STREAM_CHUNKS_EXCEEDED')),
      tooManyItemsStatus: streamTooManyItems.status,
      tooManyItemsErr: streamTooManyItems.stats.lastErrors.some((e) => String(e.message || '').includes('STREAM_ITEMS_EXCEEDED')),
    }},
  }};
}}

async function runPass5LiveChecks() {{
  const waitFor = async (pred, timeoutMs = 4000) => {{
    const t0 = Date.now();
    while (Date.now() - t0 < timeoutMs) {{
      if (pred()) return true;
      await new Promise((r) => setTimeout(r, 15));
    }}
    return false;
  }};
  const encUtf8 = new TextEncoder();

  // --- Pass 5 #1: Exact neutral request byte budget + response header count & header+body byte budget ---
  const p5BudgetPlan = {{
    version: 1,
    ops: [
      {{
        op_id: 0,
        kind: 'http',
        origin_id: {p5_budget_origin_id},
        method: 'GET',
        credentials: 0,
        path_template: '/api/p5/search',
        query_params: [{{ name: 'q', arg_field: 'q', required: true, max_bytes: 64 }}],
        fixed_headers: [],
        body_mode: 'none',
        max_body_bytes: 0,
        max_response_bytes: 256,
      }},
      {{
        op_id: 1,
        kind: 'http',
        origin_id: {p5_budget_origin_id},
        method: 'POST',
        credentials: 0,
        path_template: '/api/p5/mut',
        fixed_headers: [['content-type', 'application/json']],
        body_mode: 'json_arg',
        max_body_bytes: 128,
        max_response_bytes: 256,
      }},
    ],
  }};
  const runBudgetMount = async (fetchImpl, manifestOverride = null) => {{
    const host = document.createElement('div');
    host.hidden = true;
    document.body.appendChild(host);
    const h = await mountP5Budget(host, {{
      config: manifestOverride || '/p5-budget/manifest.json',
      assetBase: new URL('/p5-budget/', location.href).href,
      actorWasm: '/p5-budget/actor_wasm_runtime.wasm',
      brokerWasm: '/p5-budget/fetch_broker_wasm.wasm',
      transport: {{
        fetch: async (url, init) => {{
          if (String(url).includes('/api/p5/')) return fetchImpl(url, init);
          return fetch(url, init);
        }},
      }},
      capabilities: {{
        'p5.budget_cap': {{
          kind: 'wasm',
          url: '/nested/sub/app/gateway_capability_wasm.wasm',
          plan: p5BudgetPlan,
          opIds: {{ search_p5: 0, mut_p5: 1 }},
        }},
      }},
    }});
    return {{ host, h }};
  }};

  // #1a: Percent-encoded serialized URL exceeds request_bytes=64 (0 fetch hits!), while short URL succeeds!
  let p5ReqHits = 0;
  const b1 = await runBudgetMount(async () => {{
    p5ReqHits += 1;
    return new Response(JSON.stringify({{ out: 'BudgetOK' }}), {{
      status: 200,
      headers: {{ 'content-type': 'application/json' }},
    }});
  }});
  b1.host.querySelector('.btn-q-pct').click();
  await waitFor(() => (b1.host.querySelector('.p5-q-status')?.textContent || '') !== 'idle');
  const pctStatus = b1.host.querySelector('.p5-q-status')?.textContent || '';
  const pctHits = p5ReqHits;
  const pctErrors = b1.h.getStats().lastErrors.slice();
  const pctBlocked = b1.h.getStats().blockedAttacks;
  b1.host.querySelector('.btn-q-ok').click();
  await waitFor(() => (b1.host.querySelector('.p5-q-status')?.textContent || '') === 'ok:BudgetOK');
  const okUrlStatus = b1.host.querySelector('.p5-q-status')?.textContent || '';
  const okUrlHits = p5ReqHits;
  b1.h.unmount();
  b1.host.remove();

  // #1b: Response headerBytes (93 B) + bodyBytes (50 B) = 143 B > response_bytes (128 B) rejected (each alone <= 128)!
  const b2 = await runBudgetMount(async () => new Response(
    JSON.stringify({{ out: 'BODY_PAD_012345678901234567890123456789' }}),
    {{
      status: 200,
      headers: {{
        'content-type': 'application/json',
        'x-pad': 'P'.repeat(60),
      }},
    }},
  ));
  b2.host.querySelector('.btn-q-ok').click();
  await waitFor(() => (b2.host.querySelector('.p5-q-status')?.textContent || '') !== 'idle');
  const hdrPlusBodyStatus = b2.host.querySelector('.p5-q-status')?.textContent || '';
  const hdrPlusBodyErr = b2.h.getStats().lastErrors.some((e) => String(e.message || '').includes('RESPONSE_BUDGET_EXCEEDED'));
  // Dispatched mutation hitting header+body budget settles as Outcome::Unknown!
  b2.host.querySelector('.btn-m-go').click();
  await waitFor(() => (b2.host.querySelector('.p5-m-status')?.textContent || '') !== 'idle');
  const hdrPlusBodyMutStatus = b2.host.querySelector('.p5-m-status')?.textContent || '';
  b2.h.unmount();
  b2.host.remove();

  // #1c: Response header count > neutral limit (1025 > 1024) rejected immediately!
  const p5BudgetManifest = await (await fetch('/p5-budget/manifest.json')).json();
  const p5HdrCountManifest = JSON.parse(JSON.stringify(p5BudgetManifest));
  for (const r of p5HdrCountManifest.routes) r.response_bytes = 65536;
  const b3 = await runBudgetMount(async () => {{
    const hdrEntries = [];
    for (let i = 0; i < 1025; i++) hdrEntries.push([`x-h-${{i}}`, 'v']);
    return {{
      ok: true,
      status: 200,
      headers: {{ entries: () => hdrEntries[Symbol.iterator]() }},
      body: null,
      arrayBuffer: async () => encUtf8.encode(JSON.stringify({{ out: 'ShouldNotRead' }})).buffer,
    }};
  }}, p5HdrCountManifest);
  b3.host.querySelector('.btn-q-ok').click();
  await waitFor(() => (b3.host.querySelector('.p5-q-status')?.textContent || '') !== 'idle');
  const hdrCountStatus = b3.host.querySelector('.p5-q-status')?.textContent || '';
  const hdrCountErr = b3.h.getStats().lastErrors.some((e) => String(e.message || '').includes('response header count 1025 exceeded 1024'));
  b3.h.unmount();
  b3.host.remove();

  // --- Pass 5 #2: Stream staging + chunk splitting AND browser EOF requirement ---
  const p5StreamCapPlan = {{
    version: 1,
    ops: [{{
      op_id: 0,
      kind: 'stream',
      origin_id: {p5_stream_origin_id},
      method: 'GET',
      credentials: 0,
      path_template: '/api/p5/stream',
      fixed_headers: [],
      body_mode: 'none',
      max_body_bytes: 0,
      max_response_bytes: 256,
    }}],
  }};
  const runP5Stream = async (chunksList, buffered = false) => {{
    const host = document.createElement('div');
    host.hidden = true;
    document.body.appendChild(host);
    const h = await mountP5Stream(host, {{
      config: '/p5-stream/manifest.json',
      transport: {{
        fetch: async (url, init) => {{
          if (String(url).includes('/api/p5/stream')) {{
            if (buffered) {{
              const data = encUtf8.encode(chunksList.join(''));
              return {{ status:200, ok:true, headers:new Headers({{'content-type':'application/x-ndjson'}}),
                body:null, arrayBuffer:async () => data.buffer }};
            }}
            const body = new ReadableStream({{
              start(controller) {{
                for (const chunkStr of chunksList) controller.enqueue(encUtf8.encode(chunkStr));
                controller.close();
              }},
            }});
            return new Response(body, {{ status: 200, headers: {{ 'content-type': 'application/x-ndjson' }} }});
          }}
          return fetch(url, init);
        }},
      }},
      capabilities: {{
        'stream.wasm_cap': {{
          kind: 'wasm',
          url: '/nested/sub/app/gateway_capability_wasm.wasm',
          plan: p5StreamCapPlan,
          opIds: {{ feed_notes: 0 }},
          stream: true,
        }},
      }},
    }});
    await waitFor(() => {{
      const st = host.querySelector('.stream-status')?.textContent || '';
      return st === 'ready' || st === 'error';
    }});
    const out = {{
      status: host.querySelector('.stream-status')?.textContent || '',
      items: host.querySelector('.stream-items')?.textContent || '',
      stats: h.getStats(),
    }};
    h.unmount();
    host.remove();
    return out;
  }};
  // #2a: Single 52-byte native chunk > chunk_bytes (32) and <= staging_bytes (96) splits into 32+20 and SUCCEEDS!
  const p5SplitOk = await runP5Stream([
    '{{"id":"s1","body":"One"}}\n{{"id":"s2","body":"Two"}}\n',
  ]);
  const bufferedSplit = await runP5Stream([
    '{{"id":"s1","body":"One"}}\n{{"id":"s2","body":"Two"}}\n',
  ], true);
  if (bufferedSplit.status !== 'ready' || bufferedSplit.items !== p5SplitOk.items ||
      bufferedSplit.stats.wasmCapCalls !== 1 || bufferedSplit.stats.inFlight !== 0)
    throw Error('buffered stream diverged from reader '+JSON.stringify(bufferedSplit));
  // #2b: Single 120-byte native chunk > staging_bytes (96) fails with STREAM_STAGING_EXCEEDED!
  const p5StagingErr = await runP5Stream([
    '{{"id":"s1","body":"' + 'S'.repeat(100) + '"}}\n',
  ]);
  // #2c: Capability returning eof (rc=2) on chunk 1 while trailing bytes remain in chunk 2 is REJECTED!
  const earlyHost = document.createElement('div');
  earlyHost.hidden = true;
  document.body.appendChild(earlyHost);
  const earlyH = await mountP5EarlyEof(earlyHost, {{
    config: '/p5-early-eof/manifest.json',
    transport: {{
      fetch: async (url, init) => {{
        if (String(url).includes('/api/p5/stream')) {{
          const body = new ReadableStream({{
            start(controller) {{
              controller.enqueue(encUtf8.encode('{{"id":"s1","body":"Prefix"}}\n'));
              // Empty chunks after capability EOF still count against the
              // transport limit. They cannot hide a later data packet.
              controller.enqueue(new Uint8Array(0));
              controller.enqueue(encUtf8.encode('{{"id":"s2","body":"TrailingUnread"}}\n'));
              controller.close();
            }},
          }});
          return new Response(body, {{ status: 200, headers: {{ 'content-type': 'application/x-ndjson' }} }});
        }}
        return fetch(url, init);
      }},
    }},
    capabilities: {{
      'stream.wasm_cap': {{
        kind: 'wasm',
        url: '/p5-early-eof/early_eof_cap.wasm',
        opIds: {{ feed_notes: 0 }},
        stream: true,
      }},
    }},
  }});
  await waitFor(() => {{
    const st = earlyHost.querySelector('.stream-status')?.textContent || '';
    return st === 'ready' || st === 'error';
  }});
  const earlyEofStatus = earlyHost.querySelector('.stream-status')?.textContent || '';
  const earlyEofStats = earlyH.getStats();
  earlyH.unmount();
  earlyHost.remove();

  // --- Pass 5 #3: Malformed ("{{bad") and codeless ("{{}}") cap_on_response rc=3 NEVER match unavailable refusal ---
  const strictHost = document.createElement('div');
  strictHost.hidden = true;
  document.body.appendChild(strictHost);
  const strictH = await mountP5StrictErr(strictHost, {{
    config: '/p5-strict-err/manifest.json',
    transport: {{
      fetch: async (url, init) => {{
        if (String(url).includes('/api/p5/strict')) {{
          return new Response('{{"error":"svc-unavailable"}}', {{
            status: 503,
            headers: {{
              'content-type': 'application/json',
              'x-app-refused': 'unavailable',
            }},
          }});
        }}
        return fetch(url, init);
      }},
    }},
    capabilities: {{
      'p5.malformed_cap': {{ kind: 'wasm', url: '/p5-strict-err/malformed_err_cap.wasm', opId: 0 }},
      'p5.codeless_cap': {{ kind: 'wasm', url: '/p5-strict-err/codeless_err_cap.wasm', opId: 0 }},
      'p5.explicit_cap': {{ kind: 'wasm', url: '/p5-strict-err/explicit_unavail_cap.wasm', opId: 0 }},
    }},
  }});
  strictHost.querySelector('.btn-mal').click();
  await waitFor(() => (strictHost.querySelector('.p5-mal-out')?.textContent || '') !== 'idle');
  const malformedOut = strictHost.querySelector('.p5-mal-out')?.textContent || '';
  strictHost.querySelector('.btn-code').click();
  await waitFor(() => (strictHost.querySelector('.p5-code-out')?.textContent || '') !== 'idle');
  const codelessOut = strictHost.querySelector('.p5-code-out')?.textContent || '';
  strictHost.querySelector('.btn-exp').click();
  await waitFor(() => (strictHost.querySelector('.p5-exp-out')?.textContent || '') !== 'idle');
  const explicitOut = strictHost.querySelector('.p5-exp-out')?.textContent || '';
  const strictStats = strictH.getStats();
  strictH.unmount();
  strictHost.remove();

  return {{
    finding1: {{
      pctStatus,
      pctHits,
      pctBlocked,
      pctReqBudgetErr: pctErrors.some((e) => String(e.message || '').includes('REQUEST_BUDGET_EXCEEDED')),
      okUrlStatus,
      okUrlHits,
      hdrPlusBodyStatus,
      hdrPlusBodyErr,
      hdrPlusBodyMutStatus,
      hdrCountStatus,
      hdrCountErr,
    }},
    finding2: {{
      splitStatus: p5SplitOk.status,
      splitItems: p5SplitOk.items,
      splitWasmCapCalls: p5SplitOk.stats.wasmCapCalls,
      stagingStatus: p5StagingErr.status,
      stagingWasmCapCalls: p5StagingErr.stats.wasmCapCalls,
      stagingErr: p5StagingErr.stats.lastErrors.some((e) => String(e.message || '').includes('STREAM_STAGING_EXCEEDED')),
      earlyEofStatus,
      earlyEofWasmCapCalls: earlyEofStats.wasmCapCalls,
      earlyEofErr: earlyEofStats.lastErrors.some((e) => String(e.message || '').includes('capability ended stream before browser EOF with unread bytes remaining')),
    }},
    finding3: {{
      malformedOut,
      codelessOut,
      explicitOut,
      malformedErrCount: strictStats.lastErrors.filter((e) => String(e.message || '').includes('malformed capability failure payload')).length,
    }},
  }};
}}

async function runPass6LiveChecks() {{
  const waitFor = async (pred, timeoutMs = 4000) => {{
    const t0 = Date.now();
    while (Date.now() - t0 < timeoutMs) {{
      if (pred()) return true;
      await new Promise((r) => setTimeout(r, 15));
    }}
    return false;
  }};
  const encUtf8 = new TextEncoder();

  // --- Pass 6 #1a & #2: WASM stream non-2xx missing cap_on_response AND staging/chunks enforcement ---
  let streamMode = 'small';
  const sHost = document.createElement('div');
  sHost.hidden = true;
  document.body.appendChild(sHost);
  const sH = await mountP6Stream(sHost, {{
    config: '/p6-stream/manifest.json',
    transport: {{
      fetch: async (url, init) => {{
        if (String(url).includes('/api/p6/stream')) {{
          let chunks;
          if (streamMode === 'staging') chunks = ['S'.repeat(40)];
          else if (streamMode === 'chunks') chunks = ['C'.repeat(20), 'D'.repeat(20)];
          else chunks = ['{{"err":"no"}}'];
          const body = new ReadableStream({{
            start(controller) {{
              for (const c of chunks) controller.enqueue(encUtf8.encode(c));
              controller.close();
            }},
          }});
          return new Response(body, {{
            status: 403,
            headers: {{ 'x-p6-refused': 'forbidden' }},
          }});
        }}
        return fetch(url, init);
      }},
    }},
    capabilities: {{
      'p6.no_on_resp_cap': {{ kind: 'wasm', url: '/p6-stream/no_on_resp_cap.wasm', opId: 0, stream: true }},
      'p6.forbid_cap': {{ kind: 'wasm', url: '/p6-stream/forbid_cap.wasm', opId: 0, stream: true }},
    }},
  }});

  streamMode = 'small';
  sHost.querySelector('.btn-p6-mut-no').click();
  await waitFor(() => !['idle', 'pending'].includes(sHost.querySelector('.p6-mut-no-out')?.textContent || ''));
  const mutNoRespOut = sHost.querySelector('.p6-mut-no-out')?.textContent || '';

  sHost.querySelector('.btn-p6-q-no').click();
  await waitFor(() => !['idle', 'pending'].includes(sHost.querySelector('.p6-q-no-out')?.textContent || ''));
  const qNoRespOut = sHost.querySelector('.p6-q-no-out')?.textContent || '';
  const noRespErrors = sH.getStats().lastErrors.slice();

  streamMode = 'staging';
  sHost.querySelector('.btn-p6-mut-bnd').click();
  await waitFor(() => !['idle', 'pending'].includes(sHost.querySelector('.p6-mut-bnd-out')?.textContent || ''));
  const mutStagingOut = sHost.querySelector('.p6-mut-bnd-out')?.textContent || '';

  streamMode = 'chunks';
  sHost.querySelector('.btn-p6-mut-bnd').click();
  await waitFor(() => !['idle', 'pending'].includes(sHost.querySelector('.p6-mut-bnd-out')?.textContent || ''));
  const mutChunksOut = sHost.querySelector('.p6-mut-bnd-out')?.textContent || '';

  streamMode = 'staging';
  sHost.querySelector('.btn-p6-q-bnd').click();
  await waitFor(() => !['idle', 'pending'].includes(sHost.querySelector('.p6-q-bnd-out')?.textContent || ''));
  const qStagingOut = sHost.querySelector('.p6-q-bnd-out')?.textContent || '';

  streamMode = 'small';
  sHost.querySelector('.btn-p6-mut-bnd').click();
  await waitFor(() => !['idle', 'pending'].includes(sHost.querySelector('.p6-mut-bnd-out')?.textContent || ''));
  const mutValidRefusedOut = sHost.querySelector('.p6-mut-bnd-out')?.textContent || '';
  const streamStats = sH.getStats();
  sH.unmount();
  sHost.remove();

  // --- Pass 6 #1b: Trusted-host JS exception with no .code vs explicit {{ code: 'forbidden' }} ---
  const jHost = document.createElement('div');
  jHost.hidden = true;
  document.body.appendChild(jHost);
  const mountJsProfile = (config) => mountP6Js(jHost, {{
    config,
    wir: config.replace('manifest.json', 'app.wir'),
    actorWasm: '/runtime/actor_wasm_runtime.wasm',
    brokerWasm: '/p6-js/fetch_broker_wasm.wasm',
    transport: {{
      fetch: async (url, init) => {{
        if (String(url).includes('/api/p6/js')) {{
          const mode = JSON.parse(new TextDecoder().decode(init.body));
          if (mode === 'large') {{
            return new Response(JSON.stringify({{ out: 'large', rows: Array(12000).fill('x'.repeat(128)) }}));
          }}
          if (mode === 'complete' || mode === 'invalid' || mode === 'deep') {{
            return new Response(JSON.stringify({{ out: 'complete', rows: Array(6000).fill('row') }}));
          }}
          return new Response('{{"err":"forbid"}}', {{
            status: 403,
            headers: {{ 'x-p6-refused': 'forbidden' }},
          }});
        }}
        return fetch(url, init);
      }},
    }},
    capabilities: {{
      'p6.js_cap': {{
        kind: 'js',
        create: (ctx) => ({{
          invoke: async (arg) => {{
            const response = await ctx.transport.fetch('{neutral_origin}/api/p6/js', {{
              method: 'POST',
              headers: {{ 'content-type': 'application/json' }},
              body: JSON.stringify(arg),
            }});
            if (response.ok) {{
              const result = await response.json();
              if (arg === 'invalid') {{
                Object.defineProperty(result.rows, 5999, {{ get() {{ throw Error('accessor invoked'); }} }});
              }}
              if (arg === 'deep') {{
                let nested = 'leaf';
                for (let d = 0; d < 70; d++) nested = {{ next: nested }};
                return nested;
              }}
              return result;
            }}
            if (arg === 'boom') throw new Error('boom');
            const e = new Error('explicit-forbidden');
            e.code = 'forbidden';
            throw e;
          }},
        }}),
      }},
    }},
  }});
  const jH = await mountJsProfile('/p6-js/manifest.json');
  jHost.querySelector('.btn-p6-js-boom').click();
  await waitFor(() => !['idle', 'pending'].includes(jHost.querySelector('.p6-js-out')?.textContent || ''));
  const jsBoomOut = jHost.querySelector('.p6-js-out')?.textContent || '';
  jHost.querySelector('.btn-p6-js-forbid').click();
  await waitFor(() => !['idle', 'pending'].includes(jHost.querySelector('.p6-js-out')?.textContent || ''));
  const jsForbidOut = jHost.querySelector('.p6-js-out')?.textContent || '';

  jHost.querySelector('.btn-complete-js').click();
  await waitFor(() => !['idle', 'pending'].includes(jHost.querySelector('.p6-js-out')?.textContent || ''));
  const completeRows = jHost.querySelector('.p6-js-out').textContent;
  jHost.querySelector('.btn-invalid-js').click();
  await waitFor(() => !['idle', 'pending'].includes(jHost.querySelector('.p6-js-out')?.textContent || ''));
  const invalidTail = jHost.querySelector('.p6-js-out').textContent;
  const rejectedData = jH.getStats().dataOnlyRejections;
  async function getLargeResult() {{
    jHost.querySelector('.btn-large-js').click();
    await waitFor(() => !['idle', 'pending'].includes(jHost.querySelector('.p6-js-out')?.textContent || ''));
    return jHost.querySelector('.p6-js-out').textContent;
  }}
  const boundedLarge = await getLargeResult();
  jH.unmount();
  let mismatchRejected = false;
  try {{
    const unexpected = await mountP6Js(jHost, {{
      config: '/p6-js/manifest.json', wir: '/complete-js/app.wir',
      actorWasm: '/runtime/actor_wasm_runtime.wasm', brokerWasm: '/p6-js/fetch_broker_wasm.wasm',
    }});
    unexpected.unmount();
  }} catch (e) {{
    mismatchRejected = String(e).includes('WIR value profile differs from manifest');
  }}
  let truncatedWirRejected = false;
  try {{
    const trunc = await mountP6Js(jHost, {{
      config: '/p6-js/manifest.json', wir: new Uint8Array([0x57, 0x49, 0x52, 0x31, 6, 0, 0, 0]),
      actorWasm: '/runtime/actor_wasm_runtime.wasm', brokerWasm: '/p6-js/fetch_broker_wasm.wasm',
    }});
    trunc.unmount();
  }} catch (e) {{
    truncatedWirRejected = String(e).includes('WIR v6 profile header truncated');
  }}
  const completeHost = await mountJsProfile('/complete-js/manifest.json');
  const completeLarge = await getLargeResult();
  jHost.querySelector('.btn-deep-js').click();
  await waitFor(() => !['idle', 'pending'].includes(jHost.querySelector('.p6-js-out')?.textContent || ''));
  const completeDeepRejected = jHost.querySelector('.p6-js-out').textContent === 'unknown'
    && completeHost.getStats().dataOnlyRejections === 1;
  completeHost.unmount();
  jHost.remove();

  // --- Pass 6 #3a: Wire tight request_bytes=32 & response_bytes=24 with long origin + extra headers ---
  let wireFetchHits = 0;
  let wireRespMode = 'small';
  const wHost = document.createElement('div');
  wHost.hidden = true;
  document.body.appendChild(wHost);
  const wH = await mountP6Wire(wHost, {{
    config: '/p6-wire/manifest.json',
    actorWasm: '/runtime/actor_wasm_runtime.wasm',
    brokerWasm: '/runtime/fetch_broker_wasm.wasm',
    transport: {{
      fetch: async (url, init) => {{
        if (String(url).includes('/api/p6/items/')) {{
          wireFetchHits += 1;
          const bodyText = wireRespMode === 'big'
            ? '{{"ok":true,"extra":"01234567890123456789"}}'
            : '{{"ok":true}}';
          return new Response(bodyText, {{
            status: 200,
            headers: {{
              'content-type': 'application/json',
              'x-wire-pad': 'W'.repeat(120),
            }},
          }});
        }}
        return fetch(url, init);
      }},
    }},
  }});
  wHost.querySelector('.btn-p6-wire-ok').click();
  await waitFor(() => !['idle', 'pending'].includes(wHost.querySelector('.p6-wire-out')?.textContent || ''));
  const wireOkOut = wHost.querySelector('.p6-wire-out')?.textContent || '';
  const wireOkHits = wireFetchHits;

  wHost.querySelector('.btn-p6-wire-big').click();
  await waitFor(() => !['idle', 'pending'].includes(wHost.querySelector('.p6-wire-out')?.textContent || ''));
  const wireBigReqOut = wHost.querySelector('.p6-wire-out')?.textContent || '';
  const wireBigReqHits = wireFetchHits;

  wireRespMode = 'big';
  wHost.querySelector('.btn-p6-wire-ok').click();
  await waitFor(() => !['idle', 'pending'].includes(wHost.querySelector('.p6-wire-out')?.textContent || ''));
  const wireBigRespOut = wHost.querySelector('.p6-wire-out')?.textContent || '';
  const wireStats = wH.getStats();
  wH.unmount();
  wHost.remove();

  // --- Pass 6 #3b: Neutral rev-2 buffered plan with request_bytes=0 & response_bytes=0 (uncapped) ---
  const v2Host = document.createElement('div');
  v2Host.hidden = true;
  document.body.appendChild(v2Host);
  const v2H = await mountP6V2(v2Host, {{
    config: '/p6-v2/manifest.json',
    transport: {{
      fetch: async (url, init) => {{
        if (String(url).includes('/api/p6/v2')) {{
          return new Response(JSON.stringify({{ out: 'V2UncappedOK' }}), {{
            status: 200,
            headers: {{
              'content-type': 'application/json',
              'x-v2-pad': 'V'.repeat(80),
            }},
          }});
        }}
        return fetch(url, init);
      }},
    }},
    capabilities: {{
      'p6.v2_cap': {{
        kind: 'wasm',
        url: '/nested/sub/app/gateway_capability_wasm.wasm',
        plan: {{
          version: 1,
          ops: [{{
            op_id: 0,
            kind: 'http',
            origin_id: {p6_v2_origin_id},
            method: 'GET',
            credentials: 0,
            path_template: '/api/p6/v2',
            fixed_headers: [],
            body_mode: 'none',
            max_body_bytes: 0,
            max_response_bytes: 4096,
          }}],
        }},
        opId: 0,
      }},
    }},
  }});
  v2Host.querySelector('.btn-p6-v2-go').click();
  await waitFor(() => !['idle', 'pending'].includes(v2Host.querySelector('.p6-v2-out')?.textContent || ''));
  const v2UncappedOut = v2Host.querySelector('.p6-v2-out')?.textContent || '';
  const v2WasmCapCalls = v2H.getStats().wasmCapCalls;
  v2H.unmount();
  v2Host.remove();

  return {{
    finding1: {{
      mutNoRespOut,
      qNoRespOut,
      qNoRespProtocolErr: noRespErrors.some((e) => e.code === 'protocol' && String(e.message || '').includes('stream capability missing cap_on_response for non-2xx neutral receipt')),
      mutNoRespUnknownErr: noRespErrors.some((e) => e.code === 'unknown_completion' && String(e.message || '').includes('stream capability missing cap_on_response for non-2xx neutral receipt')),
      mismatchRejected, truncatedWirRejected, completeDeepRejected, boundedLarge, completeLarge, completeRows, invalidTail, rejectedData, jsBoomOut,
      jsForbidOut,
    }},
    finding2: {{
      mutStagingOut,
      mutChunksOut,
      qStagingOut,
      mutValidRefusedOut,
      hasStagingErr: streamStats.lastErrors.some((e) => String(e.message || '').includes('STREAM_STAGING_EXCEEDED')),
      hasChunksErr: streamStats.lastErrors.some((e) => String(e.message || '').includes('STREAM_CHUNKS_EXCEEDED')),
      qStagingBudgetCode: streamStats.lastErrors.some((e) => e.code === 'budget' && String(e.message || '').includes('STREAM_STAGING_EXCEEDED')),
    }},
    finding3: {{
      wireOkOut,
      wireOkHits,
      wireBigReqOut,
      wireBigReqHits,
      wireReqBudgetErr: wireStats.lastErrors.some((e) => String(e.message || '').includes('REQUEST_BUDGET_EXCEEDED')),
      wireBigRespOut,
      wireRespBudgetErr: wireStats.lastErrors.some((e) => String(e.message || '').includes('RESPONSE_BUDGET_EXCEEDED')),
      v2UncappedOut,
      v2WasmCapCalls,
    }},
  }};
}}

async function runPass7LiveChecks() {{
  const waitFor = async (pred, timeoutMs = 4000) => {{
    const t0 = Date.now();
    while (Date.now() - t0 < timeoutMs) {{
      if (pred()) return true;
      await new Promise((r) => setTimeout(r, 15));
    }}
    return false;
  }};
  const encUtf8 = new TextEncoder();

  // --- Pass 7 #2a: WASM stream capability missing cap_on_chunk fails closed BEFORE baseFetch (0 server hits) ---
  let noChunkFetchHits = 0;
  const ncHost = document.createElement('div');
  ncHost.hidden = true;
  document.body.appendChild(ncHost);
  const ncH = await mountP7WasmStream(ncHost, {{
    config: '/p7-wasm-stream/manifest.json',
    transport: {{
      fetch: async (url, init) => {{
        if (String(url).includes('/api/p7/stream')) {{
          noChunkFetchHits += 1;
          return new Response('{{"out":"SHOULD_NOT_REACH"}}', {{ status: 200 }});
        }}
        return fetch(url, init);
      }},
    }},
    capabilities: {{
      'p7.no_chunk_cap': {{ kind: 'wasm', url: '/p7-wasm-stream/no_chunk_cap.wasm', opId: 0 }},
    }},
  }});
  await waitFor(() => {{
    const st = ncHost.querySelector('.p7-no-chunk-out')?.textContent || '';
    return st === 'error' || st === 'ready';
  }});
  const noChunkOut = ncHost.querySelector('.p7-no-chunk-out')?.textContent || '';
  const ncStats = ncH.getStats();
  ncH.unmount();
  ncHost.remove();

  // --- Pass 7 #2b: Trusted-host JS stream route enforces readBoundedStreamBytes (staging_bytes + max_chunks) ---
  let jsStreamMode = 'staging';
  const jsHost = document.createElement('div');
  jsHost.hidden = true;
  document.body.appendChild(jsHost);
  const jsH = await mountP7JsStream(jsHost, {{
    config: '/p7-js-stream/manifest.json',
    transport: {{
      fetch: async (url, init) => {{
        if (String(url).includes('/api/p7/stream')) {{
          let chunks;
          if (jsStreamMode === 'staging') chunks = ['S'.repeat(40)];
          else if (jsStreamMode === 'chunks') chunks = ['C'.repeat(20), 'D'.repeat(20)];
          else chunks = ['{{"out":"JsStreamOK"}}'];
          const body = new ReadableStream({{
            start(controller) {{
              for (const c of chunks) controller.enqueue(encUtf8.encode(c));
              controller.close();
            }},
          }});
          return new Response(body, {{ status: 200 }});
        }}
        return fetch(url, init);
      }},
    }},
    capabilities: {{
      'p7.js_stream_cap': {{
        kind: 'js',
        create: (ctx) => ({{
          invoke: async (arg) => {{
            jsStreamMode = String(arg);
            const r = await ctx.transport.fetch('{neutral_origin}/api/p7/stream', {{ method: 'GET' }});
            return await r.json();
          }},
        }}),
      }},
    }},
  }});
  jsHost.querySelector('.btn-p7-js-staging').click();
  await waitFor(() => !['idle', 'pending'].includes(jsHost.querySelector('.p7-js-stream-out')?.textContent || ''));
  const jsStagingOut = jsHost.querySelector('.p7-js-stream-out')?.textContent || '';

  jsHost.querySelector('.btn-p7-js-chunks').click();
  await waitFor(() => !['idle', 'pending'].includes(jsHost.querySelector('.p7-js-stream-out')?.textContent || ''));
  const jsChunksOut = jsHost.querySelector('.p7-js-stream-out')?.textContent || '';

  jsHost.querySelector('.btn-p7-js-ok').click();
  await waitFor(() => !['idle', 'pending'].includes(jsHost.querySelector('.p7-js-stream-out')?.textContent || ''));
  const jsOkOut = jsHost.querySelector('.p7-js-stream-out')?.textContent || '';
  const jsStreamStats = jsH.getStats();
  jsH.unmount();
  jsHost.remove();

  // --- Pass 7 #3: Trusted-host JS mutation after first dispatched 200 OK + second fetch WASM_BROKER_DENIED => Outcome::Unknown ---
  let mutHits = 0;
  const mHost = document.createElement('div');
  mHost.hidden = true;
  document.body.appendChild(mHost);
  const mH = await mountP6Js(mHost, {{
    config: '/p6-js/manifest.json',
    transport: {{
      fetch: async (url, init) => {{
        if (String(url).includes('/api/p6/js')) {{
          mutHits += 1;
          return new Response('{{"out":"Applied"}}', {{ status: 200 }});
        }}
        return fetch(url, init);
      }},
    }},
    capabilities: {{
      'p6.js_cap': {{
        kind: 'js',
        create: (ctx) => ({{
          invoke: async (arg) => {{
            if (arg === 'boom') {{
              // First fetch dispatches (200 OK -> applied), second fetch is rejected by broker with WASM_BROKER_DENIED!
              await ctx.transport.fetch('{neutral_origin}/api/p6/js', {{
                method: 'POST',
                headers: {{ 'content-type': 'application/json' }},
                body: '{{}}',
              }});
              await ctx.transport.fetch('{neutral_origin}/api/p6/js', {{
                method: 'POST',
                headers: {{ 'content-type': 'application/json' }},
                body: '{{}}',
              }});
              return {{ out: 'unreachable' }};
            }}
            // Pre-dispatch denied attempt (dispatched === false) must still map to denied/refused.
            await ctx.transport.fetch('https://evil.example/blocked', {{ method: 'POST', body: '{{}}' }});
            return {{ out: 'unreachable' }};
          }},
        }}),
      }},
    }},
  }});
  mHost.querySelector('.btn-p6-js-boom').click();
  await waitFor(() => !['idle', 'pending'].includes(mHost.querySelector('.p6-js-out')?.textContent || ''));
  const postDispatchReplayOut = mHost.querySelector('.p6-js-out')?.textContent || '';
  const postDispatchHits = mutHits;

  mHost.querySelector('.btn-p6-js-forbid').click();
  await waitFor(() => !['idle', 'pending'].includes(mHost.querySelector('.p6-js-out')?.textContent || ''));
  const preDispatchDeniedOut = mHost.querySelector('.p6-js-out')?.textContent || '';
  const afterPreDispatchHits = mutHits;
  const mutStats = mH.getStats();
  mH.unmount();
  mHost.remove();

  // --- Pass 7 #4: Wire GET with 320-byte dynamic path segment & 320-byte query param within request_bytes=2048 ---
  let longWireHits = 0;
  let observedPathLen = 0;
  let observedQueryLen = 0;
  const lwHost = document.createElement('div');
  lwHost.hidden = true;
  document.body.appendChild(lwHost);
  const lwH = await mountP7WireLong(lwHost, {{
    config: '/p7-wire-long/manifest.json',
    actorWasm: '/runtime/actor_wasm_runtime.wasm',
    brokerWasm: '/runtime/fetch_broker_wasm.wasm',
    transport: {{
      fetch: async (url, init) => {{
        const u = new URL(String(url), location.href);
        if (u.pathname.startsWith('/api/p7/items/')) {{
          longWireHits += 1;
          const seg = u.pathname.slice('/api/p7/items/'.length);
          observedPathLen = seg.length;
          observedQueryLen = (u.searchParams.get('q') || '').length;
          return new Response(JSON.stringify({{ ok: 'LongWireOK' }}), {{
            status: 200,
            headers: {{ 'content-type': 'application/json' }},
          }});
        }}
        return fetch(url, init);
      }},
    }},
  }});
  lwHost.querySelector('.btn-p7-wire-long').click();
  await waitFor(() => !['idle', 'pending'].includes(lwHost.querySelector('.p7-wire-long-out')?.textContent || ''));
  const longWireOut = lwHost.querySelector('.p7-wire-long-out')?.textContent || '';
  const lwStats = lwH.getStats();
  lwH.unmount();
  lwHost.remove();

  return {{
    finding2: {{
      noChunkOut,
      noChunkFetchHits,
      noChunkWasmCapCalls: ncStats.wasmCapCalls,
      noChunkProtocolErr: ncStats.lastErrors.some((e) => e.code === 'protocol' && String(e.message || '').includes('stream operation requires cap_on_chunk export')),
      jsStagingOut,
      jsChunksOut,
      jsOkOut,
      jsCapCalls: jsStreamStats.jsCapCalls,
      jsStagingBudgetErr: jsStreamStats.lastErrors.some((e) => e.code === 'budget' && String(e.message || '').includes('STREAM_STAGING_EXCEEDED')),
      jsChunksBudgetErr: jsStreamStats.lastErrors.some((e) => e.code === 'budget' && String(e.message || '').includes('STREAM_CHUNKS_EXCEEDED')),
    }},
    finding3: {{
      postDispatchReplayOut,
      postDispatchHits,
      preDispatchDeniedOut,
      afterPreDispatchHits,
      postDispatchUnknownErr: mutStats.lastErrors.some((e) => e.code === 'unknown_completion' && String(e.message || '').includes('WASM_BROKER_DENIED')),
      preDispatchDeniedErr: mutStats.lastErrors.some((e) => e.code === 'denied' && String(e.message || '').includes('WASM_BROKER_DENIED')),
    }},
    finding4: {{
      longWireOut,
      longWireHits,
      observedPathLen,
      observedQueryLen,
      directBrokerCalls: lwStats.directBrokerCalls,
    }},
  }};
}}

async function runPass8LiveChecks() {{
  const waitFor = async (pred, timeoutMs = 4000) => {{
    const t0 = Date.now();
    while (Date.now() - t0 < timeoutMs) {{
      if (pred()) return true;
      await new Promise((r) => setTimeout(r, 15));
    }}
    return false;
  }};
  const encUtf8 = new TextEncoder();

  // --- Pass 8 #1a/#1b: Query over streaming neutral HTTP transport with ok + body_sha256 receipt ---
  let sqMode = 'tamper';
  const sqHost = document.createElement('div');
  sqHost.hidden = true;
  document.body.appendChild(sqHost);
  const sqH = await mountP8StreamQuery(sqHost, {{
    config: '/p8-stream-query/manifest.json',
    transport: {{
      fetch: async (url, init) => {{
        if (String(url).includes('/api/p8/stream-query')) {{
          let chunks;
          if (sqMode === 'tamper') {{
            // Valid first item chunk followed by extra tampered bytes -> full-body SHA-256 FAILS at EOF!
            chunks = ['{{"out":"StreamQueryOK"}}\n', 'tampered-tail\n'];
          }} else if (sqMode === 'staging') {{
            chunks = ['X'.repeat(70)];
          }} else {{
            // Split across 2 bounded chunks whose concatenation matches exact approved body_sha256
            chunks = ['{{"out":"Stream', 'QueryOK"}}\n'];
          }}
          const body = new ReadableStream({{
            start(controller) {{
              for (const c of chunks) controller.enqueue(encUtf8.encode(c));
              controller.close();
            }},
          }});
          return new Response(body, {{ status: 200 }});
        }}
        return fetch(url, init);
      }},
    }},
    capabilities: {{
      'p8.chunk_only_cap': {{ kind: 'wasm', url: '/p8-stream-query/chunk_only_cap.wasm', opId: 0 }},
      'p8.resp_only_cap': {{ kind: 'wasm', url: '/p8-stream-query/resp_only_cap.wasm', opId: 0 }},
    }},
  }});

  sqMode = 'tamper';
  sqHost.querySelector('.btn-p8-chunk-tamper').click();
  await waitFor(() => !['idle', 'pending'].includes(sqHost.querySelector('.p8-chunk-out')?.textContent || ''));
  const chunkTamperOut = sqHost.querySelector('.p8-chunk-out')?.textContent || '';
  const callsAfterChunkTamper = sqH.getStats().wasmCapCalls;
  const chunkTamperProtocolErr = sqH.getStats().lastErrors.some((e) => e.code === 'protocol');

  sqMode = 'ok';
  sqHost.querySelector('.btn-p8-chunk-ok').click();
  await waitFor(() => !['idle', 'pending'].includes(sqHost.querySelector('.p8-chunk-out')?.textContent || ''));
  const chunkOkOut = sqHost.querySelector('.p8-chunk-out')?.textContent || '';

  sqMode = 'tamper';
  sqHost.querySelector('.btn-p8-resp-tamper').click();
  await waitFor(() => !['idle', 'pending'].includes(sqHost.querySelector('.p8-resp-out')?.textContent || ''));
  const respTamperOut = sqHost.querySelector('.p8-resp-out')?.textContent || '';

  sqMode = 'staging';
  sqHost.querySelector('.btn-p8-resp-staging').click();
  await waitFor(() => !['idle', 'pending'].includes(sqHost.querySelector('.p8-resp-out')?.textContent || ''));
  const respStagingOut = sqHost.querySelector('.p8-resp-out')?.textContent || '';

  sqMode = 'ok';
  sqHost.querySelector('.btn-p8-resp-ok').click();
  await waitFor(() => !['idle', 'pending'].includes(sqHost.querySelector('.p8-resp-out')?.textContent || ''));
  const respOkOut = sqHost.querySelector('.p8-resp-out')?.textContent || '';
  const sqStats = sqH.getStats();
  sqH.unmount();
  sqHost.remove();

  // --- Pass 8 #2: Dynamic neutral path parameter capped at provider_path_value_bytes() = 4096 ---
  let slugFetchHits = 0;
  let observedSlugLen = 0;
  const pcHost = document.createElement('div');
  pcHost.hidden = true;
  document.body.appendChild(pcHost);
  const pcH = await mountP8PathCap(pcHost, {{
    config: '/p8-path-cap/manifest.json',
    transport: {{
      fetch: async (url, init) => {{
        const u = new URL(String(url), location.href);
        if (u.pathname.startsWith('/api/p8/slug/')) {{
          slugFetchHits += 1;
          observedSlugLen = u.pathname.slice('/api/p8/slug/'.length).length;
          return new Response('{{"out":"Slug4096OK"}}', {{ status: 200 }});
        }}
        return fetch(url, init);
      }},
    }},
    capabilities: {{
      'p8.slug_4096_cap': {{ kind: 'wasm', url: '/p8-path-cap/slug_4096_cap.wasm', opId: 0 }},
      'p8.slug_4097_cap': {{ kind: 'wasm', url: '/p8-path-cap/slug_4097_cap.wasm', opId: 0 }},
    }},
  }});
  pcHost.querySelector('.btn-p8-slug-4096').click();
  await waitFor(() => !['idle', 'pending'].includes(pcHost.querySelector('.p8-slug-4096-out')?.textContent || ''));
  const slug4096Out = pcHost.querySelector('.p8-slug-4096-out')?.textContent || '';
  const hitsAfter4096 = slugFetchHits;

  pcHost.querySelector('.btn-p8-slug-4097').click();
  await waitFor(() => !['idle', 'pending'].includes(pcHost.querySelector('.p8-slug-4097-out')?.textContent || ''));
  const slug4097Out = pcHost.querySelector('.p8-slug-4097-out')?.textContent || '';
  const hitsAfter4097 = slugFetchHits;
  const pcStats = pcH.getStats();
  pcH.unmount();
  pcHost.remove();

  return {{
    finding1: {{
      chunkTamperOut,
      callsAfterChunkTamper,
      chunkTamperProtocolErr,
      chunkOkOut,
      respTamperOut,
      respStagingOut,
      respOkOut,
      totalWasmCapCalls: sqStats.wasmCapCalls,
      respStagingBudgetErr: sqStats.lastErrors.some((e) => e.code === 'budget' && String(e.message || '').includes('STREAM_STAGING_EXCEEDED')),
    }},
    finding2: {{
      slug4096Out,
      hitsAfter4096,
      observedSlugLen,
      slug4097Out,
      hitsAfter4097,
      blockedAttacks: pcStats.blockedAttacks,
      deniedErr: pcStats.lastErrors.some((e) => e.code === 'denied' && String(e.message || '').includes('broker denied WASM capability request')),
    }},
  }};
}}

globalThis.__REM_HARNESS__ = Object.freeze({{
  p4Handle,
  multiHandle,
  neutralHandle,
  docIsoHandle,
  docIsoOpened,
  runHeaderSpoofAndPinChecks,
  runOver4100BrokerFrames,
  runPass4LiveChecks,
  runPass5LiveChecks,
  runPass6LiveChecks,
  runPass7LiveChecks,
  runPass8LiveChecks,
}});
document.documentElement.dataset.ready = 'true';
"#
    );

    let mut static_files: BTreeMap<String, (&'static str, Vec<u8>)> = BTreeMap::new();
    static_files.insert(
        "/host/page".to_owned(),
        ("text/html; charset=utf-8", host_html.as_bytes().to_vec()),
    );
    static_files.insert(
        "/host/remediation.mjs".to_owned(),
        (
            "text/javascript; charset=utf-8",
            host_mjs.as_bytes().to_vec(),
        ),
    );
    let insert_wir = |files: &mut BTreeMap<String, (&'static str, Vec<u8>)>,
                      prefix: &str,
                      b: &wodget::wasm::WasmBundle| {
        if let Some(app_wir) = &b.app_wir {
            files.insert(
                format!("{prefix}/app.wir"),
                ("application/octet-stream", app_wir.clone()),
            );
        }
        for (name, bytes) in &b.binary_files {
            if name.ends_with(".wir") {
                files.insert(
                    format!("{prefix}/{name}"),
                    ("application/octet-stream", bytes.clone()),
                );
            }
        }
    };
    insert_wir(&mut static_files, "/p4", &p4_bundle);
    static_files.insert(
        "/p4/dom-shell.mjs".to_owned(),
        (
            "text/javascript; charset=utf-8",
            p4_bundle.dom_shell_mjs.as_bytes().to_vec(),
        ),
    );
    static_files.insert(
        "/p4/manifest.json".to_owned(),
        (
            "application/json",
            p4_bundle.manifest_json.as_bytes().to_vec(),
        ),
    );
    insert_wir(&mut static_files, "/multi", &multi_bundle);
    static_files.insert(
        "/multi/dom-shell.mjs".to_owned(),
        (
            "text/javascript; charset=utf-8",
            multi_bundle.dom_shell_mjs.as_bytes().to_vec(),
        ),
    );
    static_files.insert(
        "/multi/manifest.json".to_owned(),
        (
            "application/json",
            multi_bundle.manifest_json.as_bytes().to_vec(),
        ),
    );
    // Nested subpath `/nested/sub/app/` for Finding #5 + #10!
    insert_wir(&mut static_files, "/nested/sub/app", &neutral_bundle);
    static_files.insert(
        "/nested/sub/app/dom-shell.mjs".to_owned(),
        (
            "text/javascript; charset=utf-8",
            neutral_bundle.dom_shell_mjs.as_bytes().to_vec(),
        ),
    );
    static_files.insert(
        "/nested/sub/app/manifest.json".to_owned(),
        (
            "application/json",
            neutral_bundle.manifest_json.as_bytes().to_vec(),
        ),
    );
    static_files.insert(
        "/nested/sub/app/actor_wasm_runtime.wasm".to_owned(),
        ("application/wasm", actor_wasm.clone()),
    );
    static_files.insert(
        "/nested/sub/app/fetch_broker_wasm.wasm".to_owned(),
        ("application/wasm", broker_wasm.clone()),
    );
    static_files.insert(
        "/nested/sub/app/gateway_capability_wasm.wasm".to_owned(),
        ("application/wasm", cap_wasm.clone()),
    );
    insert_wir(&mut static_files, "/doc-iso", &doc_iso_bundle);
    static_files.insert(
        "/doc-iso/dom-shell.mjs".to_owned(),
        (
            "text/javascript; charset=utf-8",
            doc_iso_bundle.dom_shell_mjs.as_bytes().to_vec(),
        ),
    );
    static_files.insert(
        "/doc-iso/manifest.json".to_owned(),
        (
            "application/json",
            doc_iso_bundle.manifest_json.as_bytes().to_vec(),
        ),
    );
    insert_wir(&mut static_files, "/wire-q", &wire_q_bundle);
    static_files.insert(
        "/wire-q/dom-shell.mjs".to_owned(),
        (
            "text/javascript; charset=utf-8",
            wire_q_bundle.dom_shell_mjs.as_bytes().to_vec(),
        ),
    );
    static_files.insert(
        "/wire-q/manifest.json".to_owned(),
        (
            "application/json",
            wire_q_bundle.manifest_json.as_bytes().to_vec(),
        ),
    );
    insert_wir(&mut static_files, "/stream-p4", &stream_p4_bundle);
    static_files.insert(
        "/stream-p4/dom-shell.mjs".to_owned(),
        (
            "text/javascript; charset=utf-8",
            stream_p4_bundle.dom_shell_mjs.as_bytes().to_vec(),
        ),
    );
    static_files.insert(
        "/stream-p4/manifest.json".to_owned(),
        (
            "application/json",
            stream_p4_bundle.manifest_json.as_bytes().to_vec(),
        ),
    );
    static_files.insert(
        "/stream-p4/actor_wasm_runtime.wasm".to_owned(),
        ("application/wasm", actor_wasm.clone()),
    );
    static_files.insert(
        "/stream-p4/fetch_broker_wasm.wasm".to_owned(),
        ("application/wasm", broker_wasm.clone()),
    );
    insert_wir(&mut static_files, "/p5-budget", &p5_budget_bundle);
    static_files.insert(
        "/p5-budget/dom-shell.mjs".to_owned(),
        (
            "text/javascript; charset=utf-8",
            p5_budget_bundle.dom_shell_mjs.as_bytes().to_vec(),
        ),
    );
    static_files.insert(
        "/p5-budget/manifest.json".to_owned(),
        (
            "application/json",
            p5_budget_bundle.manifest_json.as_bytes().to_vec(),
        ),
    );
    static_files.insert(
        "/p5-budget/actor_wasm_runtime.wasm".to_owned(),
        ("application/wasm", actor_wasm.clone()),
    );
    static_files.insert(
        "/p5-budget/fetch_broker_wasm.wasm".to_owned(),
        ("application/wasm", broker_wasm.clone()),
    );
    insert_wir(&mut static_files, "/p5-stream", &p5_stream_bundle);
    static_files.insert(
        "/p5-stream/dom-shell.mjs".to_owned(),
        (
            "text/javascript; charset=utf-8",
            p5_stream_bundle.dom_shell_mjs.as_bytes().to_vec(),
        ),
    );
    static_files.insert(
        "/p5-stream/manifest.json".to_owned(),
        (
            "application/json",
            p5_stream_bundle.manifest_json.as_bytes().to_vec(),
        ),
    );
    static_files.insert(
        "/p5-stream/actor_wasm_runtime.wasm".to_owned(),
        ("application/wasm", actor_wasm.clone()),
    );
    static_files.insert(
        "/p5-stream/fetch_broker_wasm.wasm".to_owned(),
        ("application/wasm", broker_wasm.clone()),
    );
    insert_wir(&mut static_files, "/p5-early-eof", &p5_early_eof_bundle);
    static_files.insert(
        "/p5-early-eof/dom-shell.mjs".to_owned(),
        (
            "text/javascript; charset=utf-8",
            p5_early_eof_bundle.dom_shell_mjs.as_bytes().to_vec(),
        ),
    );
    static_files.insert(
        "/p5-early-eof/manifest.json".to_owned(),
        (
            "application/json",
            p5_early_eof_bundle.manifest_json.as_bytes().to_vec(),
        ),
    );
    static_files.insert(
        "/p5-early-eof/actor_wasm_runtime.wasm".to_owned(),
        ("application/wasm", actor_wasm.clone()),
    );
    static_files.insert(
        "/p5-early-eof/fetch_broker_wasm.wasm".to_owned(),
        ("application/wasm", broker_wasm.clone()),
    );
    static_files.insert(
        "/p5-early-eof/early_eof_cap.wasm".to_owned(),
        ("application/wasm", early_eof_cap_wasm),
    );
    insert_wir(&mut static_files, "/p5-strict-err", &p5_strict_err_bundle);
    static_files.insert(
        "/p5-strict-err/dom-shell.mjs".to_owned(),
        (
            "text/javascript; charset=utf-8",
            p5_strict_err_bundle.dom_shell_mjs.as_bytes().to_vec(),
        ),
    );
    static_files.insert(
        "/p5-strict-err/manifest.json".to_owned(),
        (
            "application/json",
            p5_strict_err_bundle.manifest_json.as_bytes().to_vec(),
        ),
    );
    static_files.insert(
        "/p5-strict-err/actor_wasm_runtime.wasm".to_owned(),
        ("application/wasm", actor_wasm.clone()),
    );
    static_files.insert(
        "/p5-strict-err/fetch_broker_wasm.wasm".to_owned(),
        ("application/wasm", broker_wasm.clone()),
    );
    static_files.insert(
        "/p5-strict-err/malformed_err_cap.wasm".to_owned(),
        ("application/wasm", malformed_err_cap_wasm),
    );
    static_files.insert(
        "/p5-strict-err/codeless_err_cap.wasm".to_owned(),
        ("application/wasm", codeless_err_cap_wasm),
    );
    insert_wir(&mut static_files, "/p6-stream", &p6_stream_bundle);
    static_files.insert(
        "/p6-stream/dom-shell.mjs".to_owned(),
        (
            "text/javascript; charset=utf-8",
            p6_stream_bundle.dom_shell_mjs.as_bytes().to_vec(),
        ),
    );
    static_files.insert(
        "/p6-stream/manifest.json".to_owned(),
        (
            "application/json",
            p6_stream_bundle.manifest_json.as_bytes().to_vec(),
        ),
    );
    static_files.insert(
        "/p6-stream/actor_wasm_runtime.wasm".to_owned(),
        ("application/wasm", actor_wasm.clone()),
    );
    static_files.insert(
        "/p6-stream/fetch_broker_wasm.wasm".to_owned(),
        ("application/wasm", broker_wasm.clone()),
    );
    static_files.insert(
        "/p6-stream/no_on_resp_cap.wasm".to_owned(),
        ("application/wasm", p6_no_on_resp_wasm),
    );
    static_files.insert(
        "/p6-stream/forbid_cap.wasm".to_owned(),
        ("application/wasm", p6_forbid_on_resp_wasm),
    );
    insert_wir(&mut static_files, "/complete-js", &complete_js_bundle);
    static_files.insert(
        "/complete-js/manifest.json".into(),
        (
            "application/json",
            complete_js_bundle.manifest_json.into_bytes(),
        ),
    );
    insert_wir(&mut static_files, "/p6-js", &p6_js_bundle);
    static_files.insert(
        "/p6-js/dom-shell.mjs".to_owned(),
        (
            "text/javascript; charset=utf-8",
            p6_js_bundle.dom_shell_mjs.as_bytes().to_vec(),
        ),
    );
    static_files.insert(
        "/p6-js/manifest.json".to_owned(),
        (
            "application/json",
            p6_js_bundle.manifest_json.as_bytes().to_vec(),
        ),
    );
    static_files.insert(
        "/p6-js/actor_wasm_runtime.wasm".to_owned(),
        ("application/wasm", actor_wasm.clone()),
    );
    static_files.insert(
        "/p6-js/fetch_broker_wasm.wasm".to_owned(),
        ("application/wasm", shared_broker),
    );
    insert_wir(&mut static_files, "/p6-wire", &p6_wire_bundle);
    static_files.insert(
        "/p6-wire/dom-shell.mjs".to_owned(),
        (
            "text/javascript; charset=utf-8",
            p6_wire_bundle.dom_shell_mjs.as_bytes().to_vec(),
        ),
    );
    static_files.insert(
        "/p6-wire/manifest.json".to_owned(),
        (
            "application/json",
            p6_wire_bundle.manifest_json.as_bytes().to_vec(),
        ),
    );
    static_files.insert(
        "/runtime/actor_wasm_runtime.wasm".to_owned(),
        ("application/wasm", actor_wasm.clone()),
    );
    insert_wir(&mut static_files, "/p6-v2", &p6_v2_bundle);
    static_files.insert(
        "/p6-v2/dom-shell.mjs".to_owned(),
        (
            "text/javascript; charset=utf-8",
            p6_v2_bundle.dom_shell_mjs.as_bytes().to_vec(),
        ),
    );
    static_files.insert(
        "/p6-v2/manifest.json".to_owned(),
        (
            "application/json",
            p6_v2_bundle.manifest_json.as_bytes().to_vec(),
        ),
    );
    static_files.insert(
        "/p6-v2/actor_wasm_runtime.wasm".to_owned(),
        ("application/wasm", actor_wasm.clone()),
    );
    static_files.insert(
        "/p6-v2/fetch_broker_wasm.wasm".to_owned(),
        ("application/wasm", broker_wasm.clone()),
    );
    insert_wir(&mut static_files, "/p7-wasm-stream", &p7_wasm_stream_bundle);
    static_files.insert(
        "/p7-wasm-stream/dom-shell.mjs".to_owned(),
        (
            "text/javascript; charset=utf-8",
            p7_wasm_stream_bundle.dom_shell_mjs.as_bytes().to_vec(),
        ),
    );
    static_files.insert(
        "/p7-wasm-stream/manifest.json".to_owned(),
        (
            "application/json",
            p7_wasm_stream_bundle.manifest_json.as_bytes().to_vec(),
        ),
    );
    static_files.insert(
        "/p7-wasm-stream/actor_wasm_runtime.wasm".to_owned(),
        ("application/wasm", actor_wasm.clone()),
    );
    static_files.insert(
        "/p7-wasm-stream/fetch_broker_wasm.wasm".to_owned(),
        ("application/wasm", broker_wasm.clone()),
    );
    static_files.insert(
        "/p7-wasm-stream/no_chunk_cap.wasm".to_owned(),
        ("application/wasm", p7_no_chunk_wasm),
    );
    insert_wir(&mut static_files, "/p7-js-stream", &p7_js_stream_bundle);
    static_files.insert(
        "/p7-js-stream/dom-shell.mjs".to_owned(),
        (
            "text/javascript; charset=utf-8",
            p7_js_stream_bundle.dom_shell_mjs.as_bytes().to_vec(),
        ),
    );
    static_files.insert(
        "/p7-js-stream/manifest.json".to_owned(),
        (
            "application/json",
            p7_js_stream_bundle.manifest_json.as_bytes().to_vec(),
        ),
    );
    static_files.insert(
        "/p7-js-stream/actor_wasm_runtime.wasm".to_owned(),
        ("application/wasm", actor_wasm.clone()),
    );
    static_files.insert(
        "/p7-js-stream/fetch_broker_wasm.wasm".to_owned(),
        ("application/wasm", broker_wasm.clone()),
    );
    insert_wir(&mut static_files, "/p7-wire-long", &p7_wire_long_bundle);
    static_files.insert(
        "/p7-wire-long/dom-shell.mjs".to_owned(),
        (
            "text/javascript; charset=utf-8",
            p7_wire_long_bundle.dom_shell_mjs.as_bytes().to_vec(),
        ),
    );
    static_files.insert(
        "/p7-wire-long/manifest.json".to_owned(),
        (
            "application/json",
            p7_wire_long_bundle.manifest_json.as_bytes().to_vec(),
        ),
    );
    insert_wir(
        &mut static_files,
        "/p8-stream-query",
        &p8_stream_query_bundle,
    );
    static_files.insert(
        "/p8-stream-query/dom-shell.mjs".to_owned(),
        (
            "text/javascript; charset=utf-8",
            p8_stream_query_bundle.dom_shell_mjs.as_bytes().to_vec(),
        ),
    );
    static_files.insert(
        "/p8-stream-query/manifest.json".to_owned(),
        (
            "application/json",
            p8_stream_query_bundle.manifest_json.as_bytes().to_vec(),
        ),
    );
    static_files.insert(
        "/p8-stream-query/actor_wasm_runtime.wasm".to_owned(),
        ("application/wasm", actor_wasm.clone()),
    );
    static_files.insert(
        "/p8-stream-query/fetch_broker_wasm.wasm".to_owned(),
        ("application/wasm", broker_wasm.clone()),
    );
    static_files.insert(
        "/p8-stream-query/chunk_only_cap.wasm".to_owned(),
        ("application/wasm", p8_chunk_only_wasm),
    );
    static_files.insert(
        "/p8-stream-query/resp_only_cap.wasm".to_owned(),
        ("application/wasm", p8_resp_only_wasm),
    );
    insert_wir(&mut static_files, "/p8-path-cap", &p8_path_cap_bundle);
    static_files.insert(
        "/p8-path-cap/dom-shell.mjs".to_owned(),
        (
            "text/javascript; charset=utf-8",
            p8_path_cap_bundle.dom_shell_mjs.as_bytes().to_vec(),
        ),
    );
    static_files.insert(
        "/p8-path-cap/manifest.json".to_owned(),
        (
            "application/json",
            p8_path_cap_bundle.manifest_json.as_bytes().to_vec(),
        ),
    );
    static_files.insert(
        "/p8-path-cap/actor_wasm_runtime.wasm".to_owned(),
        ("application/wasm", actor_wasm.clone()),
    );
    static_files.insert(
        "/p8-path-cap/fetch_broker_wasm.wasm".to_owned(),
        ("application/wasm", broker_wasm.clone()),
    );
    static_files.insert(
        "/p8-path-cap/slug_4096_cap.wasm".to_owned(),
        ("application/wasm", p8_slug_4096_wasm),
    );
    static_files.insert(
        "/p8-path-cap/slug_4097_cap.wasm".to_owned(),
        ("application/wasm", p8_slug_4097_wasm),
    );
    static_files.insert(
        "/p5-strict-err/explicit_unavail_cap.wasm".to_owned(),
        ("application/wasm", explicit_unavail_cap_wasm),
    );
    static_files.insert(
        "/runtime/actor_wasm_runtime.wasm".to_owned(),
        ("application/wasm", actor_wasm),
    );
    static_files.insert(
        "/runtime/fetch_broker_wasm.wasm".to_owned(),
        ("application/wasm", broker_wasm),
    );

    let rem_state = Arc::new(RemServer {
        static_files,
        company_name: Mutex::new("Initial Wire Co".to_owned()),
        get_records: Mutex::new(Vec::new()),
        patch_records: Mutex::new(Vec::new()),
        patch_mode: AtomicUsize::new(0),
        create_mode: AtomicUsize::new(0),
        doc_call_count: AtomicUsize::new(0),
        write_hits: AtomicUsize::new(0),
        write_mode: AtomicUsize::new(0),
        commit_v2_mode: AtomicUsize::new(0),
        commit_v2_hits: AtomicUsize::new(0),
        search_valid_hits: AtomicUsize::new(0),
        search_spoof_hits: AtomicUsize::new(0),
        redirect_target_hits: AtomicUsize::new(0),
        slow_hits: AtomicUsize::new(0),
        release_slow: AtomicBool::new(false),
        app_notes_hits: AtomicUsize::new(0),
        unauthorized_hits: AtomicUsize::new(0),
    });

    let listener = app_listener;
    let stop_rem = Arc::new(AtomicBool::new(false));
    let stop_rem_bg = stop_rem.clone();
    let state_bg = rem_state.clone();
    let rem_thread = thread::spawn(move || {
        while !stop_rem_bg.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let st = state_bg.clone();
                    thread::spawn(move || {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                        let mut buf = Vec::new();
                        let mut tmp = [0u8; 4096];
                        let header_end;
                        loop {
                            match stream.read(&mut tmp) {
                                Ok(0) | Err(_) => return,
                                Ok(n) => {
                                    buf.extend_from_slice(&tmp[..n]);
                                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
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
                        let raw_target = parts.next().unwrap_or("/").to_owned();
                        let path = raw_target.split('?').next().unwrap_or("/").to_owned();
                        let mut content_len = 0usize;
                        let mut had_ct = false;
                        for line in lines {
                            if let Some((k, v)) = line.split_once(':') {
                                if k.eq_ignore_ascii_case("content-length") {
                                    content_len = v.trim().parse().unwrap_or(0);
                                } else if k.eq_ignore_ascii_case("content-type") {
                                    had_ct = true;
                                }
                            }
                        }
                        while buf.len() < header_end + content_len {
                            match stream.read(&mut tmp) {
                                Ok(0) | Err(_) => break,
                                Ok(n) => buf.extend_from_slice(&tmp[..n]),
                            }
                        }
                        let body = &buf[header_end..(header_end + content_len).min(buf.len())];

                        if method == "GET"
                            && path == "/api/companies/00000000-0000-4000-8000-000000000001"
                        {
                            st.get_records
                                .lock()
                                .unwrap()
                                .push((path.clone(), body.len(), had_ct));
                            let name = st.company_name.lock().unwrap().clone();
                            let payload = serde_json::to_vec(&json!({
                                "id": "00000000-0000-4000-8000-000000000001",
                                "name": name,
                                "domain_name": null,
                                "employees": 42,
                                "annual_recurring_revenue": "1200.00",
                                "address": null,
                                "linkedin_url": null,
                                "ideal_customer_profile": true,
                                "account_owner_id": null,
                                "created_by": "seed",
                                "created_at": "2026-01-01T00:00:00Z"
                            }))
                            .unwrap();
                            write_http(&mut stream, 200, "application/json", &payload);
                            return;
                        }
                        if method == "PATCH"
                            && path == "/api/companies/00000000-0000-4000-8000-000000000001"
                        {
                            let body_str = String::from_utf8_lossy(body).into_owned();
                            st.patch_records
                                .lock()
                                .unwrap()
                                .push((path.clone(), body_str.clone()));
                            if st.patch_mode.load(Ordering::SeqCst) == 1 {
                                let hdr = "HTTP/1.1 500 Internal Server Error\r\nContent-Type: application/json\r\nContent-Length: 16\r\nConnection: close\r\n\r\n{\"error\":\"boom\"}";
                                let _ = stream.write_all(hdr.as_bytes());
                                return;
                            }
                            if let Ok(v) = serde_json::from_str::<Value>(&body_str)
                                && let Some(n) = v["name"].as_str()
                            {
                                *st.company_name.lock().unwrap() = n.to_owned();
                            }
                            let payload = br#"{"id":"00000000-0000-4000-8000-000000000001"}"#;
                            write_http(&mut stream, 200, "application/json", payload);
                            return;
                        }
                        if method == "POST" && path == "/demo-api/create_company" {
                            if st.create_mode.load(Ordering::SeqCst) == 0 {
                                write_http(
                                    &mut stream,
                                    403,
                                    "application/json",
                                    br#"{"error":"forbidden"}"#,
                                );
                            } else {
                                let hdr = "HTTP/1.1 500 Internal Server Error\r\nContent-Type: application/json\r\nContent-Length: 16\r\nConnection: close\r\n\r\n{\"error\":\"boom\"}";
                                let _ = stream.write_all(hdr.as_bytes());
                            }
                            return;
                        }
                        if method == "POST" && path == "/api/rem/doc" {
                            let n = st.doc_call_count.fetch_add(1, Ordering::SeqCst) + 1;
                            if n == 1 {
                                // Malformed JSON
                                write_http(
                                    &mut stream,
                                    200,
                                    "application/json",
                                    b"{not-valid-json",
                                );
                            } else if n == 2 {
                                // Wrong schema shape (missing id/title)
                                write_http(
                                    &mut stream,
                                    200,
                                    "application/json",
                                    br#"{"wrong":123}"#,
                                );
                            } else {
                                write_http(
                                    &mut stream,
                                    200,
                                    "application/json",
                                    format!(
                                        r#"{{"id":"d1","title":"Valid Doc #{n}","seq":9007199254740993}}"#
                                    )
                                    .as_bytes(),
                                );
                            }
                            return;
                        }
                        if method == "GET" && path == "/api/rem/search" {
                            let query = raw_target.split_once('?').map(|(_, q)| q).unwrap_or("");
                            if query == "q=alpha" {
                                st.search_valid_hits.fetch_add(1, Ordering::SeqCst);
                                write_http(
                                    &mut stream,
                                    200,
                                    "application/json",
                                    br#"{"found":"Found:alpha"}"#,
                                );
                            } else {
                                st.search_spoof_hits.fetch_add(1, Ordering::SeqCst);
                                write_http(
                                    &mut stream,
                                    403,
                                    "application/json",
                                    br#"{"error":"spoofed-query"}"#,
                                );
                            }
                            return;
                        }
                        if method == "POST" && path == "/api/rem/write" {
                            st.write_hits.fetch_add(1, Ordering::SeqCst);
                            match st.write_mode.load(Ordering::SeqCst) {
                                1 => {
                                    // Malformed JSON on 200 OK dispatched mutation -> Outcome::Unknown!
                                    write_http(
                                        &mut stream,
                                        200,
                                        "application/json",
                                        b"{not-valid-json",
                                    );
                                }
                                2 => {
                                    // Wrong-schema JSON on 200 OK dispatched mutation -> Outcome::Unknown!
                                    write_http(
                                        &mut stream,
                                        200,
                                        "application/json",
                                        br#"{"wrong":123}"#,
                                    );
                                }
                                _ => {
                                    write_http(
                                        &mut stream,
                                        200,
                                        "application/json",
                                        br#"{"ok":true}"#,
                                    );
                                }
                            }
                            return;
                        }
                        if method == "PATCH" && path == "/api/rem/commit-v2" {
                            st.commit_v2_hits.fetch_add(1, Ordering::SeqCst);
                            if st.commit_v2_mode.load(Ordering::SeqCst) == 0 {
                                // Exact 64-bit integer > 2^53 via Wire v2 raw receipt!
                                write_http(
                                    &mut stream,
                                    200,
                                    "application/json",
                                    br#"{"seq":9007199254740993}"#,
                                );
                            } else {
                                // Duplicate JSON keys on dispatched Wire v2 mutation -> Outcome::Unknown!
                                write_http(
                                    &mut stream,
                                    200,
                                    "application/json",
                                    br#"{"seq":1,"seq":9007199254740993}"#,
                                );
                            }
                            return;
                        }
                        if method == "POST" && path == "/api/rem/shared-doc" {
                            let doc_payload = serde_json::to_vec(&json!([{
                                "id": "shared-1",
                                "label": "Beta Link",
                                "href": "https://beta.example.test/secret"
                            }]))
                            .unwrap();
                            write_http(&mut stream, 200, "application/json", &doc_payload);
                            return;
                        }
                        if method == "POST" && path == "/api/rem/redirect" {
                            let hdr = "HTTP/1.1 302 Found\r\nLocation: /api/rem/redirect-target\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                            let _ = stream.write_all(hdr.as_bytes());
                            return;
                        }
                        if path == "/api/rem/redirect-target" {
                            st.redirect_target_hits.fetch_add(1, Ordering::SeqCst);
                            write_http(
                                &mut stream,
                                200,
                                "application/json",
                                br#"{"id":"x","title":"STOLEN"}"#,
                            );
                            return;
                        }
                        if method == "POST" && path == "/api/rem/slow" {
                            let hit = st.slow_hits.fetch_add(1, Ordering::SeqCst) + 1;
                            if hit == 1 {
                                let t0 = Instant::now();
                                while !st.release_slow.load(Ordering::SeqCst)
                                    && t0.elapsed() < Duration::from_secs(8)
                                {
                                    thread::sleep(Duration::from_millis(15));
                                }
                                write_http(
                                    &mut stream,
                                    200,
                                    "application/json",
                                    br#"{"label":"STALE_LATE_RESPONSE"}"#,
                                );
                            } else {
                                write_http(
                                    &mut stream,
                                    200,
                                    "application/json",
                                    br#"{"label":"FRESH_REMOUNT_VALUE"}"#,
                                );
                            }
                            return;
                        }
                        if method == "GET" && path == "/api/rem/notes" {
                            // App Server MUST NEVER receive `/api/rem/notes`; Bundle C approves ONLY api_origin!
                            st.app_notes_hits.fetch_add(1, Ordering::SeqCst);
                            write_http(
                                &mut stream,
                                403,
                                "application/json",
                                br#"{"error":"wrong-origin-app-server"}"#,
                            );
                            return;
                        }
                        if let Some((mime, bytes)) = st.static_files.get(&path) {
                            write_http(&mut stream, 200, mime, bytes);
                            return;
                        }
                        if path != "/favicon.ico" {
                            st.unauthorized_hits.fetch_add(1, Ordering::SeqCst);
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
                Err(_) => break,
            }
        }
    });

    let origin = format!("http://127.0.0.1:{}", rem_addr.port());
    let browser_bin = find_browser();
    let work_dir = unique_temp_dir("cdp-rem10");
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
    let test_res = (|| -> Result<(), Box<dyn std::error::Error>> {
        let mut cdp = CdpClient::connect_when_ready(&active_port_file, Duration::from_secs(15))?;
        cdp.call("Runtime.enable", json!({}))?;
        cdp.call(
            "Emulation.setFocusEmulationEnabled",
            json!({ "enabled": true }),
        )?;
        cdp.call(
            "Page.navigate",
            json!({ "url": format!("{origin}/host/page") }),
        )?;
        wait_until(
            &mut cdp,
            "document.documentElement.dataset.ready === 'true'",
            "remediation host page did not become ready",
        )?;

        // --- Finding #3 (Wire GET bodyless + PATCH `changes` body projection) ---
        wait_until(
            &mut cdp,
            "document.querySelector('#p4-root .name')?.value === 'Initial Wire Co' && document.querySelector('#p4-root .status')?.textContent === 'Ready'",
            "p4-company Wire GET did not load company",
        )?;
        {
            let gets = rem_state.get_records.lock().unwrap();
            assert!(!gets.is_empty(), "expected Wire GET hit");
            assert_eq!(gets[0].1, 0, "Wire GET must send 0-byte body");
            assert!(!gets[0].2, "Wire GET must NOT send Content-Type header");
        }
        cdp.eval_json(
            r#"(() => {
              const inp = document.querySelector('#p4-root .name');
              inp.value = 'Edited Wire Co';
              inp.dispatchEvent(new Event('input', { bubbles: true }));
              document.querySelector('#p4-root .save').click();
              return true;
            })()"#,
        )?;
        wait_until(
            &mut cdp,
            "document.querySelector('#p4-root .status')?.textContent === 'Saved. Newer edits are preserved.'",
            "p4-company Wire PATCH did not save and refresh",
        )?;
        {
            let patches = rem_state.patch_records.lock().unwrap();
            assert_eq!(patches.len(), 1);
            let body_val: Value = serde_json::from_str(&patches[0].1)?;
            assert_eq!(
                body_val,
                json!({ "name": "Edited Wire Co" }),
                "Wire PATCH must project ONLY `changes` patch body, got {body_val}"
            );
        }

        // --- Finding #4 (Dispatched mutation -> Outcome::Unknown on 500 vs Outcome::Failed on 403) ---
        rem_state.patch_mode.store(1, Ordering::SeqCst);
        cdp.eval_json(
            r#"(() => {
              const inp = document.querySelector('#p4-root .name');
              inp.value = 'Uncertain Wire Co';
              inp.dispatchEvent(new Event('input', { bubbles: true }));
              document.querySelector('#p4-root .save').click();
              return true;
            })()"#,
        )?;
        wait_until(
            &mut cdp,
            "document.querySelector('#p4-root .status')?.textContent === 'Write unconfirmed. Reconcile before retrying.' && document.querySelector('#p4-root .save')?.disabled === true",
            "dispatched Wire PATCH 500 did not settle as Outcome::Unknown",
        )?;
        // JSON mutation: 403 refusal -> Failed, 500 -> Unknown!
        rem_state.create_mode.store(0, Ordering::SeqCst);
        cdp.eval_json(
            r#"(() => {
              const inp = document.querySelector('#p4-root .create-name');
              inp.value = 'New Co';
              inp.dispatchEvent(new Event('input', { bubbles: true }));
              document.querySelector('#p4-root .create').click();
              return true;
            })()"#,
        )?;
        wait_until(
            &mut cdp,
            "document.querySelector('#p4-root .status')?.textContent === 'Create failed.'",
            "HTTP 403 mutation refusal did not settle as Outcome::Failed",
        )?;
        rem_state.create_mode.store(1, Ordering::SeqCst);
        cdp.eval_json("document.querySelector('#p4-root .create').click(); true")?;
        wait_until(
            &mut cdp,
            "document.querySelector('#p4-root .status')?.textContent === 'Create unconfirmed; do not retry automatically.'",
            "HTTP 500 JSON mutation did not settle as Outcome::Unknown",
        )?;

        // --- Findings #5, #10 & Pass 2 #1 (Two distinct origins: ONLY API Server receives request!) ---
        wait_until(
            &mut cdp,
            "document.querySelector('#neutral-root .neutral-note')?.textContent === 'Confined Neutral Subpath OK'",
            "Transport::Neutral subpath bundle did not fetch approved third-party API origin and render via confined WASM cap",
        )?;
        assert!(
            api_notes_hits.load(Ordering::SeqCst) >= 1,
            "approved third-party API server did not receive /api/rem/notes"
        );
        assert_eq!(
            rem_state.app_notes_hits.load(Ordering::SeqCst),
            0,
            "app server received /api/rem/notes despite approving ONLY the distinct API server!"
        );
        assert_eq!(
            api_unauthorized_hits.load(Ordering::SeqCst),
            0,
            "unexpected unauthorized hit on API server!"
        );
        // Pass 2 #5: Oversized response (>128 B `response_bytes`) rejected by bounded streaming read!
        api_oversize_mode.store(true, Ordering::SeqCst);
        cdp.eval_json(
            "document.querySelector('#neutral-root .btn-neutral-refresh').click(); true",
        )?;
        wait_until(
            &mut cdp,
            "document.querySelector('#neutral-root .neutral-status')?.textContent === 'error'",
            "oversized response exceeding response_bytes was not rejected by bounded streaming read",
        )?;
        assert!(
            api_oversize_hits.load(Ordering::SeqCst) >= 1,
            "expected API server to serve oversized response probe"
        );
        let neutral_text =
            cdp.eval_json("document.querySelector('#neutral-root')?.textContent || ''")?;
        assert!(
            !neutral_text
                .as_str()
                .unwrap_or("")
                .contains("OVERSIZED_XXXX"),
            "oversized response payload must never be delivered to actor: {neutral_text}"
        );
        api_oversize_mode.store(false, Ordering::SeqCst);

        // --- Pass 2 #9 (Unapproved external-link href NEVER installed in DOM) ---
        let ext_links = cdp.eval_json(
            r#"(() => ({
              goodHref: document.querySelector('#multi-root .ext-good')?.getAttribute('href'),
              badHasHref: document.querySelector('#multi-root .ext-bad')?.hasAttribute('href'),
              badHref: document.querySelector('#multi-root .ext-bad')?.getAttribute('href'),
            }))()"#,
        )?;
        assert_eq!(
            ext_links["goodHref"].as_str(),
            Some("https://docs.example.test/ok"),
            "approved external link href missing: {ext_links}"
        );
        assert_eq!(
            ext_links["badHasHref"].as_bool(),
            Some(false),
            "unapproved external link href was installed in DOM: {ext_links}"
        );

        // --- Pass 2 #5 (Legitimate Wire GET query param `q=alpha` succeeds live) ---
        wait_until(
            &mut cdp,
            "document.querySelector('#multi-root .search-out')?.textContent === 'Found:alpha'",
            "legitimate Wire GET query param q=alpha did not succeed",
        )?;
        assert!(
            rem_state.search_valid_hits.load(Ordering::SeqCst) >= 1,
            "expected valid Wire GET /api/rem/search?q=alpha hit"
        );

        // --- Finding #6 & Pass 2 #8 (Malformed + wrong-shape settle cleanly; exact 64-bit integer verbatim!) ---
        wait_until(
            &mut cdp,
            "document.querySelector('#multi-root .doc-status')?.textContent === 'error'",
            "malformed JSON response did not settle cleanly to error",
        )?;
        assert_eq!(rem_state.doc_call_count.load(Ordering::SeqCst), 1);
        cdp.eval_json("document.querySelector('#multi-root .btn-reload-doc').click(); true")?;
        wait_until(
            &mut cdp,
            "document.querySelector('#multi-root .doc-status')?.textContent === 'error' && document.querySelector('#multi-root .doc-title')?.textContent === 'none'",
            "wrong-shape JSON response did not settle cleanly via WIR v5 schema check",
        )?;
        // Wait for doc_call_count to reach 2 before clicking reload a third time.
        let t0 = Instant::now();
        while rem_state.doc_call_count.load(Ordering::SeqCst) < 2
            && t0.elapsed() < Duration::from_secs(3)
        {
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(rem_state.doc_call_count.load(Ordering::SeqCst), 2);
        cdp.eval_json("document.querySelector('#multi-root .btn-reload-doc').click(); true")?;
        wait_until(
            &mut cdp,
            "document.querySelector('#multi-root .doc-status')?.textContent === 'ready' && document.querySelector('#multi-root .doc-title')?.textContent === 'Valid Doc #3' && document.querySelector('#multi-root .doc-seq')?.textContent === '9007199254740993'",
            "valid retry did not recover cleanly or 64-bit integer 9007199254740993 was rounded",
        )?;

        // --- Finding #1 (`redirect: 'error'` + 2-field header-name binding) & #5 Negative Pins ---
        cdp.eval_json("document.querySelector('#multi-root .btn-redir').click(); true")?;
        wait_until(
            &mut cdp,
            "document.querySelector('#multi-root .redir-status')?.textContent === 'blocked'",
            "302 redirect was not blocked by redirect: 'error'",
        )?;
        assert_eq!(
            rem_state.redirect_target_hits.load(Ordering::SeqCst),
            0,
            "fetch followed 302 redirect despite redirect: 'error'!"
        );
        let checks = cdp.eval_promise("window.__REM_HARNESS__.runHeaderSpoofAndPinChecks()")?;
        assert_eq!(
            checks["headerSpoofDenied"].as_bool(),
            Some(true),
            "spoofed header name was not denied by broker: {checks}"
        );
        assert_eq!(
            checks["schemeRelDenied"].as_bool(),
            Some(true),
            "scheme-relative //evil.com URL was not denied by broker: {checks}"
        );
        assert_eq!(
            checks["querySpoofDenied"].as_bool(),
            Some(true),
            "spoofed query param ?evil=alpha was not denied by 2-field CHANNEL_QUERY: {checks}"
        );
        assert_eq!(
            rem_state.search_spoof_hits.load(Ordering::SeqCst),
            0,
            "spoofed query param ?evil=alpha reached server!"
        );
        assert_eq!(
            checks["missingConfinedWasmDenied"].as_bool(),
            Some(true),
            "omitted confined_wasm capability must fail closed without direct fetch fallback: {checks}"
        );
        assert_eq!(
            checks["wrongKindConfinedWasmDenied"].as_bool(),
            Some(true),
            "wrong-kind (js) confined_wasm capability must fail closed without direct fetch fallback: {checks}"
        );
        assert_eq!(
            checks["tamperDigestRejected"].as_bool(),
            Some(true),
            "tampered WASM with lying expectedDigest was not rejected by manifest pin: {checks}"
        );
        assert_eq!(
            checks["widenImportRejected"].as_bool(),
            Some(true),
            "widened allowedImports was not rejected by manifest pin: {checks}"
        );
        assert_eq!(
            checks["confinedAdapterDenied"].as_bool(),
            Some(true),
            "Pass 3 #4: confined_adapter must fail closed without invoking create(ctx): {checks}"
        );
        assert_eq!(
            checks["snapshotResistsToctou"].as_bool(),
            Some(true),
            "Pass 3 #7: verifyWasmCapability private snapshot did not resist concurrent spec.bytes mutation: {checks}"
        );

        // --- Pass 3 #1: Required neutral query key missing/null rejected before broker Issue; present empty "" preserved as `?q=` ---
        cdp.eval_json("document.querySelector('#neutral-root .btn-search-null').click(); true")?;
        wait_until(
            &mut cdp,
            "document.querySelector('#neutral-root .search-null-status')?.textContent === 'rejected'",
            "Pass 3 #1: missing/null required neutral query key was not rejected",
        )?;
        assert!(
            api_search_targets.lock().unwrap().is_empty(),
            "Pass 3 #1: missing/null required neutral query key must be rejected BEFORE broker Issue (0 server hits)"
        );
        cdp.eval_json("document.querySelector('#neutral-root .btn-search-empty').click(); true")?;
        wait_until(
            &mut cdp,
            "document.querySelector('#neutral-root .search-empty-out')?.textContent === 'EmptyQueryPreserved'",
            "Pass 3 #1: present empty required neutral query key did not succeed",
        )?;
        {
            let targets = api_search_targets.lock().unwrap();
            assert_eq!(
                targets.as_slice(),
                &["/api/rem/notes/search?q=".to_owned()],
                "Pass 3 #1: present empty query value must preserve `?q=` in URL"
            );
        }

        // --- Pass 3 #2: Neutral response evaluator (unmatched status/header => Unknown, NOT safe refusal) + deadline_ms abort ---
        api_mut_mode.store(0, Ordering::SeqCst);
        cdp.eval_json("document.querySelector('#neutral-root .btn-neutral-mutate').click(); true")?;
        wait_until(
            &mut cdp,
            "document.querySelector('#neutral-root .neutral-mut-status')?.textContent === 'mut_unknown'",
            "Pass 3 #2a: unmatched 403 header on dispatched neutral mutation must settle as Outcome::Unknown (NOT safe refusal)",
        )?;
        api_mut_mode.store(1, Ordering::SeqCst);
        cdp.eval_json("document.querySelector('#neutral-root .btn-neutral-mutate').click(); true")?;
        wait_until(
            &mut cdp,
            "document.querySelector('#neutral-root .neutral-mut-status')?.textContent === 'mut_failed'",
            "Pass 3 #2b: matched 403 x-app-refused header did not settle as not_applied / Outcome::Failed",
        )?;
        api_mut_mode.store(2, Ordering::SeqCst);
        cdp.eval_json("document.querySelector('#neutral-root .btn-neutral-mutate').click(); true")?;
        wait_until(
            &mut cdp,
            "document.querySelector('#neutral-root .neutral-mut-status')?.textContent === 'mut_unknown'",
            "Pass 3 #2c: unmatched 200 header on dispatched neutral mutation must settle as Outcome::Unknown",
        )?;
        // First reset status via matched 200 (mode 4), then test deadline_ms (250ms) timeout abort (mode 3)!
        api_mut_mode.store(4, Ordering::SeqCst);
        cdp.eval_json("document.querySelector('#neutral-root .btn-neutral-mutate').click(); true")?;
        wait_until(
            &mut cdp,
            "document.querySelector('#neutral-root .neutral-mut-status')?.textContent === 'mut_ok:MutatedOK'",
            "Pass 3 #2d: matched 200 x-app-applied header did not succeed",
        )?;
        api_mut_mode.store(3, Ordering::SeqCst);
        let t_deadline = Instant::now();
        cdp.eval_json("document.querySelector('#neutral-root .btn-neutral-mutate').click(); true")?;
        wait_until(
            &mut cdp,
            "document.querySelector('#neutral-root .neutral-mut-status')?.textContent === 'mut_unknown'",
            "Pass 3 #2e: neutral mutation exceeding deadline_ms (250ms) did not abort as Outcome::Unknown",
        )?;
        assert!(
            t_deadline.elapsed() < Duration::from_millis(650),
            "Pass 3 #2e: deadline_ms abort took too long ({:?}), expected abort before 750ms server delay",
            t_deadline.elapsed()
        );
        // Pass 4 #5a: Matched HTTP 409 status + header + body_sha256 for a `not_applied` rule
        // expecting `failed(denied)`, while gateway_capability_wasm actually returns `failed(conflict)`:
        // typed completion mismatch MUST settle as Outcome::Unknown (NOT safe refusal)!
        api_mut_mode.store(4, Ordering::SeqCst);
        cdp.eval_json("document.querySelector('#neutral-root .btn-neutral-mutate').click(); true")?;
        wait_until(
            &mut cdp,
            "document.querySelector('#neutral-root .neutral-mut-status')?.textContent === 'mut_ok:MutatedOK'",
            "Pass 4 #5a setup: reset mut_status to mut_ok before 409 mismatch test",
        )?;
        api_mut_mode.store(5, Ordering::SeqCst);
        cdp.eval_json("document.querySelector('#neutral-root .btn-neutral-mutate').click(); true")?;
        wait_until(
            &mut cdp,
            "document.querySelector('#neutral-root .neutral-mut-status')?.textContent === 'mut_unknown'",
            "Pass 4 #5a: HTTP 409 with matching body_sha256/header but mismatched cap_on_response failure code must settle as Outcome::Unknown",
        )?;
        assert!(api_mut_hits.load(Ordering::SeqCst) >= 7);

        // --- Pass 3 #3: Actor-scoped document link isolation (actor_a cannot open actor_b's external_open domain) ---
        wait_until(
            &mut cdp,
            "(document.querySelector('#doc-iso-root .reader-a')?.textContent || '').includes('Beta Link') && document.querySelector('#doc-iso-root .reader-b a')?.getAttribute('href') === 'https://beta.example.test/secret'",
            "Pass 3 #3: actor-scoped document readers did not mount with isolated link policies",
        )?;
        let doc_iso_check = cdp.eval_json(
            r#"(() => {
              const aLinks = Array.from(document.querySelectorAll('#doc-iso-root .reader-a a')).map((a) => a.getAttribute('href'));
              const bLink = document.querySelector('#doc-iso-root .reader-b a');
              const bHref = bLink ? bLink.getAttribute('href') : null;
              if (bLink) bLink.click();
              return { aLinks, bHref };
            })()"#,
        )?;
        assert_eq!(
            doc_iso_check["aLinks"].as_array().map(|a| a.len()),
            Some(0),
            "Pass 3 #3: actor_a must NOT render actor_b's beta.example.test link as an anchor: {doc_iso_check}"
        );
        assert_eq!(
            doc_iso_check["bHref"].as_str(),
            Some("https://beta.example.test/secret"),
            "Pass 3 #3: actor_b must render its own allowed beta.example.test link: {doc_iso_check}"
        );
        wait_until(
            &mut cdp,
            "window.__REM_HARNESS__.docIsoOpened.length === 1 && window.__REM_HARNESS__.docIsoOpened[0] === 'https://beta.example.test/secret'",
            "Pass 3 #3: clicking actor_b's allowed document link did not invoke externalOpen",
        )?;

        // --- Pass 3 #5: Wire v2 raw receipt via actor_deliver_tagged_response preserves 9007199254740993 & rejects duplicate keys as Unknown ---
        rem_state.commit_v2_mode.store(0, Ordering::SeqCst);
        cdp.eval_json("document.querySelector('#multi-root .btn-commit-v2').click(); true")?;
        wait_until(
            &mut cdp,
            "document.querySelector('#multi-root .commit-status')?.textContent === 'applied:9007199254740993'",
            "Pass 3 #5a: Wire v2 raw receipt did not preserve exact 64-bit integer 9007199254740993",
        )?;
        rem_state.commit_v2_mode.store(1, Ordering::SeqCst);
        cdp.eval_json("document.querySelector('#multi-root .btn-commit-v2').click(); true")?;
        wait_until(
            &mut cdp,
            "document.querySelector('#multi-root .commit-status')?.textContent === 'commit_unknown'",
            "Pass 3 #5b: Wire v2 duplicate JSON keys on dispatched mutation did not settle as Outcome::Unknown",
        )?;
        assert_eq!(rem_state.commit_v2_hits.load(Ordering::SeqCst), 2);

        // --- Pass 3 #6: Actor-scoped preferences isolate reader vs editor storage keys and enforce max_bytes ---
        cdp.eval_json(
            "document.querySelector('#multi-root .btn-reader-pref-write').click(); true",
        )?;
        wait_until(
            &mut cdp,
            "document.querySelector('#multi-root .reader-pref-val')?.textContent === 'alpha'",
            "Pass 3 #6a: reader actor preference_write did not persist 'alpha'",
        )?;
        cdp.eval_json("document.querySelector('#multi-root .btn-editor-pref-read').click(); true")?;
        wait_until(
            &mut cdp,
            "document.querySelector('#multi-root .editor-pref-val')?.textContent === 'empty'",
            "Pass 3 #6b: editor actor saw reader actor's scoped preference!",
        )?;
        cdp.eval_json(
            "document.querySelector('#multi-root .btn-editor-pref-write').click(); true",
        )?;
        wait_until(
            &mut cdp,
            "document.querySelector('#multi-root .editor-pref-val')?.textContent === 'beta'",
            "Pass 3 #6c: editor actor preference_write did not persist 'beta'",
        )?;
        cdp.eval_json("document.querySelector('#multi-root .btn-reader-pref-big').click(); true")?;
        wait_until(
            &mut cdp,
            "document.querySelector('#multi-root .reader-pref-err')?.textContent === 'budget_rejected'",
            "Pass 3 #6d: preference_write exceeding max_bytes (24 B) was not rejected",
        )?;
        cdp.eval_json("document.querySelector('#multi-root .btn-reader-pref-read').click(); true")?;
        wait_until(
            &mut cdp,
            "document.querySelector('#multi-root .reader-pref-val')?.textContent === 'alpha'",
            "Pass 3 #6e: reader actor preference was overwritten by editor or oversized write",
        )?;

        // --- Finding #2 & Pass 2 #7 (Per-actor broker grants + dispatched mutation malformed/wrong-schema 200 => Outcome::Unknown) ---
        cdp.eval_json("document.querySelector('#multi-root .btn-editor-save').click(); true")?;
        wait_until(
            &mut cdp,
            "document.querySelector('#multi-root .editor-status')?.textContent === 'editor_saved'",
            "editor actor could not execute its own write_doc grant",
        )?;
        assert_eq!(rem_state.write_hits.load(Ordering::SeqCst), 1);
        // Pass 2 #7a: Malformed JSON on 200 OK dispatched mutation MUST settle as Outcome::Unknown (NOT Failed)!
        rem_state.write_mode.store(1, Ordering::SeqCst);
        cdp.eval_json("document.querySelector('#multi-root .btn-editor-save').click(); true")?;
        wait_until(
            &mut cdp,
            "document.querySelector('#multi-root .editor-status')?.textContent === 'editor_unknown'",
            "malformed 200 JSON on dispatched mutation did not settle as Outcome::Unknown",
        )?;
        assert_eq!(rem_state.write_hits.load(Ordering::SeqCst), 2);
        // Reset back to saved, then test Pass 2 #7b: wrong-schema 200 OK on dispatched mutation => Outcome::Unknown!
        rem_state.write_mode.store(0, Ordering::SeqCst);
        cdp.eval_json("document.querySelector('#multi-root .btn-editor-save').click(); true")?;
        wait_until(
            &mut cdp,
            "document.querySelector('#multi-root .editor-status')?.textContent === 'editor_saved'",
            "valid write_doc after unknown did not succeed",
        )?;
        rem_state.write_mode.store(2, Ordering::SeqCst);
        cdp.eval_json("document.querySelector('#multi-root .btn-editor-save').click(); true")?;
        wait_until(
            &mut cdp,
            "document.querySelector('#multi-root .editor-status')?.textContent === 'editor_unknown'",
            "wrong-schema 200 JSON on dispatched mutation did not settle as Outcome::Unknown",
        )?;
        assert_eq!(rem_state.write_hits.load(Ordering::SeqCst), 4);
        rem_state.write_mode.store(0, Ordering::SeqCst);
        let cross_actor =
            cdp.eval_json("window.__REM_HARNESS__.multiHandle.testCrossActorCall(1, 'write_doc')")?;
        assert_eq!(
            cross_actor["denied"].as_bool(),
            Some(true),
            "reader actor (id=1) was NOT denied editor's write_doc grant: {cross_actor}"
        );

        // --- Finding #7 (Scope-generation unmount cancellation) ---
        cdp.eval_json("document.querySelector('#multi-root .child-run').click(); true")?;
        let wait_hit = Instant::now();
        while rem_state.slow_hits.load(Ordering::SeqCst) < 1
            && wait_hit.elapsed() < Duration::from_secs(5)
        {
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(rem_state.slow_hits.load(Ordering::SeqCst), 1);
        // Unmount child scope while request #1 is in flight!
        cdp.eval_json("document.querySelector('#multi-root .btn-toggle-child').click(); true")?;
        wait_until(
            &mut cdp,
            "document.querySelector('#multi-root .child-panel') === null",
            "child panel did not unmount",
        )?;
        // Release stale response #1 and verify it NEVER mutates actor state!
        rem_state.release_slow.store(true, Ordering::SeqCst);
        thread::sleep(Duration::from_millis(120));
        let stale_check =
            cdp.eval_json("document.querySelector('#multi-root .child-label')?.textContent || ''")?;
        assert_ne!(
            stale_check.as_str(),
            Some("STALE_LATE_RESPONSE"),
            "late response from unmounted scope mutated state!"
        );
        // Remount child scope and run fresh request #2 -> must succeed!
        cdp.eval_json("document.querySelector('#multi-root .btn-toggle-child').click(); true")?;
        wait_until(
            &mut cdp,
            "document.querySelector('#multi-root .child-run') !== null",
            "child panel did not remount",
        )?;
        cdp.eval_json("document.querySelector('#multi-root .child-run').click(); true")?;
        wait_until(
            &mut cdp,
            "document.querySelector('#multi-root .child-label')?.textContent === 'FRESH_REMOUNT_VALUE'",
            "remounted scope request did not succeed",
        )?;

        // --- Finding #8 (>4,100 live broker frames on single mount without cap exhaustion) ---
        let high_vol = cdp.eval_json("window.__REM_HARNESS__.runOver4100BrokerFrames()")?;
        assert_eq!(high_vol["deniedCount"].as_u64(), Some(1400));
        assert_eq!(high_vol["frames"].as_u64(), Some(4200));
        // Prove a legitimate brokered query STILL succeeds after 4,200+ broker frames!
        cdp.eval_json("document.querySelector('#multi-root .btn-reload-doc').click(); true")?;
        wait_until(
            &mut cdp,
            "document.querySelector('#multi-root .doc-title')?.textContent === 'Valid Doc #4'",
            "live broker session failed to dispatch after 4,200+ frames",
        )?;

        // --- Pass 4 Live Chromium Checks (Items #1-#5) ---
        let multi_cancelled =
            cdp.eval_json("window.__REM_HARNESS__.multiHandle.getStats().brokerCancelledCount")?;
        assert!(
            multi_cancelled.as_u64().unwrap_or(0) >= 1,
            "Pass 4 #2: scope unmount cancel did not synchronously increment brokerCancelledCount: {multi_cancelled}"
        );
        let p4_live = cdp.eval_promise("window.__REM_HARNESS__.runPass4LiveChecks()")?;
        assert_eq!(
            p4_live["item1"]["moduleFetchesBefore"].as_u64(),
            Some(1),
            "Pass 4 #1: expected 1 pre-mount WASM cap fetch: {p4_live}"
        );
        assert_eq!(
            p4_live["item1"]["fetchesAfterFirstCall"].as_u64(),
            Some(0),
            "Pass 4 #1: expected 0 actor-triggered module fetches on first call: {p4_live}"
        );
        assert_eq!(
            p4_live["item1"]["fetchesAfterWarmReload"].as_u64(),
            Some(0),
            "Pass 4 #1: expected 0 module fetches on warm-cache reload: {p4_live}"
        );
        assert_eq!(
            p4_live["item1"]["fetchesAfterUnpreloaded"].as_u64(),
            Some(0),
            "Pass 4 #1: unpreloaded URL capability must make 0 fetches: {p4_live}"
        );
        assert_eq!(
            p4_live["item1"]["loadedWarm"].as_bool(),
            Some(true),
            "Pass 4 #1: preloaded WASM cap did not load notes: {p4_live}"
        );
        assert_eq!(
            p4_live["item1"]["wasmCapPreloaded"].as_u64(),
            Some(1),
            "Pass 4 #1: expected wasmCapPreloaded === 1: {p4_live}"
        );
        assert_eq!(
            p4_live["item1"]["hasNotPreloadedErr"].as_bool(),
            Some(true),
            "Pass 4 #1: unpreloaded URL capability must fail with CAP_NOT_PRELOADED: {p4_live}"
        );
        assert!(
            p4_live["item1"]["tamperedDigestRejections"]
                .as_u64()
                .unwrap_or(0)
                >= 1,
            "Pass 4 #1: tampered URL-backed WASM cap preload must record digestRejection: {p4_live}"
        );
        assert_eq!(
            p4_live["item1"]["tamperedAfterMountFetches"].as_u64(),
            Some(0),
            "Pass 4 #1: tampered URL-backed WASM cap must make 0 post-mount fetches: {p4_live}"
        );

        assert_eq!(
            p4_live["item2"]["brokerDisposedAtUnmount"].as_bool(),
            Some(true),
            "Pass 4 #2: unmount must synchronously dispose broker: {p4_live}"
        );
        assert!(
            p4_live["item2"]["brokerCancelledAtUnmount"]
                .as_u64()
                .unwrap_or(0)
                >= 1,
            "Pass 4 #2: unmount must synchronously cancel live broker invocations: {p4_live}"
        );
        assert_eq!(
            p4_live["item2"]["stepsAfterLateResolve"], p4_live["item2"]["stepsAtUnmount"],
            "Pass 4 #2: late resolved fetch after unmount must execute 0 broker steps: {p4_live}"
        );
        assert_eq!(
            p4_live["item2"]["stepsAfterProbes"], p4_live["item2"]["stepsAtUnmount"],
            "Pass 4 #2: probes after unmount must execute 0 broker steps on disposed broker: {p4_live}"
        );
        assert_eq!(
            p4_live["item2"]["postDisposeReplayDenied"].as_bool(),
            Some(true),
            "Pass 4 #2: replay attack after dispose must be denied: {p4_live}"
        );
        assert_eq!(
            p4_live["item2"]["postDisposeAmbientDenied"].as_bool(),
            Some(true),
            "Pass 4 #2: ambient attack after dispose must be denied: {p4_live}"
        );

        assert_eq!(
            p4_live["item3"]["reqQRequired"].as_bool(),
            Some(true),
            "Pass 4 #3: non-optional Wire query param must be required: true: {p4_live}"
        );
        assert_eq!(
            p4_live["item3"]["optQRequired"].as_bool(),
            Some(false),
            "Pass 4 #3: option<T> Wire query param must be required: false: {p4_live}"
        );
        assert_eq!(
            p4_live["item3"]["wireQUrls"],
            json!(["/api/wire-q?req_q=hi", "/api/wire-q?req_q=hi&opt_q="]),
            "Pass 4 #3: Wire required + optional query URLs mismatch: {p4_live}"
        );
        assert_eq!(
            p4_live["item3"]["missingReqFetchHits"].as_u64(),
            Some(0),
            "Pass 4 #3: missing required Wire query param must be rejected before fetch: {p4_live}"
        );
        assert_eq!(
            p4_live["item3"]["missingReqErr"].as_bool(),
            Some(true),
            "Pass 4 #3: missing required Wire query param error missing: {p4_live}"
        );

        assert_eq!(
            p4_live["item4"]["emptyGrantsFetchHits"].as_u64(),
            Some(0),
            "Pass 4 #4: explicit empty grant tables must not dispatch any fetch: {p4_live}"
        );
        assert_eq!(
            p4_live["item4"]["emptyGrantsDispatches"].as_u64(),
            Some(0),
            "Pass 4 #4: explicit empty grant tables must record 0 dispatches: {p4_live}"
        );
        assert!(
            p4_live["item4"]["emptyGrantsBlocked"].as_u64().unwrap_or(0) >= 1,
            "Pass 4 #4: explicit empty grant tables must fail closed and increment blockedAttacks: {p4_live}"
        );
        assert_eq!(
            p4_live["item4"]["emptyGrantsCallDenied"].as_bool(),
            Some(true),
            "Pass 4 #4: explicit empty grant tables must deny broker Call: {p4_live}"
        );

        assert_eq!(
            p4_live["item5Stream"]["goodStatus"].as_str(),
            Some("ready"),
            "Pass 4 #5b: valid neutral stream with matching body_sha256 did not complete: {p4_live}"
        );
        assert_eq!(
            p4_live["item5Stream"]["goodItems"].as_str(),
            Some("One;Two;"),
            "Pass 4 #5b: valid neutral stream items mismatch: {p4_live}"
        );
        assert_eq!(
            p4_live["item5Stream"]["goodWasmCapCalls"].as_u64(),
            Some(1),
            "Pass 4 #5b: valid neutral stream did not complete brokerReturn: {p4_live}"
        );
        assert_eq!(
            p4_live["item5Stream"]["badHashStatus"].as_str(),
            Some("error"),
            "Pass 4 #5b: stream with mismatched EOF body_sha256 must fail instead of completing: {p4_live}"
        );
        assert_eq!(
            p4_live["item5Stream"]["badHashErr"].as_bool(),
            Some(true),
            "Pass 4 #5b: stream EOF body_sha256 mismatch error missing: {p4_live}"
        );
        assert_eq!(
            p4_live["item5Stream"]["tooManyChunksStatus"].as_str(),
            Some("error"),
            "Pass 4 #5b: stream exceeding max_chunks (2) must fail: {p4_live}"
        );
        assert_eq!(
            p4_live["item5Stream"]["tooManyChunksErr"].as_bool(),
            Some(true),
            "Pass 4 #5b: stream exceeding max_chunks must report STREAM_CHUNKS_EXCEEDED: {p4_live}"
        );
        assert_eq!(
            p4_live["item5Stream"]["tooManyItemsStatus"].as_str(),
            Some("error"),
            "Pass 4 #5b: stream exceeding max_items (4) in 1 chunk must fail: {p4_live}"
        );
        assert_eq!(
            p4_live["item5Stream"]["tooManyItemsErr"].as_bool(),
            Some(true),
            "Pass 4 #5b: stream exceeding max_items must report STREAM_ITEMS_EXCEEDED: {p4_live}"
        );

        // --- Pass 5 Live Chromium Checks (Findings #1, #2, #3) ---
        let p5_live = cdp.eval_promise("window.__REM_HARNESS__.runPass5LiveChecks()")?;
        assert_eq!(
            p5_live["finding1"]["pctStatus"].as_str(),
            Some("failed"),
            "Pass 5 #1a: percent-encoded URL exceeding request_bytes must fail: {p5_live}"
        );
        assert_eq!(
            p5_live["finding1"]["pctHits"].as_u64(),
            Some(0),
            "Pass 5 #1a: request exceeding request_bytes must be rejected BEFORE fetch (0 server hits): {p5_live}"
        );
        assert!(
            p5_live["finding1"]["pctBlocked"].as_u64().unwrap_or(0) >= 1,
            "Pass 5 #1a: oversized serialized request must increment blockedAttacks: {p5_live}"
        );
        assert_eq!(
            p5_live["finding1"]["pctReqBudgetErr"].as_bool(),
            Some(true),
            "Pass 5 #1a: expected REQUEST_BUDGET_EXCEEDED error: {p5_live}"
        );
        assert_eq!(
            p5_live["finding1"]["okUrlStatus"].as_str(),
            Some("ok:BudgetOK"),
            "Pass 5 #1a: short serialized URL within request_bytes must succeed: {p5_live}"
        );
        assert_eq!(
            p5_live["finding1"]["okUrlHits"].as_u64(),
            Some(1),
            "Pass 5 #1a: expected exactly 1 fetch hit for short URL: {p5_live}"
        );
        assert_eq!(
            p5_live["finding1"]["hdrPlusBodyStatus"].as_str(),
            Some("failed"),
            "Pass 5 #1b: response with headers + body > response_bytes must fail: {p5_live}"
        );
        assert_eq!(
            p5_live["finding1"]["hdrPlusBodyErr"].as_bool(),
            Some(true),
            "Pass 5 #1b: expected RESPONSE_BUDGET_EXCEEDED for headers + body > response_bytes: {p5_live}"
        );
        assert_eq!(
            p5_live["finding1"]["hdrPlusBodyMutStatus"].as_str(),
            Some("unknown"),
            "Pass 5 #1b: dispatched mutation hitting response header+body budget must settle as Outcome::Unknown: {p5_live}"
        );
        assert_eq!(
            p5_live["finding1"]["hdrCountStatus"].as_str(),
            Some("failed"),
            "Pass 5 #1c: response with >1024 headers must fail: {p5_live}"
        );
        assert_eq!(
            p5_live["finding1"]["hdrCountErr"].as_bool(),
            Some(true),
            "Pass 5 #1c: expected header count exceeded error: {p5_live}"
        );

        assert_eq!(
            p5_live["finding2"]["splitStatus"].as_str(),
            Some("ready"),
            "Pass 5 #2a: native chunk > chunk_bytes within staging_bytes must split and succeed: {p5_live}"
        );
        assert_eq!(
            p5_live["finding2"]["splitItems"].as_str(),
            Some("One;Two;"),
            "Pass 5 #2a: split stream items mismatch: {p5_live}"
        );
        assert_eq!(
            p5_live["finding2"]["splitWasmCapCalls"].as_u64(),
            Some(1),
            "Pass 5 #2a: split stream did not complete brokerReturn: {p5_live}"
        );
        assert_eq!(
            p5_live["finding2"]["stagingStatus"].as_str(),
            Some("error"),
            "Pass 5 #2b: native chunk > staging_bytes must fail: {p5_live}"
        );
        assert_eq!(
            p5_live["finding2"]["stagingWasmCapCalls"].as_u64(),
            Some(0),
            "Pass 5 #2b: native chunk > staging_bytes must not complete stream: {p5_live}"
        );
        assert_eq!(
            p5_live["finding2"]["stagingErr"].as_bool(),
            Some(true),
            "Pass 5 #2b: expected STREAM_STAGING_EXCEEDED error: {p5_live}"
        );
        assert_eq!(
            p5_live["finding2"]["earlyEofStatus"].as_str(),
            Some("error"),
            "Pass 5 #2c: capability returning eof before browser done with unread trailing bytes must fail: {p5_live}"
        );
        assert_eq!(
            p5_live["finding2"]["earlyEofWasmCapCalls"].as_u64(),
            Some(0),
            "Pass 5 #2c: early capability eof must NEVER be accepted as full-body receipt: {p5_live}"
        );
        assert_eq!(
            p5_live["finding2"]["earlyEofErr"].as_bool(),
            Some(true),
            "Pass 5 #2c: expected early EOF unread-bytes error: {p5_live}"
        );

        assert_eq!(
            p5_live["finding3"]["malformedOut"].as_str(),
            Some("unknown"),
            "Pass 5 #3a: malformed JSON on cap_on_response rc=3 must settle as Outcome::Unknown (never refused): {p5_live}"
        );
        assert_eq!(
            p5_live["finding3"]["codelessOut"].as_str(),
            Some("unknown"),
            "Pass 5 #3b: codeless JSON on cap_on_response rc=3 must settle as Outcome::Unknown (never refused): {p5_live}"
        );
        assert_eq!(
            p5_live["finding3"]["explicitOut"].as_str(),
            Some("refused"),
            "Pass 5 #3c: explicit unavailable JSON on cap_on_response rc=3 must settle as refused: {p5_live}"
        );
        assert_eq!(
            p5_live["finding3"]["malformedErrCount"].as_u64(),
            Some(2),
            "Pass 5 #3: expected 2 malformed capability failure payload errors (malformed + codeless): {p5_live}"
        );

        // --- Pass 6 Live Chromium Checks (Findings #1, #2, #3) ---
        let p6_live = cdp.eval_promise("window.__REM_HARNESS__.runPass6LiveChecks()")?;
        assert_eq!(
            p6_live["finding1"]["mutNoRespOut"].as_str(),
            Some("unknown"),
            "Pass 6 #1a: non-2xx neutral stream mutation missing cap_on_response must settle as Outcome::Unknown (never refused): {p6_live}"
        );
        assert_eq!(
            p6_live["finding1"]["mutNoRespUnknownErr"].as_bool(),
            Some(true),
            "Pass 6 #1a: expected unknown_completion missing cap_on_response error: {p6_live}"
        );
        assert_eq!(
            p6_live["finding1"]["qNoRespOut"].as_str(),
            Some("failed"),
            "Pass 6 #1a: non-2xx neutral stream query missing cap_on_response must fail: {p6_live}"
        );
        assert_eq!(
            p6_live["finding1"]["qNoRespProtocolErr"].as_bool(),
            Some(true),
            "Pass 6 #1a: expected protocol missing cap_on_response error on query: {p6_live}"
        );
        assert_eq!(p6_live["finding1"]["mismatchRejected"], true);
        assert_eq!(p6_live["finding1"]["truncatedWirRejected"], true);
        assert_eq!(p6_live["finding1"]["completeDeepRejected"], true);
        assert_eq!(p6_live["finding1"]["boundedLarge"], "unknown");
        assert_eq!(p6_live["finding1"]["completeLarge"], "large");
        assert_eq!(p6_live["finding1"]["completeRows"], "complete");
        assert_eq!(p6_live["finding1"]["invalidTail"], "unknown");
        assert_eq!(p6_live["finding1"]["rejectedData"], 1);
        assert_eq!(
            p6_live["finding1"]["jsBoomOut"].as_str(),
            Some("unknown"),
            "Pass 6 #1b: trusted-host JS codeless Error('boom') on dispatched mutation must settle as Outcome::Unknown (never refused): {p6_live}"
        );
        assert_eq!(
            p6_live["finding1"]["jsForbidOut"].as_str(),
            Some("refused"),
            "Pass 6 #1b: trusted-host JS explicit matching {{ code: 'forbidden' }} must settle as refused: {p6_live}"
        );

        assert_eq!(
            p6_live["finding2"]["mutStagingOut"].as_str(),
            Some("unknown"),
            "Pass 6 #2a: non-2xx neutral stream exceeding staging_bytes on mutation must settle as Outcome::Unknown (never refused): {p6_live}"
        );
        assert_eq!(
            p6_live["finding2"]["mutChunksOut"].as_str(),
            Some("unknown"),
            "Pass 6 #2b: non-2xx neutral stream exceeding max_chunks via chunk_bytes split on mutation must settle as Outcome::Unknown (never refused): {p6_live}"
        );
        assert_eq!(
            p6_live["finding2"]["qStagingOut"].as_str(),
            Some("failed"),
            "Pass 6 #2c: non-2xx neutral stream exceeding staging_bytes on query must fail: {p6_live}"
        );
        assert_eq!(
            p6_live["finding2"]["qStagingBudgetCode"].as_bool(),
            Some(true),
            "Pass 6 #2c: non-2xx neutral stream staging violation on query must settle with code='budget': {p6_live}"
        );
        assert_eq!(
            p6_live["finding2"]["mutValidRefusedOut"].as_str(),
            Some("refused"),
            "Pass 6 #2d: non-2xx neutral stream within staging/chunks limits with matching cap_on_response must settle as refused: {p6_live}"
        );
        assert_eq!(
            p6_live["finding2"]["hasStagingErr"].as_bool(),
            Some(true),
            "Pass 6 #2: expected STREAM_STAGING_EXCEEDED error: {p6_live}"
        );
        assert_eq!(
            p6_live["finding2"]["hasChunksErr"].as_bool(),
            Some(true),
            "Pass 6 #2: expected STREAM_CHUNKS_EXCEEDED error: {p6_live}"
        );

        assert_eq!(
            p6_live["finding3"]["wireOkOut"].as_str(),
            Some("ok"),
            "Pass 6 #3a: valid Wire call with tight request_bytes=32 and response_bytes=24 must succeed despite origin + extra headers: {p6_live}"
        );
        assert_eq!(
            p6_live["finding3"]["wireOkHits"].as_u64(),
            Some(1),
            "Pass 6 #3a: expected 1 fetch hit for valid Wire call: {p6_live}"
        );
        assert_eq!(
            p6_live["finding3"]["wireBigReqOut"].as_str(),
            Some("failed"),
            "Pass 6 #3a: Wire request with pathname+search+body > 32 must fail: {p6_live}"
        );
        assert_eq!(
            p6_live["finding3"]["wireBigReqHits"].as_u64(),
            Some(1),
            "Pass 6 #3a: oversized Wire request must be rejected BEFORE fetch (0 new hits): {p6_live}"
        );
        assert_eq!(
            p6_live["finding3"]["wireReqBudgetErr"].as_bool(),
            Some(true),
            "Pass 6 #3a: expected REQUEST_BUDGET_EXCEEDED on oversized Wire request: {p6_live}"
        );
        assert_eq!(
            p6_live["finding3"]["wireBigRespOut"].as_str(),
            Some("unknown"),
            "Pass 6 #3a: Wire response body > 24 B on dispatched mutation must settle as Outcome::Unknown: {p6_live}"
        );
        assert_eq!(
            p6_live["finding3"]["wireRespBudgetErr"].as_bool(),
            Some(true),
            "Pass 6 #3a: expected RESPONSE_BUDGET_EXCEEDED on oversized Wire response body: {p6_live}"
        );
        assert_eq!(
            p6_live["finding3"]["v2UncappedOut"].as_str(),
            Some("ok:V2UncappedOK"),
            "Pass 6 #3b: neutral rev-2 buffered plan with request_bytes=0 & response_bytes=0 must succeed: {p6_live}"
        );
        assert_eq!(
            p6_live["finding3"]["v2WasmCapCalls"].as_u64(),
            Some(1),
            "Pass 6 #3b: expected 1 wasmCapCall for rev-2 uncapped neutral route: {p6_live}"
        );

        // --- Pass 7 Live Chromium Checks (Findings #2, #3, #4; #1 is compile-time rejection) ---
        let p7_live = cdp.eval_promise("window.__REM_HARNESS__.runPass7LiveChecks()")?;
        assert_eq!(
            p7_live["finding2"]["noChunkOut"].as_str(),
            Some("error"),
            "Pass 7 #2a: WASM actor stream module omitting cap_on_chunk must fail closed: {p7_live}"
        );
        assert_eq!(
            p7_live["finding2"]["noChunkFetchHits"].as_u64(),
            Some(0),
            "Pass 7 #2a: WASM stream module omitting cap_on_chunk must fail BEFORE baseFetch (0 server hits): {p7_live}"
        );
        assert_eq!(
            p7_live["finding2"]["noChunkWasmCapCalls"].as_u64(),
            Some(0),
            "Pass 7 #2a: WASM stream module omitting cap_on_chunk must not complete: {p7_live}"
        );
        assert_eq!(
            p7_live["finding2"]["noChunkProtocolErr"].as_bool(),
            Some(true),
            "Pass 7 #2a: expected protocol error requiring cap_on_chunk export: {p7_live}"
        );
        assert_eq!(
            p7_live["finding2"]["jsStagingOut"].as_str(),
            Some("failed"),
            "Pass 7 #2b: trusted-host JS stream exceeding staging_bytes must fail: {p7_live}"
        );
        assert_eq!(
            p7_live["finding2"]["jsChunksOut"].as_str(),
            Some("failed"),
            "Pass 7 #2b: trusted-host JS stream exceeding max_chunks must fail: {p7_live}"
        );
        assert_eq!(
            p7_live["finding2"]["jsOkOut"].as_str(),
            Some("ok:JsStreamOK"),
            "Pass 7 #2b: trusted-host JS stream within stream_limits must succeed: {p7_live}"
        );
        assert_eq!(
            p7_live["finding2"]["jsCapCalls"].as_u64(),
            Some(1),
            "Pass 7 #2b: expected 1 completed jsCapCall for valid JS stream: {p7_live}"
        );
        assert_eq!(
            p7_live["finding2"]["jsStagingBudgetErr"].as_bool(),
            Some(true),
            "Pass 7 #2b: expected budget STREAM_STAGING_EXCEEDED error on JS stream: {p7_live}"
        );
        assert_eq!(
            p7_live["finding2"]["jsChunksBudgetErr"].as_bool(),
            Some(true),
            "Pass 7 #2b: expected budget STREAM_CHUNKS_EXCEEDED error on JS stream: {p7_live}"
        );
        assert_eq!(
            p7_live["finding3"]["postDispatchReplayOut"].as_str(),
            Some("unknown"),
            "Pass 7 #3: trusted-host JS post-dispatch mutation hitting second-fetch WASM_BROKER_DENIED must settle as Outcome::Unknown (never denied/refused): {p7_live}"
        );
        assert_eq!(
            p7_live["finding3"]["postDispatchHits"].as_u64(),
            Some(1),
            "Pass 7 #3: expected exactly 1 dispatched fetch before second fetch blocked by broker: {p7_live}"
        );
        assert_eq!(
            p7_live["finding3"]["postDispatchUnknownErr"].as_bool(),
            Some(true),
            "Pass 7 #3: expected unknown_completion error wrapping WASM_BROKER_DENIED after dispatch: {p7_live}"
        );
        assert_eq!(
            p7_live["finding3"]["preDispatchDeniedOut"].as_str(),
            Some("refused"),
            "Pass 7 #3: pre-dispatch WASM_BROKER_DENIED (dispatched=false) must still map to denied/refused: {p7_live}"
        );
        assert_eq!(
            p7_live["finding3"]["afterPreDispatchHits"].as_u64(),
            Some(1),
            "Pass 7 #3: pre-dispatch denied attempt must record 0 new fetch hits: {p7_live}"
        );
        assert_eq!(
            p7_live["finding3"]["preDispatchDeniedErr"].as_bool(),
            Some(true),
            "Pass 7 #3: expected denied error for pre-dispatch WASM_BROKER_DENIED: {p7_live}"
        );
        assert_eq!(
            p7_live["finding4"]["longWireOut"].as_str(),
            Some("ok:LongWireOK"),
            "Pass 7 #4: Wire GET with 320B dynamic path segment and 320B query value must succeed: {p7_live}"
        );
        assert_eq!(
            p7_live["finding4"]["longWireHits"].as_u64(),
            Some(1),
            "Pass 7 #4: expected 1 fetch hit for long Wire request: {p7_live}"
        );
        assert_eq!(
            p7_live["finding4"]["observedPathLen"].as_u64(),
            Some(320),
            "Pass 7 #4: server must observe full 320-byte dynamic path segment: {p7_live}"
        );
        assert_eq!(
            p7_live["finding4"]["observedQueryLen"].as_u64(),
            Some(320),
            "Pass 7 #4: server must observe full 320-byte query parameter value: {p7_live}"
        );
        assert_eq!(
            p7_live["finding4"]["directBrokerCalls"].as_u64(),
            Some(1),
            "Pass 7 #4: expected 1 directBrokerCall for long Wire request: {p7_live}"
        );

        // --- Pass 8 Live Chromium Checks (Findings #1a/#1b & #2) ---
        let p8_live = cdp.eval_promise("window.__REM_HARNESS__.runPass8LiveChecks()")?;
        assert_eq!(
            p8_live["finding1"]["chunkTamperOut"].as_str(),
            Some("failed"),
            "Pass 8 #1a: query over streaming neutral transport with tampered full-body sha256 must NEVER settle with first item: {p8_live}"
        );
        assert_eq!(
            p8_live["finding1"]["callsAfterChunkTamper"].as_u64(),
            Some(0),
            "Pass 8 #1a: tampered streaming query must record 0 completed wasmCapCalls: {p8_live}"
        );
        assert_eq!(
            p8_live["finding1"]["chunkTamperProtocolErr"].as_bool(),
            Some(true),
            "Pass 8 #1a: tampered streaming query must fail with protocol error at EOF: {p8_live}"
        );
        assert_eq!(
            p8_live["finding1"]["chunkOkOut"].as_str(),
            Some("ok:StreamQueryOK"),
            "Pass 8 #1b: cap_on_chunk-only query over streaming transport with matching body_sha256 must validate 'ok' at EOF and succeed: {p8_live}"
        );
        assert_eq!(
            p8_live["finding1"]["respTamperOut"].as_str(),
            Some("failed"),
            "Pass 8 #1a: cap_on_response query over streaming transport with tampered body_sha256 must fail: {p8_live}"
        );
        assert_eq!(
            p8_live["finding1"]["respStagingOut"].as_str(),
            Some("failed"),
            "Pass 8 #1b: cap_on_response query over streaming transport exceeding staging_bytes must fail: {p8_live}"
        );
        assert_eq!(
            p8_live["finding1"]["respStagingBudgetErr"].as_bool(),
            Some(true),
            "Pass 8 #1b: expected STREAM_STAGING_EXCEEDED budget error on streaming query: {p8_live}"
        );
        assert_eq!(
            p8_live["finding1"]["respOkOut"].as_str(),
            Some("ok:StreamRespOK"),
            "Pass 8 #1b: cap_on_response query over streaming transport with matching body_sha256 must succeed: {p8_live}"
        );
        assert_eq!(
            p8_live["finding1"]["totalWasmCapCalls"].as_u64(),
            Some(2),
            "Pass 8 #1: expected exactly 2 completed wasmCapCalls (chunkOk + respOk): {p8_live}"
        );
        assert_eq!(
            p8_live["finding2"]["slug4096Out"].as_str(),
            Some("ok:Slug4096OK"),
            "Pass 8 #2: 4096-byte neutral dynamic path segment must be admitted by broker: {p8_live}"
        );
        assert_eq!(
            p8_live["finding2"]["hitsAfter4096"].as_u64(),
            Some(1),
            "Pass 8 #2: 4096-byte path segment must reach server once: {p8_live}"
        );
        assert_eq!(
            p8_live["finding2"]["observedSlugLen"].as_u64(),
            Some(4096),
            "Pass 8 #2: server must observe full 4096-byte dynamic path segment: {p8_live}"
        );
        assert_eq!(
            p8_live["finding2"]["slug4097Out"].as_str(),
            Some("failed"),
            "Pass 8 #2: 4097-byte neutral dynamic path segment (> provider_path_value_bytes) must fail: {p8_live}"
        );
        assert_eq!(
            p8_live["finding2"]["hitsAfter4097"].as_u64(),
            Some(1),
            "Pass 8 #2: 4097-byte path segment must be rejected by broker with 0 new server hits: {p8_live}"
        );
        assert_eq!(
            p8_live["finding2"]["deniedErr"].as_bool(),
            Some(true),
            "Pass 8 #2: expected broker denied error for 4097-byte neutral path segment: {p8_live}"
        );
        assert!(
            p8_live["finding2"]["blockedAttacks"].as_u64().unwrap_or(0) >= 1,
            "Pass 8 #2: broker rejection of 4097-byte path segment must increment blockedAttacks: {p8_live}"
        );

        assert_eq!(
            rem_state.unauthorized_hits.load(Ordering::SeqCst),
            0,
            "unexpected unauthorized server hit!"
        );
        assert!(
            cdp.console_errors.is_empty(),
            "unexpected console errors on remediation host page: {:?}",
            cdp.console_errors
        );

        // --- Finding #9 & Pass 3 #8 (`wodget serve` standalone WASM auto-boot + allowlist + HTTP CSP third-party origin fetch) ---
        cdp.call(
            "Page.navigate",
            json!({ "url": format!("http://127.0.0.1:{serve_port}/") }),
        )?;
        wait_until(
            &mut cdp,
            "document.body.innerText.includes('Standalone WASM Served') && document.querySelector('.inc-btn')?.textContent === 'Count: 0'",
            "wodget serve standalone WASM bundle did not auto-boot under CSP",
        )?;
        cdp.eval_json("document.querySelector('.inc-btn').click(); true")?;
        wait_until(
            &mut cdp,
            "document.querySelector('.inc-btn')?.textContent === 'Count: 1'",
            "served standalone WASM app did not handle click event",
        )?;
        // Pass 3 #8: Under `wodget serve`'s HTTP `Content-Security-Policy` header, fetching the
        // manifest-approved third-party origin succeeds via confined WASM capability!
        let serve_third_party = cdp.eval_promise(&format!(
            r#"(async () => {{
              // Reuse the exact generation which snapshotted the transport
              // before standalone boot disabled ambient fetch.
              const shell = document.querySelector('script[type=module][src$="dom-shell.mjs"]');
              const {{ mount }} = await import(shell.src);
              const host = document.createElement('div');
              document.body.appendChild(host);
              const h = await mount(host, {{
                config: document.documentElement.dataset.wodgetManifest,
                capabilities: {{
                  'notes.wasm_cap': {{
                    kind: 'wasm',
                    // This host-supplied module is served at the bundle root,
                    // outside the immutable compiler generation.
                    url: '/gateway_capability_wasm.wasm',
                    plan: {{
                      version: 1,
                      ops: [{{
                        op_id: 0,
                        kind: 'http',
                        origin_id: {neutral_origin_id},
                        method: 'GET',
                        credentials: 0,
                        path_template: '/api/rem/notes',
                        fixed_headers: [],
                        body_mode: 'none',
                        max_body_bytes: 0,
                        max_response_bytes: 128,
                      }}],
                    }},
                    opId: 0,
                  }},
                }},
              }});
              host.querySelector('.btn-serve-fetch').click();
              const t0 = Date.now();
              while (Date.now() - t0 < 5000) {{
                const txt = host.querySelector('.serve-fetched')?.textContent || '';
                if (txt !== 'idle') {{
                  const errors = h.getStats().lastErrors;
                  h.unmount();
                  host.remove();
                  return {{ fetched: txt, errors }};
                }}
                await new Promise((r) => setTimeout(r, 25));
              }}
              h.unmount();
              host.remove();
              return {{ fetched: 'timeout' }};
            }})()"#
        ))?;
        assert_eq!(
            serve_third_party["fetched"].as_str(),
            Some("Confined Neutral Subpath OK"),
            "Pass 3 #8: wodget serve standalone WASM bundle failed to fetch manifest-approved third-party origin under HTTP CSP: {serve_third_party}"
        );
        let mut secret_sock = TcpStream::connect(("127.0.0.1", serve_port))?;
        secret_sock.set_read_timeout(Some(Duration::from_secs(3)))?;
        write!(
            secret_sock,
            "GET /secret.txt HTTP/1.1\r\nHost: 127.0.0.1:{serve_port}\r\nConnection: close\r\n\r\n"
        )?;
        let mut secret_resp = Vec::new();
        secret_sock.read_to_end(&mut secret_resp)?;
        let secret_hdr = String::from_utf8_lossy(&secret_resp);
        assert!(
            secret_hdr.starts_with("HTTP/1.1 403 ") || secret_hdr.starts_with("HTTP/1.1 404 "),
            "wodget serve leaked unallowlisted /secret.txt: {secret_hdr}"
        );
        assert!(
            cdp.console_errors.is_empty(),
            "unexpected console errors on wodget serve page: {:?}",
            cdp.console_errors
        );

        println!(
            "WASM_REMEDIATION_ALL_10_CDP_PASS: wireGetBody=0B wirePatch=changes unknownOutcome=PASS mutationCorrupt200Unknown=PASS neutralTwoOrigins=PASS responseBudgetBounded=PASS queryNameSpoofDenied=PASS missingAndWrongKindCapDenied=PASS exactInt64=9007199254740993 extLinkInstallGuarded=PASS schemaRecovery=PASS redirectBlocked=PASS crossActorDenied=PASS scopeUnmountCancel=PASS brokerFrames=4200+ wodgetServeCsp=PASS pass3QueryPresence=PASS pass3NeutralEvalAndDeadline=PASS pass3ActorDocLinks=PASS pass3ConfinedAdapterDenied=PASS pass3WireV2RawAndDupKey=PASS pass3ActorPrefsAndMaxBytes=PASS pass3VerifySnapshotToctou=PASS pass3ServeThirdPartyCsp=PASS pass4Preload=PASS pass4BrokerLifecycle=PASS pass4WireReqQuery=PASS pass4EmptyGrants=PASS pass4NeutralTypedAndStream=PASS pass5Budgets=PASS pass5StreamEofStagingSplit=PASS pass5StrictCapFailure=PASS pass6TypedNon2xxAndJsExc=PASS pass6Non2xxStreamBounds=PASS pass6WireAndNeutralV2Budgets=PASS pass7CredHeadersReject=PASS pass7StreamAbiAndJsBounds=PASS pass7JsReplayUnknown=PASS pass7LongWireParams=PASS pass8StreamTransportDelivery=PASS pass8NeutralPath4096Cap=PASS"
        );
        Ok(())
    })();

    stop_rem.store(true, Ordering::Relaxed);
    let _ = TcpStream::connect(rem_addr);
    let _ = rem_thread.join();
    stop_api.store(true, Ordering::Relaxed);
    let _ = TcpStream::connect(api_addr);
    let _ = api_thread.join();
    let _ = child.kill();
    for _ in 0..25 {
        if let Ok(Some(_)) = child.try_wait() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = fs::remove_dir_all(&work_dir);
    let _ = fs::remove_dir_all(&runtime_stage);
    let _ = fs::remove_dir_all(&standalone_dir);
    if let Err(err) = test_res {
        panic!("real Chromium 10-finding remediation suite failed: {err}");
    }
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
                    "({ ready: document.documentElement.dataset.ready, text: document.body.innerText.slice(0, 400), stats: window.__WASM_TARGET_HARNESS__ ? window.__WASM_TARGET_HARNESS__.handle.getStats() : null })",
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
fn wir_v7_encodes_style_param_bounds_and_dom_shell_guards_prefix_and_runtime_traps() {
    let source = r#"
app "WIR v7 Style Params & Shell Guards" {
  layout workspace;
  style {
    @parameter --col-fr { unit: fr; min: 0; max: 5; initial-value: 1; }
    @parameter --tip-x { unit: px; min: -250; max: 250; initial-value: 0; }
    .grid { grid-template-columns: var(--col-fr) 1fr; }
    .tip { translate: var(--tip-x) 0px; }
  }
  actor main {
    state col: number = 1;
    state tx: number = -20;
    view {
      <div class="grid" style:--col-fr={col}>
        <div class="tip" style:--tip-x={tx}>Hi</div>
      </div>
    }
  }
}
"#;
    let policy = WodgetPolicy::from_json(
        r#"{"schema_version":3,"data":{},"capabilities":{},"actors":{"main":{"reads":[],"uses":[]}}}"#,
    )
    .unwrap();
    let bundle = compile_wasm(
        source,
        &policy,
        Profile::Uix1,
        &WasmEmitOptions {
            per_actor_isolation: false,
            ..unminified_options()
        },
    )
    .expect("compile WIR v7 app");

    // 1. WIR v7 header and trailing style_params encode exact (name, unit, min, max) tuples.
    let wir = bundle.app_wir.as_deref().expect("shared app.wir");
    assert_eq!(&wir[..4], WIR_MAGIC);
    assert_eq!(
        u32::from_le_bytes(wir[4..8].try_into().unwrap()),
        WIR_VERSION
    );

    // Trailing bytes for 2 style params: count(u32=2) + 2 * (name_idx:u32 + unit_idx:u32 + min:f64 + max:f64) = 4 + 2*24 = 52 bytes.
    assert!(wir.len() >= 52);
    let tail = &wir[wir.len() - 52..];
    assert_eq!(u32::from_le_bytes(tail[0..4].try_into().unwrap()), 2);
    // BTreeMap sorts "--col-fr" before "--tip-x".
    let min0 = f64::from_le_bytes(tail[12..20].try_into().unwrap());
    let max0 = f64::from_le_bytes(tail[20..28].try_into().unwrap());
    let min1 = f64::from_le_bytes(tail[36..44].try_into().unwrap());
    let max1 = f64::from_le_bytes(tail[44..52].try_into().unwrap());
    assert_eq!((min0, max0), (0.0, 5.0));
    assert_eq!((min1, max1), (-250.0, 250.0));

    // 2. dom-shell.mjs sets per-mount DOM prefix via actor_set_dom_prefix, recognizes WIR v8
    //    profile headers, and avoids sending a spurious protocol deliverError on ERR_RUNTIME.
    assert!(
        bundle.dom_shell_mjs.contains("actor_set_dom_prefix"),
        "dom-shell.mjs must pass a unique per-mount prefix via actor_set_dom_prefix"
    );
    assert!(
        bundle
            .dom_shell_mjs
            .contains("wirVersion === 6 || wirVersion === 8"),
        "dom-shell.mjs must recognize both WIR v6 and v8 profile headers"
    );
    assert!(
        bundle.dom_shell_mjs.contains("res.rc !== ERR_RUNTIME"),
        "dom-shell.mjs must not emit spurious protocol deliverError after ERR_RUNTIME"
    );
}

#[test]
fn sec5_neutral_route_grouping_keeps_distinct_plan_digests_on_shared_invoke_path() {
    let source = r#"
app "Shared Invoke Path" {
  layout main;
  capability op_alpha query(text) -> text;
  capability op_beta query(text) -> text;
  actor main {
    uses op_alpha, op_beta;
    resource a: text = op_alpha("a");
    resource b: text = op_beta("b");
    view { <p>{value_or(a.data, "")}{value_or(b.data, "")}</p> }
  }
}
"#;
    let origin = "http://127.0.0.1:43711";
    let plan_alpha = json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "invoke-api",
        "destination": origin,
        "transport": {
            "origin": origin,
            "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"invoke"}],
            "query": {},
            "method": "POST",
            "headers": { "content-type": { "kind": "fixed", "value": "application/json" } },
            "credential_headers": { "authorization": 128 },
            "credentials": "omit",
            "request_bytes": 1024,
            "response_bytes": 2048,
            "deadline_ms": 3000,
            "evaluator": {
                "schema_version": 1,
                "rules": [
                    {"status":200,"body_sha256":null,"headers":{},"verdict":"applied","completion":{"tag":"ok","variant":null}}
                ]
            }
        }
    });
    let plan_beta = json!({
        "schema_version": 1,
        "family": "transport",
        "audience": "invoke-api",
        "destination": origin,
        "transport": {
            "origin": origin,
            "path": [{"kind":"literal","value":"api"},{"kind":"literal","value":"invoke"}],
            "query": {},
            "method": "POST",
            "headers": { "content-type": { "kind": "fixed", "value": "application/json" } },
            "credential_headers": { "x-session-proof": 96 },
            "credentials": "omit",
            "request_bytes": 4096,
            "response_bytes": 8192,
            "deadline_ms": 7500,
            "evaluator": {
                "schema_version": 1,
                "rules": [
                    {"status":200,"body_sha256":null,"headers":{},"verdict":"applied","completion":{"tag":"ok","variant":null}},
                    {"status":404,"body_sha256":null,"headers":{},"verdict":"indeterminate","completion":{"tag":"failed","code":"not_found"}}
                ]
            }
        }
    });
    let (inputs, _pkg_json, approval, policy, plans, _) = build_neutral_test_fixture(
        &[
            ("op_alpha", "query", Some(origin), Some(plan_alpha)),
            ("op_beta", "query", Some(origin), Some(plan_beta)),
        ],
        Trust::ConfinedWasm,
    );
    let bundle = compile_wasm_neutral(
        source,
        &policy,
        Profile::Legacy,
        &inputs,
        &approval,
        &WasmEmitOptions {
            neutral_plans: plans,
            ..unminified_options()
        },
    )
    .expect("compile shared POST /api/invoke neutral app");

    let slot_a = bundle.manifest.op_to_slot["op_alpha"];
    let slot_b = bundle.manifest.op_to_slot["op_beta"];
    assert_ne!(
        slot_a, slot_b,
        "distinct neutral operations sharing POST /api/invoke must NOT merge into the same RouteRule slot"
    );
    let route_a = &bundle.manifest.routes[slot_a];
    let route_b = &bundle.manifest.routes[slot_b];
    assert_eq!(route_a.path, "/api/invoke");
    assert_eq!(route_b.path, "/api/invoke");
    assert_ne!(route_a.plan_digest, route_b.plan_digest);
    assert_eq!(
        route_a.credential_headers,
        BTreeMap::from([("authorization".to_owned(), 128)])
    );
    assert_eq!(
        route_b.credential_headers,
        BTreeMap::from([("x-session-proof".to_owned(), 96)])
    );
    assert_eq!(route_a.request_bytes, 1024);
    assert_eq!(route_b.request_bytes, 4096);
    assert_eq!(route_a.response_bytes, 2048);
    assert_eq!(route_b.response_bytes, 8192);
    assert_eq!(route_a.deadline_ms, Some(3000));
    assert_eq!(route_b.deadline_ms, Some(7500));
    assert_eq!(route_a.neutral_responses.len(), 1);
    assert_eq!(route_b.neutral_responses.len(), 2);
}

#[test]
fn sec6_neutral_query_indeterminate_verdict_preserves_typed_variants_and_mutation_safety() {
    let shell = strip_js_comments(&wodget::backends::wasm::dom_shell::emit_all_unminified());

    // 1. Direct broker fetch: indeterminate only aborts mutations as unknown_completion;
    //    queries with indeterminate + completion.tag === 'ok' fall through to typed JSON delivery,
    //    and queries with indeterminate + completion.tag === 'failed' deliver rule.completion.code.
    let direct_start = shell
        .find("async function runDirectBrokerFetch(")
        .expect("runDirectBrokerFetch");
    let direct_end = shell[direct_start..]
        .find("async function runWasmCapability(")
        .expect("end of runDirectBrokerFetch");
    let direct = &shell[direct_start..direct_start + direct_end];
    // The seven-byte compatibility result has one decision point for
    // every driver. The staged path receives a broker action directly.
    assert!(shell.contains("const uncertain=result.evalTag===1 || verdict==='indeterminate'"));
    assert!(shell.contains("if(mutation && (uncertain ||"));
    assert!(shell.contains("if(failed && verdict==='applied')"));
    assert!(direct.contains("confirmResponse(ef,receipt,'ok',text)"));
    assert!(direct.contains("reportResponseFailure(ef,route,receipt,"));
    assert!(!direct.contains("rule.verdict"));

    // 2. Confined WASM capability: indeterminate on ok completion rejects only mutations,
    //    and indeterminate on failed completion delivers rule.completion.code for queries.
    let wasm_start = shell
        .find("async function runWasmCapability(")
        .expect("runWasmCapability");
    let wasm_end = shell[wasm_start..]
        .find("function brokerCheckData(")
        .expect("end of runWasmCapability");
    let wasm_body = &shell[wasm_start..wasm_start + wasm_end];
    assert!(wasm_body.contains("acceptResponse(ef,route,receipt,'ok')"));
    assert!(wasm_body.contains("reportResponseFailure(ef,route,receipt,capMessage)"));
    assert!(shell.contains("const code=completion.code || httpRefusalCode(resp.status)"));
    assert!(!wasm_body.contains("rule.verdict"));

    // 3. Trusted-host JS capability: supports ctx.fetch, { tag: 'ok', value } / { tag: 'failed', code }
    //    envelopes and raw values, preserving query indeterminate & not_applied typed ok variants.
    let js_start = shell
        .find("async function runJsCapability(")
        .expect("runJsCapability");
    let js_end = shell[js_start..]
        .find("function buildCanonicalCapRequest(")
        .unwrap_or(shell.len() - js_start);
    let js_body = &shell[js_start..js_start + js_end];
    assert!(
        js_body.contains("fetch: mediatedFetch"),
        "trusted-host JS ctx must expose fetch alias alongside transport.fetch"
    );
    assert!(
        js_body.contains("function unwrapJsProviderCompletion("),
        "trusted-host JS must unwrap provider-neutral ok/failed completion envelopes"
    );
    assert!(js_body.contains("confirmResponse(ef,lastNeutralEval,'ok',completion.value)"));
    assert!(js_body.contains("confirmResponse(ef,lastNeutralEval,'failed',completion.code)"));
    assert!(!js_body.contains("rule.verdict"));
}

#[test]
fn sec7_sec8_custom_bootstrap_single_mount_validate_context_and_dual_bases() {
    let shell = strip_js_comments(&wodget::backends::wasm::dom_shell::emit_all_unminified());
    let swap =
        strip_js_comments(&wodget::backends::wasm::dom_shell::emit_stream_swap_mjs_unminified());

    // 1. Single-mount guard per rootEl cleared on unmount and mount error.
    assert!(shell.contains("const mountedRoots = new WeakSet();"));
    assert!(shell.contains("WODGET_ALREADY_MOUNTED"));
    assert!(shell.contains("mountedRoots.delete(rootEl);"));

    // 2. Independent applicationBase vs assetBase with strict validation.
    assert!(shell.contains("function validateApplicationBase(raw)"));
    assert!(shell.contains("function validateAssetBase(raw, allowedOrigins)"));
    assert!(shell.contains("INVALID_APPLICATION_BASE"));
    assert!(shell.contains("INVALID_ASSET_BASE"));
    assert!(shell.contains("docDataset.wodgetAssetBase"));
    assert!(shell.contains("docDataset.appBase"));
    assert!(shell.contains("const base = applicationBase;"));
    assert!(
        !shell.contains("const base = config.base_path || '/';"),
        "history route parsing/formatting must use validated applicationBase, not raw config.base_path"
    );

    // 3. autostart: false gate (only auto-boots when data-wodget-autostart === 'true').
    assert!(shell.contains("dataset.wodgetAutostart === 'true'"));

    // 4. Pre-hydration validateContext runs before hydration/replay adoption, clears replay scripts,
    //    defaults to STALE_CONTEXT abort, and supports clean CSR fallback on onStaleContext === 'csr_fallback'.
    let check_pos = shell
        .find("const contextOk = await runPreHydrationContextCheck(ssrDomPrefix);")
        .expect("pre-hydration context check call");
    let hydrate_call_pos = shell[check_pos..]
        .find("await hydrateSsr();")
        .expect("hydrateSsr call after context check");
    assert!(hydrate_call_pos > 0);
    assert!(shell.contains("clearReplayScripts(domPrefix);"));
    assert!(shell.contains("staleErr.code = 'STALE_CONTEXT';"));
    assert!(shell.contains("hostEnv.onStaleContext === 'csr_fallback'"));
    assert!(shell.contains("script[type=\"application/wodget-replay+json\"]"));

    // 5. stream-swap.mjs supports custom SSR root ids (not only #app) while keeping pre-hydration journal intact.
    assert!(swap.contains("[data-wodget-ssr=\"true\"]:not([data-wodget-dom-prefix])"));

    // 6. P2 #1 / P2 #9: hasUnsafeBasePath rejects malformed % escapes, traversal (%2e/%2f/%5c),
    //    double-encoding (%25), encoded query/fragment (%3f/%23), and encoded controls/spaces (%00-%20, %7f).
    assert!(
        shell.contains("/%(?![0-9a-fA-F]{2})/.test(raw)")
            && shell.contains("/%(?:[01][0-9a-f]|20|23|25|2e|2f|3f|5c|7f)/i.test(raw)"),
        "applicationBase / assetBase validation must reject malformed % escapes, traversal, double-encoding, encoded ?/#, and encoded controls/spaces"
    );

    // 7. P1 #5 / P2 #7: runWasmCapability stages normalized response headers (excluding set-cookie) via
    //    cap_set_response_headers right before cap_on_response, checking max_response_headers and
    //    distinguishing ERR_LIMIT_EXCEEDED (-6) / budget errors from protocol errors.
    let stage_fn_pos = shell
        .find("function stageCapResponseHeaders(capEx, resp, route = null)")
        .expect("stageCapResponseHeaders helper");
    let stage_fn_end = shell[stage_fn_pos..]
        .find("async function runWasmCapability(")
        .expect("end of stageCapResponseHeaders");
    let stage_fn = &shell[stage_fn_pos..stage_fn_pos + stage_fn_end];
    assert!(stage_fn.contains("typeof capEx.cap_set_response_headers !== 'function'"));
    assert!(stage_fn.contains("normalizeResponseHeaders(resp.headers, true)"));
    assert!(stage_fn.contains("getRouteMaxResponseHeaders(route)"));
    assert!(
        stage_fn.contains(
            "callWasm(capEx, 'cap', 'cap_set_response_headers', enc.encode(headersJson))"
        )
    );
    assert!(stage_fn.contains("hdrRes.rc === ERR_LIMIT_EXCEEDED"));
    assert!(stage_fn.contains("code: isBudget ? 'budget' : 'protocol'"));

    let wasm_start = shell
        .find("async function runWasmCapability(")
        .expect("runWasmCapability");
    let wasm_end = shell[wasm_start..]
        .find("function brokerCheckData(")
        .expect("end of runWasmCapability");
    let wasm_body = &shell[wasm_start..wasm_start + wasm_end];
    let hdr_stage_pos = wasm_body
        .find("const hdrStage = stageCapResponseHeaders(capEx, resp, route);")
        .expect("stageCapResponseHeaders before buffered cap_on_response");
    let cap_resp_pos = wasm_body[hdr_stage_pos..]
        .find("const onResp = callCapWasm2(capEx, 'cap_on_response', resp.status, rawBuf);")
        .expect("cap_on_response after stageCapResponseHeaders");
    assert!(cap_resp_pos > 0);
    assert!(
        wasm_body.contains("const errHdrStage = stageCapResponseHeaders(capEx, resp, route);"),
        "non-2xx stream neutral receipt path must also stage response headers before cap_on_response"
    );
}

#[test]
fn dom_shell_audit_remediation_guards_host_ops_budgets_origins_credentials_utf8_and_hydration() {
    let shell = strip_js_comments(&wodget::backends::wasm::dom_shell::emit_all_unminified());

    // Emit minified too to ensure Oxc parses and minifies every edited chunk with zero errors.
    let minified = wodget::backends::wasm::dom_shell::emit_all();
    assert!(!minified.is_empty());

    // 1. P1 #3: runEffect checks actorAllowedHostOps(ef.actor) before calling runHostOp.
    let run_eff_start = shell
        .find("async function runEffect(ef, triggerEvent = null)")
        .expect("runEffect");
    let run_eff_end = shell[run_eff_start..]
        .find("function runAmbient()")
        .expect("end of runEffect");
    let run_eff = &shell[run_eff_start..run_eff_start + run_eff_end];
    let check_pos = run_eff
        .find("brokerAdmitHostOp(ef.actor, ef.op)")
        .expect("runEffect must check brokerAdmitHostOp(ef.actor, ef.op)");
    let denied_pos = run_eff
        .find("deliverError(ef.id, 'denied', 'host operation denied for actor')")
        .expect("runEffect must fail closed with denied on unauthorized host op");
    let dispatch_pos = run_eff
        .find("await runHostOp(ef, hostOp, triggerEvent);")
        .expect("runHostOp dispatch");
    assert!(check_pos < denied_pos && denied_pos < dispatch_pos);
    assert!(
        !run_eff.contains("(!Array.isArray(config.actor_host_ops) && !hasExplicitGrants)"),
        "runEffect must fail closed when actor_host_ops is absent"
    );

    // 2. P1 #5 & P1 #6: input_ptr budget errors propagate as 'budget' (not 'protocol'/'unavailable').
    assert!(shell.contains("const ERR_LIMIT_EXCEEDED = -6;"));
    assert!(shell.contains(
        "new Error(`CAP_INPUT_BUDGET_EXCEEDED: ${pre}_input_ptr(${payload.length}) failed`)"
    ));
    assert!(shell.contains("new Error(`CAP_INPUT_BUDGET_EXCEEDED: cap_input_ptr(${len}) failed`)"));
    assert!(shell.contains("err.code = 'budget';"));
    let wasm_start = shell
        .find("async function runWasmCapability(")
        .expect("runWasmCapability");
    let wasm_end = shell[wasm_start..]
        .find("function brokerCheckData(")
        .expect("end of runWasmCapability");
    let wasm_body = &shell[wasm_start..wasm_start + wasm_end];
    assert!(wasm_body.contains("msg.includes('CAP_INPUT_BUDGET_EXCEEDED')"));
    assert!(wasm_body.contains("(err && err.code === 'budget')"));
    assert!(
        wasm_body.contains("isMutation ? 'unknown_completion' : (hdrStage.code || 'protocol')")
    );
    assert!(
        wasm_body.contains("isMutation ? 'unknown_completion' : (errHdrStage.code || 'protocol')")
    );

    // 3. P2 #1 & P2 #4: img_origins separated from allowedAssetOrigins; resolveResourceUrl validates
    //    path safety and origin allowlist for wir, actor_wasm, broker_wasm, and capUrl.
    let asset_orig_start = shell
        .find("function collectAllowedAssetOrigins(hostEnv, config)")
        .expect("collectAllowedAssetOrigins");
    let asset_orig_end = shell[asset_orig_start..]
        .find("function collectAllowedImageOrigins(")
        .expect("collectAllowedImageOrigins");
    let asset_orig_fn = &shell[asset_orig_start..asset_orig_start + asset_orig_end];
    assert!(
        !asset_orig_fn.contains("img_origins"),
        "collectAllowedAssetOrigins must NOT merge config.img_origins into executable asset origins"
    );
    assert!(shell.contains(
        "const allowedImageOrigins = collectAllowedImageOrigins(allowedAssetOrigins, config);"
    ));
    assert!(shell.contains(
        "if (allowedImageOrigins && !allowedImageOrigins.has(resolved.origin)) return null;"
    ));

    let res_url_start = shell
        .find("function resolveResourceUrl(src, base, allowedOrigins = null)")
        .expect("resolveResourceUrl");
    let res_url_end = shell[res_url_start..]
        .find("function hasUnsafeBasePath(raw)")
        .expect("end of resolveResourceUrl");
    let res_url_fn = &shell[res_url_start..res_url_start + res_url_end];
    assert!(res_url_fn.contains("hasUnsafeBasePath(checkPath)"));
    assert!(res_url_fn.contains("INVALID_RESOURCE_URL"));
    assert!(res_url_fn.contains("!allowedOrigins.has(parsed.origin)"));

    // 4. P2 #5: credential_headers enforces RFC 7230 lowercase ASCII tokens, strict number integer > 0,
    //    and canonical https:// or loopback http://localhost / http://127.0.0.1 origin before acquisition.
    assert!(shell.contains("const RFC7230_HEADER_TOKEN_RE = /^[a-z0-9!#$%&'*+.^_`|~-]+$/;"));
    assert!(shell.contains("!RFC7230_HEADER_TOKEN_RE.test(rawKey)"));
    assert!(shell.contains("typeof maxBytes !== 'number'"));
    assert!(shell.contains("function isAllowedCredentialOrigin(parsedUrl)"));
    assert!(
        shell.contains("parsedUrl.hostname === 'localhost' || parsedUrl.hostname === '127.0.0.1'")
    );
    let cred_start = shell
        .find("async function resolveAndInjectCredentialHeaders(")
        .expect("resolveAndInjectCredentialHeaders");
    let cred_end = shell[cred_start..]
        .find("async function readBoundedStreamBytes(")
        .expect("end of resolveAndInjectCredentialHeaders");
    let cred_fn = &shell[cred_start..cred_start + cred_end];
    let origin_check_pos = cred_fn
        .find("!isAllowedCredentialOrigin(parsedUrl)")
        .expect("canonical origin check");
    let get_creds_pos = cred_fn
        .find("hostGetCredentials(credReq)")
        .expect("credential acquisition");
    assert!(
        origin_check_pos < get_creds_pos,
        "canonical origin check must execute before credential acquisition"
    );

    // 5. P2 #11: fatal UTF-8 decoding across WASM cap, strict failure, JS cap, and direct fetch,
    //    plus JS cap catch block failing closed with protocol/unknown_completion after neutral HTTP response.
    assert!(shell.contains("const decFatal = new TextDecoder('utf-8', { fatal: true });"));
    assert!(shell.contains("function decodeUtf8Strict(bytes, label = 'response')"));
    assert!(wasm_body.contains("decodeUtf8Strict(startRes.out"));
    assert!(wasm_body.contains("decodeUtf8Strict(onResp.out"));
    assert!(wasm_body.contains("decodeUtf8Strict(res.out"));

    let fail_dec_start = shell
        .find("function decodeStrictCapFailure(outBytes)")
        .expect("decodeStrictCapFailure");
    let fail_dec_end = shell[fail_dec_start..]
        .find("function checkRequestByteBudget(")
        .expect("end of decodeStrictCapFailure");
    let fail_dec_fn = &shell[fail_dec_start..fail_dec_start + fail_dec_end];
    assert!(fail_dec_fn.contains("decFatal.decode(outBytes)"));

    let js_start = shell
        .find("async function runJsCapability(")
        .expect("runJsCapability");
    let js_end = shell[js_start..]
        .find("async function runHostOp(")
        .expect("end of runJsCapability");
    let js_body = &shell[js_start..js_start + js_end];
    assert!(js_body.contains("decodedText = decodeUtf8Strict(rawU8);"));
    assert!(js_body.contains("let protocolFailure = null;"));
    assert!(js_body.contains("if (lastNeutralEval) {"));
    assert!(
        js_body.contains(
            "JS capability threw after neutral HTTP response without matching failed rule"
        )
    );

    let direct_start = shell
        .find("async function runDirectBrokerFetch(")
        .expect("runDirectBrokerFetch");
    let direct_end = shell[direct_start..]
        .find("const preloadedWasmCaps = new Map();")
        .expect("end of runDirectBrokerFetch");
    let direct_body = &shell[direct_start..direct_start + direct_end];
    assert!(direct_body.contains("rawText = decFatal.decode(rawBytes);"));
    assert!(direct_body.contains("await readDirectStream("));
    let stream = shell
        .split_once("async function readDirectStream(")
        .expect("direct stream reader")
        .1;
    let stream = stream.split_once("\n  }").expect("end of stream reader").0;
    assert!(stream.contains("new TextDecoder('utf-8', { fatal: true })"));
    assert!(stream.contains("streamDec.decode()"));
    assert!(direct_body.contains("decodeUtf8Strict(rawBytes, 'response body')"));

    // 6. P3 polish: strict validateContext === true & rootEl.replaceChildren() on stale abort,
    //    getRouteResponseLimit wire fallback/min, and Fetch-parity header normalization.
    let ctx_start = shell
        .find("async function runPreHydrationContextCheck(domPrefix)")
        .expect("runPreHydrationContextCheck");
    let ctx_end = shell[ctx_start..]
        .find("if (rootEl.dataset.wodgetSsr === 'true')")
        .expect("end of runPreHydrationContextCheck");
    let ctx_fn = &shell[ctx_start..ctx_start + ctx_end];
    assert!(ctx_fn.contains("valid = verdict === true;"));
    let fallback_pos = ctx_fn
        .find("if (hostEnv.onStaleContext === 'csr_fallback')")
        .expect("csr_fallback branch");
    let stale_throw_section = &ctx_fn[fallback_pos..];
    let replace_count = stale_throw_section
        .matches("rootEl.replaceChildren();")
        .count();
    assert_eq!(
        replace_count, 2,
        "both csr_fallback and non-fallback stale-context abort must clear rootEl.replaceChildren()"
    );

    let limit_start = shell
        .find("function getRouteResponseLimit(route)")
        .expect("getRouteResponseLimit");
    let limit_end = shell[limit_start..]
        .find("function getRouteMaxResponseHeaders(")
        .expect("end of getRouteResponseLimit");
    let limit_fn = &shell[limit_start..limit_start + limit_end];
    assert!(limit_fn.contains("Math.min(route.response_bytes, wireLimit)"));
    assert!(limit_fn.contains("if (wireLimit !== null)"));

    assert!(shell.contains("function trimHttpWhitespace(value)"));
    assert!(
        shell.contains("function normalizeResponseHeaders(rawHeaders, excludeSetCookie = false)")
    );
    assert!(shell.contains("map.set(k, `${map.get(k)}, ${v}`);"));
    let measure_start = shell
        .find("function measureResponseHeaders(resp, route, maxRespBytes = getRouteResponseLimit(route))")
        .expect("measureResponseHeaders");
    let measure_end = shell[measure_start..]
        .find("function decodeStrictCapFailure(")
        .expect("end of measureResponseHeaders");
    let measure_fn = &shell[measure_start..measure_start + measure_end];
    assert!(measure_fn.contains("callBrokerTransport('broker_measure_response_headers'"));
    assert!(measure_fn.contains("extractRawHeaderPairs(resp.headers)"));
}

#[test]
fn dom_shell_round2_audit_remediation_guards_replay_js_cap_urls_headers_limits_and_routes() {
    let shell = strip_js_comments(&wodget::backends::wasm::dom_shell::emit_all_unminified());

    // Emit minified too so Oxc parses & minifies every Round-2 edit with zero errors.
    let minified = wodget::backends::wasm::dom_shell::emit_all();
    assert!(!minified.is_empty());

    // 1. P1-2: hydration replay historyWatchers registration uses brokerAdmitReplayEffect in per-actor
    //    mode (and own-property + brokerAdmitHostOp in legacy shared-VM mode).
    let hydrate_start = shell
        .find("async function hydrateSsrPerActor()")
        .expect("hydrateSsrPerActor");
    let hydrate_end = shell[hydrate_start..]
        .find("const hydrateSsr = hydrateSsrPerActor;")
        .expect("end of hydrateSsrPerActor");
    let hydrate_body = &shell[hydrate_start..hydrate_start + hydrate_end];
    assert!(
        hydrate_body.contains("brokerAdmitReplayEffect(r, ef, entry)"),
        "per-actor hydration replay must mediate entries through brokerAdmitReplayEffect"
    );
    let legacy_shell = strip_js_comments(&wodget::backends::wasm::dom_shell::emit_for_unminified(
        wodget::backends::wasm::dom_shell::DomShellFeatures {
            has_hydration: true,
            has_history: true,
            has_per_actor_isolation: false,
            ..wodget::backends::wasm::dom_shell::DomShellFeatures::default()
        },
    ));
    let leg_h_start = legacy_shell
        .find("async function hydrateSsr()")
        .expect("legacy hydrateSsr");
    let leg_h_end = legacy_shell[leg_h_start..]
        .find("function mountCsrFallback(")
        .expect("end of legacy hydrateSsr");
    let leg_h_body = &legacy_shell[leg_h_start..leg_h_start + leg_h_end];
    assert!(
        leg_h_body.contains("Object.prototype.hasOwnProperty.call(config.host_ops, ef.op)"),
        "legacy hydration replay must use own-property lookup on config.host_ops"
    );
    assert!(
        leg_h_body.contains("brokerAdmitHostOp(ef.actor, ef.op)"),
        "legacy hydration replay must check brokerAdmitHostOp(ef.actor, ef.op) before registering historyWatchers"
    );
    assert!(
        leg_h_body.contains(
            "if (entry.kind === 'ok' && replayHostOp && replayHostOp.adapter === 'history_watch' && replayHostOpAllowed)"
        ),
        "legacy hydration replay must only register historyWatchers when entry.kind === 'ok' and op is allowed"
    );

    // 2. P2-2: runJsCapability sticky brokerDenied and requestBudgetDenied flags enforced before rawResult.
    let js_start = shell
        .find("async function runJsCapability(")
        .expect("runJsCapability");
    let js_end = shell[js_start..]
        .find("async function runHostOp(")
        .expect("end of runJsCapability");
    let js_body = &shell[js_start..js_start + js_end];
    assert!(js_body.contains("let brokerDenied = null;"));
    assert!(js_body.contains("let requestBudgetDenied = null;"));
    assert!(
        js_body.matches("brokerDenied = {").count() >= 3,
        "brokerDenied must be recorded for local_only, canonical.invalidReason, and !issued.ok"
    );
    assert!(js_body.contains("requestBudgetDenied = { code: 'budget', message: msg };"));
    let invoke_pos = js_body
        .find("const rawResult = await inst.invoke(frozenArg);")
        .expect("inst.invoke");
    let broker_check_pos = js_body[invoke_pos..]
        .find("if (brokerDenied) {")
        .expect("sticky brokerDenied check after invoke");
    let req_budget_check_pos = js_body[invoke_pos..]
        .find("if (requestBudgetDenied) {")
        .expect("sticky requestBudgetDenied check after invoke");
    let snapshot_pos = js_body[invoke_pos..]
        .find("const result = checkedDataSnapshot(")
        .expect("checkedDataSnapshot");
    assert!(
        broker_check_pos < snapshot_pos && req_budget_check_pos < snapshot_pos,
        "brokerDenied and requestBudgetDenied MUST be enforced before accepting rawResult"
    );
    assert!(
        js_body[invoke_pos + broker_check_pos..invoke_pos + snapshot_pos].contains(
            "isMutation && dispatched && !refused ? 'unknown_completion' : brokerDenied.code"
        ),
        "brokerDenied must map dispatched mutations to unknown_completion"
    );
    assert!(
        js_body[invoke_pos + req_budget_check_pos..invoke_pos + snapshot_pos].contains(
            "isMutation && dispatched && !refused ? 'unknown_completion' : requestBudgetDenied.code"
        ),
        "requestBudgetDenied must map dispatched mutations to unknown_completion"
    );

    // 3. P2-3: rawConfigSrc validated unconditionally via resolveResourceUrl even without assetBase,
    //    and URL userinfo rejected in resolveResourceUrl and validateAssetBase.
    let res_url_start = shell
        .find("function resolveResourceUrl(src, base, allowedOrigins = null)")
        .expect("resolveResourceUrl");
    let res_url_end = shell[res_url_start..]
        .find("function hasUnsafeBasePath(raw)")
        .expect("end of resolveResourceUrl");
    let res_url_fn = &shell[res_url_start..res_url_start + res_url_end];
    assert!(
        res_url_fn.contains("if (parsed.username || parsed.password)"),
        "resolveResourceUrl must reject URL userinfo"
    );

    let asset_base_start = shell
        .find("function validateAssetBase(raw, allowedOrigins)")
        .expect("validateAssetBase");
    let asset_base_end = shell[asset_base_start..]
        .find("async function loadBinaryResource(")
        .expect("end of validateAssetBase");
    let asset_base_fn = &shell[asset_base_start..asset_base_start + asset_base_end];
    assert!(
        asset_base_fn.contains("if (parsed.username || parsed.password)"),
        "validateAssetBase must reject URL userinfo"
    );

    let mount_start = shell
        .find("export async function mount(rootEl, hostEnv = {})")
        .expect("mount");
    let load_cfg_pos = shell[mount_start..]
        .find("const config = await loadConfig(configSrc,")
        .expect("loadConfig call");
    let mount_pre_config = &shell[mount_start..mount_start + load_cfg_pos];
    assert!(
        mount_pre_config.contains(
            "resolveResourceUrl(rawConfigSrc, initialAssetBase || defaultConfigBase, preAllowedAssetOrigins)"
        ),
        "rawConfigSrc must be validated via resolveResourceUrl BEFORE loadConfig even when initialAssetBase is null"
    );

    // 4. P2-4: runWasmCapability startRes.rc === 3 uses decodeStrictCapFailure and fails closed with 'protocol'.
    let wasm_start = shell
        .find("async function runWasmCapability(")
        .expect("runWasmCapability");
    let wasm_end = shell[wasm_start..]
        .find("function brokerCheckData(")
        .expect("end of runWasmCapability");
    let wasm_body = &shell[wasm_start..wasm_start + wasm_end];
    let rc3_pos = wasm_body
        .find("if (startRes.rc === 3) {")
        .expect("startRes.rc === 3");
    let rc1_pos = wasm_body[rc3_pos..]
        .find("if (startRes.rc !== 1) {")
        .expect("startRes.rc !== 1");
    let start_rc3_block = &wasm_body[rc3_pos..rc3_pos + rc1_pos];
    assert!(
        start_rc3_block.contains("const decoded = decodeStrictCapFailure(startRes.out);"),
        "startRes.rc === 3 must use decodeStrictCapFailure"
    );
    assert!(
        start_rc3_block
            .contains("deliverError(ef.id, 'protocol', 'malformed capability failure payload');"),
        "startRes.rc === 3 must fail closed with 'protocol' on malformed failure payload"
    );
    assert!(
        !start_rc3_block.contains("unavailable"),
        "startRes.rc === 3 must not swallow malformed failure payloads into 'unavailable'"
    );

    // 5. P2-5: stream-start rule matching (including set-cookie exclusion) is delegated to
    //    fetch-broker-wasm (`broker_match_stream_start`), with zero JS neutralHeadersMatch fallback.
    let ssr_start = shell
        .find("function evaluateNeutralStreamStart(route, resp)")
        .expect("evaluateNeutralStreamStart");
    let ssr_end = shell[ssr_start..]
        .find("function matchesNeutralCompletion(")
        .expect("end of evaluateNeutralStreamStart");
    let ssr_fn = &shell[ssr_start..ssr_start + ssr_end];
    assert!(
        ssr_fn.contains("broker_match_stream_start"),
        "evaluateNeutralStreamStart must delegate to broker_match_stream_start"
    );
    assert!(
        !shell.contains("function neutralHeadersMatch("),
        "JS neutralHeadersMatch fallback must be removed in favor of fetch-broker-wasm"
    );

    // 6. P3: uppercase credential_headers rejected, direct ERR_LIMIT_EXCEEDED mapped to 'budget',
    //    capReq JSON.parse wrapped with 'protocol', and syncRouteHref checks own-property + actor grants.
    let decl_cred_start = shell
        .find("function getDeclaredCredentialHeaders(route)")
        .expect("getDeclaredCredentialHeaders");
    let decl_cred_end = shell[decl_cred_start..]
        .find("function getFixedRouteHeaderNames(")
        .expect("end of getDeclaredCredentialHeaders");
    let decl_cred_fn = &shell[decl_cred_start..decl_cred_start + decl_cred_end];
    assert!(
        decl_cred_fn.contains("!RFC7230_HEADER_TOKEN_RE.test(rawKey)"),
        "getDeclaredCredentialHeaders must test rawKey against lowercase RFC7230 regex before lowercasing"
    );
    assert!(
        !decl_cred_fn.contains("toLowerCase()"),
        "getDeclaredCredentialHeaders must not lowercase declared keys before validation"
    );

    assert!(
        wasm_body.contains("initRes.rc === ERR_LIMIT_EXCEEDED ? 'budget' : 'protocol'"),
        "cap_init_plan ERR_LIMIT_EXCEEDED must map to 'budget'"
    );
    assert!(
        wasm_body.contains("startRes.rc === ERR_LIMIT_EXCEEDED ? 'budget' : 'protocol'"),
        "cap_start ERR_LIMIT_EXCEEDED must map to 'budget'"
    );
    assert!(
        wasm_body.contains("onErrResp.rc === ERR_LIMIT_EXCEEDED ? 'budget' : 'protocol'"),
        "stream non-2xx cap_on_response ERR_LIMIT_EXCEEDED must map to 'budget'"
    );
    assert!(
        wasm_body
            .matches("res.rc === ERR_LIMIT_EXCEEDED ? 'budget' : 'protocol'")
            .count()
            >= 2,
        "both cap_on_chunk loops must map ERR_LIMIT_EXCEEDED to 'budget'"
    );
    assert!(
        wasm_body.contains("onResp.rc === ERR_LIMIT_EXCEEDED ? 'budget' : 'protocol'"),
        "buffered cap_on_response ERR_LIMIT_EXCEEDED must map to 'budget'"
    );
    assert!(
        wasm_body.contains("malformed WASM capability request JSON:"),
        "JSON.parse of startRes.out must deliver 'protocol' on SyntaxError"
    );

    let route_href_start = shell
        .find("function syncRouteHref(el)")
        .expect("syncRouteHref");
    let route_href_end = shell[route_href_start..]
        .find("let activePendingDomSync = null;")
        .expect("end of syncRouteHref");
    let route_href_fn = &shell[route_href_start..route_href_start + route_href_end];
    assert!(
        route_href_fn
            .matches("Object.prototype.hasOwnProperty.call(config.host_ops,")
            .count()
            >= 2,
        "syncRouteHref must use own-property host_ops checks on both href sync and click"
    );
    assert!(
        !route_href_fn.contains("(!Array.isArray(config.actor_host_ops) && !hasExplicitGrants)"),
        "syncRouteHref must fail closed when actor_host_ops is absent"
    );
    assert!(
        route_href_fn.contains("brokerAdmitHostOp(nodeActorIdx(el), clickOp)"),
        "syncRouteHref click handler must check brokerAdmitHostOp"
    );
    assert!(
        route_href_fn.contains("brokerAdmitHostOp(actorIdx, op)"),
        "syncRouteHref href sync must check brokerAdmitHostOp"
    );
    assert!(
        route_href_fn.contains("activePendingDomSync.set(el, syncRouteHref)"),
        "syncRouteHref must defer detached nodes via activePendingDomSync until attached to actor root"
    );
}

#[test]
fn dom_shell_round3_audit_remediation_guards_utf8_userinfo_sticky_denials_origins_host_views() {
    let shell = strip_js_comments(&wodget::backends::wasm::dom_shell::emit_all_unminified());

    // Emit minified too so Oxc parses & minifies every Round-3 edit with zero errors.
    let minified = wodget::backends::wasm::dom_shell::emit_all();
    assert!(!minified.is_empty());

    // 1. P2 #1: runJsCapability's mediatedFetch evaluates neutral responses on rawU8 FIRST
    //    (without eager decFatal.decode(rawU8)), sets refused on not_applied, and decodes
    //    UTF-8 lazily via decodeUtf8Strict(rawU8) only inside text()/json() while keeping
    //    arrayBuffer() usable on binary payloads.
    let js_start = shell
        .find("async function runJsCapability(")
        .expect("runJsCapability");
    let js_end = shell[js_start..]
        .find("async function runHostOp(")
        .expect("end of runJsCapability");
    let js_body = &shell[js_start..js_start + js_end];

    let mf_start = js_body
        .find("const mediatedFetch = async (reqOrUrl, maybeInit) => {")
        .expect("mediatedFetch");
    let mf_end = js_body[mf_start..]
        .find("const ctx = Object.freeze({")
        .expect("end of mediatedFetch");
    let mf_body = &js_body[mf_start..mf_start + mf_end];

    assert!(
        !mf_body.contains("decFatal.decode(rawU8)"),
        "mediatedFetch must NOT eagerly call decFatal.decode(rawU8) before evaluateNeutralResponse"
    );
    let eval_pos = mf_body
        .find("lastNeutralEval = await decideResponse(ef,route,resp,rawU8,null,null,attempt);")
        .expect("evaluateNeutralResponse on rawU8");
    let lazy_dec_pos = mf_body
        .find("decodedText = decodeUtf8Strict(rawU8);")
        .expect("lazy decodeUtf8Strict(rawU8)");
    assert!(
        eval_pos < lazy_dec_pos,
        "evaluateNeutralResponse must run on rawU8 before lazy UTF-8 decoding"
    );
    assert!(
        mf_body.contains("refused=lastNeutralEval.refused && !hadPriorNonRefusedDispatch"),
        "mediatedFetch must mark refused on matched neutral not_applied verdict"
    );
    assert!(
        mf_body.contains("text: async () => decodeTextLazy(),"),
        "resp.text() must decode UTF-8 lazily"
    );
    assert!(
        mf_body.contains("json: async () => JSON.parse(decodeTextLazy()),"),
        "resp.json() must decode UTF-8 lazily"
    );
    assert!(
        mf_body.contains("arrayBuffer: async () => rawU8.buffer.slice(rawU8.byteOffset, rawU8.byteOffset + rawU8.byteLength),"),
        "resp.arrayBuffer() must return raw bytes without UTF-8 decoding"
    );

    // 2. P2 #2: buildCanonicalFetchRequest delegates URL/userinfo validation to broker_lower_transport_request.
    let canon_start = shell
        .find("function buildCanonicalFetchRequest(")
        .expect("buildCanonicalFetchRequest");
    let canon_end = shell[canon_start..]
        .find("function buildWireReq(")
        .expect("end of buildCanonicalFetchRequest");
    let canon_body = &shell[canon_start..canon_start + canon_end];
    assert!(
        canon_body.contains("callBrokerTransport('broker_lower_transport_request'")
            && canon_body.contains("decodeLoweredTransportResult("),
        "buildCanonicalFetchRequest must delegate URL/userinfo validation to fetch-broker-wasm"
    );

    // 3. P2 #4: mediatedFetch short-circuits immediately on any sticky denial BEFORE brokerIssue,
    //    resolveAndInjectCredentialHeaders, or baseFetch, and guards credFailure with first-error-wins.
    let prior_check_pos = mf_body
        .find("const priorFailure = brokerDenied")
        .expect("sticky priorFailure check at start of mediatedFetch");
    let broker_issue_pos = mf_body
        .find("if (!stagedIssue && !brokerIssue(opened, canonical.wireReq).ok)")
        .expect("immediate brokerIssue");
    let staged_issue_pos = mf_body
        .find("if (stagedIssue && !brokerIssue(opened, canonical.wireReq).ok)")
        .expect("staged brokerIssue");
    let cred_inject_pos = mf_body
        .find("const credInjected = await resolveAndInjectCredentialHeaders(")
        .expect("resolveAndInjectCredentialHeaders");
    let base_fetch_pos = mf_body
        .find("const resp = await baseFetch(canonical.url, outboundInit);")
        .expect("baseFetch");
    assert!(
        prior_check_pos < broker_issue_pos
            && broker_issue_pos < cred_inject_pos
            && cred_inject_pos < staged_issue_pos
            && staged_issue_pos < base_fetch_pos,
        "sticky denial guard must execute at start of mediatedFetch before brokerIssue, credential injection, and baseFetch"
    );
    for flag in [
        "brokerDenied",
        "requestBudgetDenied",
        "credFailure",
        "budgetFailure",
        "protocolFailure",
        "evalFailure",
    ] {
        assert!(
            mf_body[prior_check_pos..broker_issue_pos].contains(flag),
            "priorFailure guard must include sticky flag `{flag}`"
        );
    }
    assert_eq!(
        mf_body.matches("if (!credFailure) {").count(),
        2,
        "both credFailure assignments (override and injection failure) must use first-error-wins guard"
    );
    assert!(
        mf_body[cred_inject_pos..base_fetch_pos].contains("const stickyAfterCred = brokerDenied"),
        "mediatedFetch must re-check sticky denial flags after async credential acquisition before baseFetch"
    );

    // 4. P3: Fail closed on empty allowedOrigins / allowedImageOrigins Sets, keep non-browser
    //    localhost fallback strictly gated on typeof location === 'undefined', and gate syncHostView
    //    on own-property host_ops + actorAllowedHostOps + detached deferral.
    let res_url_start = shell
        .find("function resolveResourceUrl(src, base, allowedOrigins = null)")
        .expect("resolveResourceUrl");
    let res_url_end = shell[res_url_start..]
        .find("function hasUnsafeBasePath(raw)")
        .expect("end of resolveResourceUrl");
    let res_url_fn = &shell[res_url_start..res_url_start + res_url_end];
    assert!(
        res_url_fn.contains("if (allowedOrigins && !allowedOrigins.has(parsed.origin))"),
        "resolveResourceUrl must fail closed when allowedOrigins is an empty Set"
    );
    assert!(
        !res_url_fn.contains("allowedOrigins.size > 0"),
        "resolveResourceUrl must not bypass allowlist when Set is empty"
    );

    let collect_start = shell
        .find("function collectAllowedAssetOrigins(hostEnv, config)")
        .expect("collectAllowedAssetOrigins");
    let collect_end = shell[collect_start..]
        .find("function collectAllowedImageOrigins(")
        .expect("end of collectAllowedAssetOrigins");
    let collect_fn = &shell[collect_start..collect_start + collect_end];
    assert!(
        collect_fn.contains(
            "if (typeof location === 'undefined') {\n    allowed.add('http://localhost');"
        ),
        "collectAllowedAssetOrigins must add http://localhost only when typeof location === 'undefined'"
    );
    assert!(
        collect_fn.contains("else if (location.origin && location.origin !== 'null') {\n    allowed.add(location.origin);"),
        "collectAllowedAssetOrigins must exclude opaque 'null' origins"
    );

    let asset_base_start = shell
        .find("function validateAssetBase(raw, allowedOrigins)")
        .expect("validateAssetBase");
    let asset_base_end = shell[asset_base_start..]
        .find("async function loadBinaryResource(")
        .expect("end of validateAssetBase");
    let asset_base_fn = &shell[asset_base_start..asset_base_start + asset_base_end];
    assert!(
        asset_base_fn.contains("if (allowedOrigins && !allowedOrigins.has(parsed.origin))"),
        "validateAssetBase must fail closed when allowedOrigins is an empty Set"
    );
    assert!(
        !asset_base_fn.contains("allowedOrigins.size > 0"),
        "validateAssetBase must not bypass allowlist when Set is empty"
    );

    let asset_url_start = shell
        .find("function resolveAssetUrl(symbol)")
        .expect("resolveAssetUrl");
    let asset_url_end = shell[asset_url_start..]
        .find("function applyInlineStyle(")
        .expect("end of resolveAssetUrl");
    let asset_url_fn = &shell[asset_url_start..asset_url_start + asset_url_end];
    assert!(
        asset_url_fn.contains(
            "if (allowedImageOrigins && !allowedImageOrigins.has(resolved.origin)) return null;"
        ),
        "resolveAssetUrl must fail closed when allowedImageOrigins is an empty Set"
    );
    assert!(
        !asset_url_fn.contains("allowedImageOrigins.size > 0"),
        "resolveAssetUrl must not bypass allowlist when Set is empty"
    );

    let sync_hv_start = shell
        .find("function syncHostView(nodeId, op, lid, argJson, expectedActorIdx = null)")
        .expect("syncHostView");
    let sync_hv_end = shell[sync_hv_start..]
        .find("function encodeDomEvent(")
        .expect("end of syncHostView");
    let sync_hv_fn = &shell[sync_hv_start..sync_hv_start + sync_hv_end];
    assert!(
        sync_hv_fn.contains("const actorIdx = nodeActorIdx(el);"),
        "syncHostView must resolve the node's owning actorIdx"
    );
    assert!(
        sync_hv_fn.contains("if (actorIdx < 0) {")
            && sync_hv_fn.contains(
                "activePendingDomSync.set(el, () => syncHostView(nodeId, op, lid, argJson, expectedActorIdx));"
            ),
        "syncHostView must defer detached nodes via activePendingDomSync until attached to actor root"
    );
    assert!(
        !sync_hv_fn.contains("(!Array.isArray(config.actor_host_ops) && !hasExplicitGrants)"),
        "syncHostView must fail closed when actor_host_ops is absent"
    );
    assert!(
        sync_hv_fn.contains("brokerAdmitHostOp(authActorIdx, op)"),
        "syncHostView must check brokerAdmitHostOp(authActorIdx, op)"
    );
    assert!(
        sync_hv_fn.contains("Object.prototype.hasOwnProperty.call(config.host_ops, op)"),
        "syncHostView must use own-property lookup on config.host_ops"
    );
    assert!(
        !sync_hv_fn.contains("hostOp ? hostOp.adapter : op"),
        "syncHostView must NOT fall back to raw op string as adapter name"
    );
}

#[test]
fn dom_shell_round4_audit_remediation_guards_path_smuggling_external_link_base_and_swap_cleanup() {
    let shell = strip_js_comments(&wodget::backends::wasm::dom_shell::emit_all_unminified());

    // Emit minified too so Oxc parses & minifies every Round-4 edit with zero errors.
    let minified = wodget::backends::wasm::dom_shell::emit_all();
    assert!(!minified.is_empty());

    // 1. P1 #1: buildCanonicalFetchRequest delegates canonical URL/path/query/header validation
    //    (rejecting empty, dot, backslash, and '%' segments) to broker_lower_transport_request.
    let canon_start = shell
        .find("function buildCanonicalFetchRequest(")
        .expect("buildCanonicalFetchRequest");
    let canon_end = shell[canon_start..]
        .find("function buildWireReq(")
        .expect("end of buildCanonicalFetchRequest");
    let canon_body = &shell[canon_start..canon_start + canon_end];
    assert!(
        canon_body.contains("callBrokerTransport('broker_lower_transport_request'")
            && canon_body.contains("decodeLoweredTransportResult("),
        "buildCanonicalFetchRequest must delegate canonicalization to broker_lower_transport_request"
    );

    // 2. P2 #1: syncExternalLink aligns both click and sync call sites with syncHostView,
    //    syncRouteHref, runEffect, and hydrate.rs (explicit grants + own-property lookup).
    let ext_start = shell
        .find("function syncExternalLink(el)")
        .expect("syncExternalLink");
    let ext_end = shell[ext_start..]
        .find("const LAZY_ADAPTER_FEATURES = Object.freeze({")
        .expect("end of syncExternalLink");
    let ext_fn = &shell[ext_start..ext_start + ext_end];
    assert!(
        !ext_fn.contains("(!Array.isArray(config.actor_host_ops) && !hasExplicitGrants)"),
        "syncExternalLink must fail closed when actor_host_ops is absent"
    );
    assert!(
        ext_fn.contains("const opAllowed = brokerAdmitHostOp(nodeActorIdx(el), op);")
            && ext_fn.contains("const opAllowed = brokerAdmitHostOp(actorIdx, op);"),
        "syncExternalLink must gate both click and sync paths on brokerAdmitHostOp"
    );
    assert_eq!(
        ext_fn
            .matches("Object.prototype.hasOwnProperty.call(config.host_ops, op)")
            .count(),
        2,
        "syncExternalLink must use own-property lookup on config.host_ops in both click and sync paths"
    );

    // 3. P3a: validateApplicationBase rejects absolute URLs when location.origin === 'null'
    //    (opaque-origin iframe).
    let app_base_start = shell
        .find("function validateApplicationBase(raw)")
        .expect("validateApplicationBase");
    let app_base_end = shell[app_base_start..]
        .find("function validateAssetBase(raw, allowedOrigins)")
        .expect("end of validateApplicationBase");
    let app_base_fn = &shell[app_base_start..app_base_start + app_base_end];
    assert!(
        app_base_fn.contains(
            "typeof location !== 'undefined' && location.origin === 'null' && /^[a-zA-Z][a-zA-Z0-9+.-]*:\\/\\//.test(raw)"
        ),
        "validateApplicationBase must reject absolute URLs under opaque 'null' location.origin"
    );

    // 4. P3b: hasUnsafeBasePath inspects raw authority between schemeMatch[0].length and first '/'
    //    and rejects '@' (catching empty userinfo like https://@host/... that new URL strips).
    let unsafe_base_start = shell
        .find("function hasUnsafeBasePath(raw)")
        .expect("hasUnsafeBasePath");
    let unsafe_base_end = shell[unsafe_base_start..]
        .find("function collectAllowedAssetOrigins(")
        .expect("end of hasUnsafeBasePath");
    let unsafe_base_fn = &shell[unsafe_base_start..unsafe_base_start + unsafe_base_end];
    assert!(
        unsafe_base_fn.contains("const rawAuthority = slashIdx === -1")
            && unsafe_base_fn.contains("if (rawAuthority.includes('@')) return true;"),
        "hasUnsafeBasePath must reject '@' in raw URL authority (catches empty userinfo like https://@host/...)"
    );

    // 5. P3d: runPreHydrationContextCheck clears matching template[data-wodget-swap] and
    //    meta[data-wodget-swap-end] elements alongside clearReplayScripts on stale context.
    let clear_swap_start = shell
        .find("function clearSwapTemplates(domPrefix)")
        .expect("clearSwapTemplates");
    let clear_swap_end = shell[clear_swap_start..]
        .find("function deliverReplayEntryForActor(")
        .expect("end of clearSwapTemplates");
    let clear_swap_fn = &shell[clear_swap_start..clear_swap_start + clear_swap_end];
    assert!(
        clear_swap_fn.contains(
            "document.querySelectorAll('template[data-wodget-swap], meta[data-wodget-swap-end]')"
        ),
        "clearSwapTemplates must query both template[data-wodget-swap] and meta[data-wodget-swap-end]"
    );
    assert!(
        clear_swap_fn.contains("if (p) return Boolean(domPrefix) && p === domPrefix;")
            && clear_swap_fn
                .contains("return !domPrefix || rootEl === document.getElementById('app');"),
        "clearSwapTemplates must scope removal to matching domPrefix or unscoped templates when !domPrefix"
    );
    assert!(
        clear_swap_fn.contains("if (matchesPrefix(el)) el.remove();"),
        "clearSwapTemplates must remove matching swap templates and sentinels"
    );

    let ctx_start = shell
        .find("async function runPreHydrationContextCheck(domPrefix)")
        .expect("runPreHydrationContextCheck");
    let ctx_end = shell[ctx_start..]
        .find("if (rootEl.dataset.wodgetSsr === 'true')")
        .expect("end of runPreHydrationContextCheck");
    let ctx_fn = &shell[ctx_start..ctx_start + ctx_end];
    let replay_pos = ctx_fn
        .find("clearReplayScripts(domPrefix);")
        .expect("clearReplayScripts in runPreHydrationContextCheck");
    let swap_pos = ctx_fn
        .find("clearSwapTemplates(domPrefix);")
        .expect("clearSwapTemplates in runPreHydrationContextCheck");
    assert!(
        swap_pos > replay_pos,
        "runPreHydrationContextCheck must call clearSwapTemplates(domPrefix) alongside clearReplayScripts(domPrefix)"
    );
}

#[test]
fn dom_shell_delegates_neutral_response_evaluation_to_unified_broker_and_passes_oxc() {
    let raw_shell = wodget::backends::wasm::dom_shell::emit_all_unminified();
    let shell = strip_js_comments(&raw_shell);

    // 1. Parse unminified dom-shell.mjs with oxc_parser with zero errors.
    let alloc_raw = oxc_allocator::Allocator::default();
    let parsed_raw =
        oxc_parser::Parser::new(&alloc_raw, &raw_shell, oxc_span::SourceType::mjs()).parse();
    assert!(
        parsed_raw.errors.is_empty(),
        "unminified dom-shell.mjs must parse cleanly with oxc: {:?}",
        parsed_raw.errors
    );

    // 2. Minify via emit_all() and verify minified output also parses cleanly with oxc.
    let minified = wodget::backends::wasm::dom_shell::emit_all();
    assert!(!minified.is_empty());
    let alloc_min = oxc_allocator::Allocator::default();
    let parsed_min =
        oxc_parser::Parser::new(&alloc_min, &minified, oxc_span::SourceType::mjs()).parse();
    assert!(
        parsed_min.errors.is_empty(),
        "minified dom-shell.mjs must parse cleanly with oxc: {:?}",
        parsed_min.errors
    );

    // 3. Verify evaluateNeutralResponse delegates to brokerEx.broker_evaluate_neutral_response
    //    when exported, fails closed without bypassing the verified broker on malformed rule
    //    metadata or unknown completionKind (FM-P1-2), enforces FM-06 mutation settlement &
    //    settledOutcome === 2 (FM-P1-1), and preserves Rust Option::is_some parity for
    //    body_sha256: "" (FM-P2-6).
    let broker_eval_start = shell
        .find("function evaluateNeutralResponseViaBroker(")
        .expect("evaluateNeutralResponseViaBroker");
    let eval_fn_start = shell[broker_eval_start..]
        .find("async function evaluateNeutralResponse(")
        .expect("evaluateNeutralResponse")
        + broker_eval_start;
    let stream_start_fn = shell[eval_fn_start..]
        .find("function evaluateNeutralStreamStart(")
        .expect("evaluateNeutralStreamStart")
        + eval_fn_start;
    let stream_start_end = shell[stream_start_fn..]
        .find("function matchesNeutralCompletion(")
        .expect("end of evaluateNeutralStreamStart")
        + stream_start_fn;
    let matches_comp_end = shell[stream_start_end..]
        .find("function isValidJsonText(")
        .expect("end of matchesNeutralCompletion")
        + stream_start_end;
    let batch_const_start = shell
        .find("const MAX_NEUTRAL_BATCH_BYTES = 512 * 1024;")
        .expect("MAX_NEUTRAL_BATCH_BYTES constant");
    let broker_eval_section = &shell[batch_const_start..eval_fn_start];
    let eval_fallback_section = &shell[eval_fn_start..stream_start_fn];
    let stream_start_section = &shell[stream_start_fn..stream_start_end];
    let matches_comp_section = &shell[stream_start_end..matches_comp_end];

    assert!(
        eval_fallback_section
            .contains("typeof brokerEx.broker_evaluate_neutral_response !== 'function'")
            && eval_fallback_section.contains(
                "WASM_BROKER_REQUIRED: broker_evaluate_neutral_response export is missing"
            ),
        "evaluateNeutralResponse must require brokerEx.broker_evaluate_neutral_response and fail closed when absent"
    );
    assert!(
        broker_eval_section.contains(
            "callWasm(brokerEx, 'broker', 'broker_evaluate_neutral_response', batchPayload)"
        ) && broker_eval_section.contains("broker_neutral_input_ptr"),
        "evaluateNeutralResponseViaBroker must invoke broker_evaluate_neutral_response via callWasm and support broker_neutral_input_ptr for >1 MiB single-rule batches"
    );
    assert!(
        broker_eval_section.contains("brRes.out.length !== 7"),
        "evaluateNeutralResponseViaBroker must validate exact 7-byte broker output buffer"
    );

    // P1 #1: Bounded batched broker evaluation preserving exact unique-match semantics & counts across batches.
    assert!(
        broker_eval_section.contains("const MAX_NEUTRAL_BATCH_BYTES = 512 * 1024;")
            && broker_eval_section.contains("const MAX_NEUTRAL_BATCH_RULES = 4096;")
            && broker_eval_section.contains("globalIdx: batchStart + idxOrCount")
            && broker_eval_section.contains("const batchObsHeaders = [];")
            && broker_eval_section.contains("if (hvBytes.length > maxReqValLen) continue;")
            && broker_eval_section.contains("const batchObsCompBytes =")
            && broker_eval_section
                .contains("if (batchEnd > batchStart && (nextBytes + compWireAdd > MAX_NEUTRAL_BATCH_BYTES || nextObsCount > MAX_NEUTRAL_BATCH_RULES))")
            && !broker_eval_section.contains("if (totalMatches >= 2) break;"),
        "evaluateNeutralResponseViaBroker must partition rules into bounded batches (512 KiB / 4096 rules), filter guaranteed-unmatchable oversized observed headers and completion tags per batch, fold global match indices, and preserve exact match counts across all batches"
    );

    // FM-P1-2 & P2 #3: evaluateNeutralResponseViaBroker may ONLY return null when broker exports
    // are absent, enforces strict primitive `typeof ... === 'string'` checks so array-coerced
    // values like `['indeterminate']` can NEVER coerce via ToPropertyKey, validates optional
    // completion.variant/code and header values, and derives canonicalVerdict from broker output.
    assert_eq!(
        broker_eval_section.matches("return null;").count(),
        1,
        "evaluateNeutralResponseViaBroker must only return null when broker exports/allocator are missing"
    );
    assert!(
        broker_eval_section.contains(
            "typeof completionKind !== 'string' || !Object.prototype.hasOwnProperty.call(compTagMap, completionKind)"
        ) && broker_eval_section.contains(
            "const verdictValid = typeof r.verdict === 'string' && Object.prototype.hasOwnProperty.call(verdictMap, r.verdict);"
        ) && broker_eval_section.contains("typeof r.completion === 'object'")
            && broker_eval_section.contains("!Array.isArray(r.completion)")
            && broker_eval_section.contains("typeof r.completion.tag === 'string'")
            && broker_eval_section.contains("typeof r.completion.variant === 'string'")
            && broker_eval_section.contains("typeof r.completion.code === 'string'")
            && broker_eval_section.contains("if (typeof hv !== 'string')"),
        "evaluateNeutralResponseViaBroker must require primitive strings for completionKind, verdict, completion.tag/variant/code, and header values"
    );
    assert!(
        broker_eval_section.contains("if (!headersValid) continue;")
            && broker_eval_section
                .contains("const metadataValid = verdictValid && compValid && bodyHashValid;")
            && broker_eval_section.contains("if (!matchedItem.metadataValid)")
            && broker_eval_section.contains(
                "if (!canonicalVerdict || matchedItem.rule.verdict !== canonicalVerdict)"
            )
            && broker_eval_section.contains("verdict: canonicalVerdict")
            && broker_eval_section
                .contains("neutral evaluator rule has invalid verdict or completion tag"),
        "evaluateNeutralResponseViaBroker must skip unmatchable malformed headers, encode malformed metadata rules for ambiguity counting, fail closed on unique match, and emit broker-verified canonicalVerdict"
    );
    assert!(
        !eval_fallback_section.contains("if (matches.length !== 1)")
            && eval_fallback_section.contains("evaluateNeutralResponseViaBroker(")
            && eval_fallback_section
                .contains("WASM_BROKER_REQUIRED: broker_evaluate_neutral_response failed closed"),
        "evaluateNeutralResponse must NOT retain a duplicate JS evaluator fallback and must fail closed if broker delegation returns null"
    );
    assert!(
        matches_comp_section.contains("if (typeof kind !== 'string') return false;")
            && matches_comp_section
                .contains("if (typeof c.tag !== 'string' || c.tag !== kind) return false;")
            && matches_comp_section.contains("if (typeof c.variant !== 'string') return false;")
            && matches_comp_section
                .contains("typeof payloadOrCode === 'string' && c.code === payloadOrCode"),
        "matchesNeutralCompletion must enforce primitive typeof === 'string' on kind, tag, variant, code, and payloadOrCode"
    );

    // FM-P1-1 & P2 #3: hasFailureCode accounts for matched rule completion.code when completionKind
    // is null, every downstream caller checks broker evalTag === 1 / canonical verdict alongside
    // rule.verdict, and dispatched mutation failure settlement enforces settledOutcome === 2 and
    // !refusalCode -> 'unknown_completion' (never 'unavailable') across all paths.
    assert!(
        broker_eval_section.contains("let matchedRuleHasCode = false;")
            && broker_eval_section.contains("|| matchedRuleHasCode"),
        "evaluateNeutralResponseViaBroker must compute hasFailureCode consistently with matched rule completion.code when completionKind is null"
    );
    assert!(
        !shell.contains("rule.completion.code || httpRefusalCode(resp.status) || 'unavailable'"),
        "dom-shell.mjs must never settle codeless mutation failures directly to 'unavailable'"
    );
    // The immediate interpreter has one settlement policy. The staged
    // drivers must never reinterpret its verdict or synthesize a refusal.
    assert!(shell.contains("uncertain=result.evalTag===1"));
    assert!(shell.contains("failed && (result.settledOutcome===2 || !code)"));
    assert!(shell.contains("kind==='end' && result.settledOutcome===2"));
    assert!(shell.contains(
        "verdict==='not_applied' && (completion.tag==='ok' || result.settledOutcome!==2)"
    ));
    let staged = wodget::backends::wasm::dom_shell::emit_staged_csr(
        wodget::backends::wasm::dom_shell::DomShellFeatures::from_bitmask(0x17e0),
    )
    .unwrap();
    assert!(staged.contains("responseStep(ef,HOST_EVALUATE,attempt,"));
    assert!(staged.contains("responseStep(ef,HOST_MATCH,receipt.attempt,"));
    for duplicate in [
        ".settledOutcome",
        ".evalTag",
        "matchesNeutralCompletion(",
        "evaluateNeutralResponseViaBroker(",
    ] {
        assert!(
            !staged.contains(duplicate),
            "duplicate browser policy {duplicate}"
        );
    }
    for path in [
        "rawU8)",
        "errRead.bytes)",
        "allStreamBytes,'end')",
        "errBuf,compKind,compPayload)",
        "rawBuf,'failed',capCode)",
        "rawBuf,'ok',outText)",
        "fullBytes,'failed',capCode)",
        "fullBytes,'ok',singlePayload)",
        "rawU8,null,null,attempt)",
    ] {
        assert!(
            shell.contains(&format!("decideResponse(ef,route,resp,{path}")),
            "missing immediate settlement for {path}"
        );
    }
    // The staged drivers share stream completion and pass confined
    // success and failure through the same settlement point.
    let staged_paths = [
        "ef,route,resp,bytes)",
        "ef,route,resp,bytes,null,null,attempt)",
        "call.ef,call.route,resp,bytes,'end')",
        "call.ef,call.route,resp,bytes,kind,payload)",
    ];
    for path in staged_paths {
        assert!(
            staged.contains(&format!("await decideResponse({path}")),
            "missing staged settlement for {path}"
        );
    }
    assert_eq!(
        staged.matches("await decideResponse(").count(),
        staged_paths.len()
    );

    // FM-P2-6: empty body_sha256: "" must be treated as an explicit hash requirement (matching
    // Rust Option<String>::is_some()), never ignored via truthiness checks (and stream-start
    // delegates to broker_match_stream_start).
    assert!(
        broker_eval_section.contains("const hasRuleHash = typeof r.body_sha256 === 'string';")
            && eval_fallback_section
                .contains("rules.some((r) => Boolean(r && typeof r.body_sha256 === 'string'))")
            && stream_start_section.contains("callBrokerTransport('broker_match_stream_start'")
            && stream_start_section.contains("typeof r.body_sha256 === 'string'"),
        "neutral response evaluation and stream start must use typeof r.body_sha256 === 'string' for Rust parity"
    );
    assert!(
        !shell.contains("Boolean(r.body_sha256)")
            && !shell.contains("Boolean(r && r.body_sha256)")
            && !shell.contains("if (r.body_sha256 &&"),
        "dom-shell.mjs must not use truthiness checks on body_sha256 that ignore empty string"
    );

    assert!(
        minified.contains("broker_evaluate_neutral_response"),
        "minified dom-shell.mjs must retain broker_evaluate_neutral_response export call"
    );
}

#[test]
fn non_ssr_cli_bundle_rejects_confirm_replay_at_mount_entry_before_load_or_csr() {
    let source = r#"
app "F1NonSsrCli" {
  layout shell;
  actor counter {
    state count: number = 0;
    action inc() { set count = count + 1; }
    view {
      <button on:click={inc}>"Count: " {count}</button>
    }
  }
}
"#;
    let policy_json = r#"{
  "schema_version": 3,
  "data": {},
  "capabilities": {},
  "actors": {
    "counter": { "reads": [], "uses": [] }
  }
}"#;
    let policy: WodgetPolicy = serde_json::from_str(policy_json).expect("parse policy");

    for (per_actor, minify) in [(true, false), (true, true), (false, false), (false, true)] {
        let opts = WasmEmitOptions {
            per_actor_isolation: per_actor,
            minify_js: minify,
            ..WasmEmitOptions::default()
        };
        let bundle = compile_wasm(source, &policy, Profile::Uix1, &opts)
            .expect("compile ordinary non-SSR WASM bundle");
        assert!(
            !bundle.manifest.dom_shell_features.has_hydration,
            "ordinary non-SSR CLI bundle must have has_hydration=false"
        );
        let shell = &bundle.dom_shell_mjs;
        let allocator = oxc_allocator::Allocator::default();
        let parsed =
            oxc_parser::Parser::new(&allocator, shell, oxc_span::SourceType::mjs()).parse();
        assert!(
            parsed.errors.is_empty(),
            "non-SSR CLI bundle dom-shell.mjs failed ES module parse (per_actor={per_actor}, minify={minify}): {:?}",
            parsed.errors
        );
        assert!(
            shell.contains("SSR confirmReplay must be a function")
                && shell.contains("SSR hydration unavailable"),
            "non-SSR CLI bundle must enforce F1 confirmReplay validation & rejection (per_actor={per_actor}, minify={minify})"
        );
        if !minify {
            let cap_pos = shell
                .find("const rawConfirmReplay = hostEnv ? hostEnv.confirmReplay : undefined;")
                .expect("capture confirmReplay once");
            let type_pos = shell
                .find("throw new TypeError('SSR confirmReplay must be a function');")
                .expect("reject malformed confirmReplay");
            let reject_pos = shell
                .find("if (confirmReplay) throw new Error('SSR hydration unavailable');")
                .expect("reject non-SSR confirmReplay");
            let config_pos = shell.find("await loadConfig(").expect("loadConfig");
            let csr_pos = shell.find("mountCsrFresh();").expect("mountCsrFresh");
            assert!(
                cap_pos < type_pos
                    && type_pos < reject_pos
                    && reject_pos < config_pos
                    && config_pos < csr_pos,
                "F1 non-SSR rejection must happen before loadConfig, WASM fetch, and mountCsrFresh (per_actor={per_actor})"
            );
            assert_eq!(
                shell.matches("hostEnv.confirmReplay").count(),
                1,
                "hostEnv.confirmReplay must be read exactly once at mount entry"
            );
        }
    }
}
