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
    check::Policy as WodgetPolicy,
    flow_contract::Contract,
    wasm::{WIR_MAGIC, WIR_VERSION, WasmManifest, compile_wasm_embed},
    web::profile::Profile,
};

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn strip_js_comments(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut chars = source.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '/' && chars.peek() == Some(&'/') {
            for next in chars.by_ref() {
                if next == '\n' {
                    out.push('\n');
                    break;
                }
            }
        } else if c == '/' && chars.peek() == Some(&'*') {
            chars.next();
            while let Some(next) = chars.next() {
                if next == '*' && chars.peek() == Some(&'/') {
                    chars.next();
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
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

        // Valid WIR1 v4 binary IR.
        let wir = fs::read(out_dir.join("app.wir")).expect("app.wir");
        assert!(wir.len() > 32, "{name}: app.wir too small");
        assert_eq!(&wir[..4], WIR_MAGIC, "{name}: bad WIR1 magic");
        assert_eq!(
            u32::from_le_bytes(wir[4..8].try_into().unwrap()),
            WIR_VERSION,
            "{name}: expected WIR v{WIR_VERSION}"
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
        assert_eq!(manifest.wir_version, WIR_VERSION);
        assert!(!manifest.ses_required);

        // Clean ES module dom-shell.mjs without eval/Function/innerHTML/SES.
        let shell = fs::read_to_string(out_dir.join("dom-shell.mjs")).expect("dom-shell.mjs");
        let shell_code = strip_js_comments(&shell);
        assert!(shell_code.contains("export async function mount("));
        if manifest.dom_shell_features.has_drag {
            assert!(shell_code.contains("data-drag-over"));
            assert!(shell_code.contains("data-dragging"));
            assert!(shell_code.contains("lab-drag-overlay"));
            assert!(shell_code.contains("setPointerCapture"));
        } else {
            assert!(
                !shell_code.contains("lab-drag-overlay"),
                "{name}: tree-shaken dom-shell.mjs must omit unused drag overlay code"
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
        assert!(!dir.join("app.js").exists());
        assert!(!dir.join("ses.js").exists());
    }
    for file in ["app.wir", "app.css", "dom-shell.mjs", "manifest.json"] {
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
        let wir = fs::read(out_dir.join("app.wir")).expect("app.wir");
        let shell = fs::read_to_string(out_dir.join("dom-shell.mjs")).expect("dom-shell.mjs");
        let manifest: WasmManifest =
            serde_json::from_str(&fs::read_to_string(out_dir.join("manifest.json")).unwrap())
                .expect("valid WasmManifest");
        (wir, shell, manifest)
    };

    let (ui_wir, ui_shell, ui_manifest) = compile_app(
        "ui-controls",
        "examples/ui-controls/app.wodget",
        "examples/ui-controls/policy.json",
        Some("web-uix-1"),
        true,
    );
    let (map_wir, map_shell, map_manifest) = compile_app(
        "interactive-map",
        "examples/wasm-actor-prototype/apps/interactive-map/app.wodget",
        "examples/wasm-actor-prototype/apps/interactive-map/policy.json",
        None,
        false,
    );
    let (board_wir, board_shell, board_manifest) = compile_app(
        "crm-board",
        "examples/crm-board/app.wodget",
        "examples/crm-board/policy.json",
        None,
        false,
    );
    let (crm_wir, crm_shell, crm_manifest) = compile_app(
        "crm",
        "examples/crm/app.wodget",
        "examples/crm/policy.json",
        None,
        false,
    );
    let (pr_wir, pr_shell, pr_manifest) = compile_app(
        "plan-review",
        "examples/plan-review/app.wodget",
        "examples/plan-review/policy.json",
        Some("web-uix-1"),
        true,
    );

    // 1. WIR1 v4 magic, version == 4, non-empty StringTable, and smaller .wir size on CRM.
    assert_eq!(WIR_VERSION, 4);
    for (name, wir) in [
        ("ui-controls", &ui_wir),
        ("interactive-map", &map_wir),
        ("crm-board", &board_wir),
        ("crm", &crm_wir),
        ("plan-review", &pr_wir),
    ] {
        assert_eq!(&wir[..4], WIR_MAGIC, "{name}: bad WIR1 magic");
        assert_eq!(
            u32::from_le_bytes(wir[4..8].try_into().unwrap()),
            4,
            "{name}: expected WIR1 v4"
        );
        let str_count = u32::from_le_bytes(wir[8..12].try_into().unwrap());
        assert!(str_count > 0, "{name}: expected non-empty v4 StringTable");
    }
    // WIR1 v3 baseline for crm was 380,758 B; v4 StringTable interning cuts it dramatically.
    assert!(
        crm_wir.len() < 260_000,
        "expected WIR1 v4 StringTable to shrink crm .wir well below v3 (380,758 B), got {} B",
        crm_wir.len()
    );

    // 2. Runtime profile (`core` vs `full` / `needs_doc_engine`).
    for (name, m) in [
        ("ui-controls", &ui_manifest),
        ("interactive-map", &map_manifest),
        ("crm-board", &board_manifest),
        ("crm", &crm_manifest),
    ] {
        assert!(
            !m.needs_doc_engine,
            "{name}: needs_doc_engine must be false"
        );
        assert_eq!(
            m.runtime_profile, "core",
            "{name}: runtime_profile must be core"
        );
    }
    assert!(pr_manifest.needs_doc_engine);
    assert_eq!(pr_manifest.runtime_profile, "full");

    // 3. Tree-shaking assertions on emitted `dom-shell.mjs`.
    let full_shell = wodget::wasm::dom_shell::emit_all();
    assert!(
        ui_shell.len() < full_shell.len() / 3,
        "ui-controls dom-shell.mjs ({} B) should be <1/3 of full shell ({} B)",
        ui_shell.len(),
        full_shell.len()
    );
    assert!(
        ui_shell.len() < pr_shell.len() / 2,
        "ui-controls dom-shell.mjs ({} B) should be much smaller than plan-review ({} B)",
        ui_shell.len(),
        pr_shell.len()
    );
    for omitted in [
        "document_editor",
        "document_reader",
        "canvas_points",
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
    assert!(map_shell.contains("canvas_points"));
    assert!(!map_shell.contains("document_editor"));
    assert!(!map_shell.contains("lab-drag-overlay"));

    assert!(board_manifest.dom_shell_features.has_drag);
    assert!(board_shell.contains("lab-drag-overlay"));
    assert!(!board_shell.contains("document_editor"));
    assert!(!board_shell.contains("canvas_points"));

    assert!(crm_manifest.dom_shell_features.has_history);
    assert!(crm_shell.contains("history_watch"));
    assert!(!crm_shell.contains("document_editor"));
    assert!(!crm_shell.contains("canvas_points"));

    assert!(pr_manifest.dom_shell_features.has_documents);
    assert!(pr_shell.contains("document_reader_v2"));
    assert!(!pr_shell.contains("canvas_points"));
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
    assert_eq!(&bundle.app_wir[..4], WIR_MAGIC);
    assert_eq!(
        u32::from_le_bytes(bundle.app_wir[4..8].try_into().unwrap()),
        WIR_VERSION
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
    let grant0 = bundle.broker_policy.declared[0];
    let plan0 = &bundle.broker_plans[0];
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
        actor: 1,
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
                declared_slot: 0,
                approved_slot: 0,
                arguments: vec![Atom::Data],
            },
        },
        Frame {
            caller: adapter0,
            command: Command::Issue {
                handle: 1,
                invocation: 0,
                declared_slot: 0,
                approved_slot: 0,
                request: make_ok_req(),
            },
        },
        // One-shot replay must be Denied.
        Frame {
            caller: adapter0,
            command: Command::Issue {
                handle: 1,
                invocation: 0,
                declared_slot: 0,
                approved_slot: 0,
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
                declared_slot: 0,
                approved_slot: 0,
                arguments: vec![Atom::Data],
            },
        },
        Frame {
            caller: adapter1,
            command: Command::Issue {
                handle: 2,
                invocation: 1,
                declared_slot: 0,
                approved_slot: 0,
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
    let bundle = compile_wasm_embed(DUAL_CAP_SOURCE, &policy, Profile::Legacy)
        .expect("compile_wasm_embed must succeed");
    let drag_policy = WodgetPolicy::from_json(DRAG_BOARD_POLICY).unwrap();
    let drag_bundle = compile_wasm_embed(DRAG_BOARD_SOURCE, &drag_policy, Profile::Legacy)
        .expect("compile drag board to WASM embed");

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
  wir: '/bundle/app.wir',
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
    wir: '/bundle/app.wir',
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
  const advHandle = await mount(scratch2, {{
    config: '/bundle/manifest.json',
    wir: '/bundle/app.wir',
    actorWasm: '/runtime/actor_wasm_runtime.wasm',
    brokerWasm: '/runtime/fetch_broker_wasm.wasm',
    capabilities: {{
      catalog_wasm: {{
        kind: 'js',
        create(ctx) {{
          return {{
            async invoke() {{
              try {{
                await ctx.transport.fetch('/admin/secret', {{ method: 'GET' }});
              }} catch (e) {{
                unauthCapError = String(e.message || e);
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
  await new Promise((r) => setTimeout(r, 120));
  advHandle.unmount();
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
    wir: '/drag/app.wir',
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
    static_files.insert(
        "/bundle/app.wir".to_owned(),
        ("application/octet-stream", bundle.app_wir.clone()),
    );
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
    static_files.insert(
        "/drag/app.wir".to_owned(),
        ("application/octet-stream", drag_bundle.app_wir.clone()),
    );
    static_files.insert(
        "/drag/dom-shell.mjs".to_owned(),
        (
            "text/javascript; charset=utf-8",
            drag_bundle.dom_shell_mjs.as_bytes().to_vec(),
        ),
    );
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
                .any(|e| e["name"].as_str().unwrap_or("").ends_with("app.wir")),
            "expected app.wir to be loaded"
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
            "document.body.innerText.includes('Cobalt Relay') && document.body.innerText.includes('Added via JS capability: Cobalt Relay')",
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
        Ok(())
    })();

    let _ = child.kill();
    let _ = child.wait();
    let _ = fs::remove_dir_all(&work_dir);
    if let Err(err) = test_res {
        panic!("real Chromium WASM target test failed: {err}");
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
