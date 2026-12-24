//! Focused C1 integration tests for Stage 1 Wave 2A:
//! - `WIR1` v11 encoding for static `layout`, named `surfaces`, and `headless actor`s
//! - `manifest.json` `surfaces`, `layout_tree`, `layout_html`, and `P8` `actor_modules`
//! - `dom-shell.mjs` multi-slot `actorRoots`, static layout skeleton, `hostEnv.surfaces`
//!   validation (`SURFACE_MISSING`/`SURFACE_CONFLICT`/`SURFACE_NESTED`), `P7` `op 16`/`op 17`,
//!   `P8` `actor_modules`, and `stream-swap.mjs` named slots
//! - 100% backwards compatibility for legacy apps (`WIR1` v7/v10, omitted manifest fields)
//!
//! Run with:
//!   cargo test --locked --test wasm_layout_slots

use std::collections::BTreeMap;
use wodget::{
    check::{ActorPolicy, POLICY_SCHEMA_VERSION, Policy},
    wasm::{
        ActorModuleRef, LayoutManifestNode, RuntimeRefs, SurfaceManifestEntry, ValueProfile,
        WIR_LAYOUT_VERSION, WIR_MAGIC, WIR_VERSION, WasmEmitOptions, compile_wasm, dom_shell,
        ir_encode::WIR_CAP_TABLE_VERSION, render_layout_html,
    },
    web::profile::Profile,
};

fn minimal_policy(actors: &[&str]) -> Policy {
    let mut actor_map = BTreeMap::new();
    for name in actors {
        actor_map.insert(
            (*name).to_owned(),
            ActorPolicy {
                reads: Vec::new(),
                uses: Vec::new(),
            },
        );
    }
    Policy {
        formatting: None,
        scalars: BTreeMap::new(),
        unions: BTreeMap::new(),
        schema_version: POLICY_SCHEMA_VERSION,
        data: BTreeMap::new(),
        capabilities: BTreeMap::new(),
        actors: actor_map,
        operations: BTreeMap::new(),
        records: BTreeMap::new(),
        providers: BTreeMap::new(),
    }
}

fn assert_valid_es_module(label: &str, source: &str) {
    let allocator = oxc_allocator::Allocator::default();
    let parsed = oxc_parser::Parser::new(&allocator, source, oxc_span::SourceType::mjs()).parse();
    assert!(
        parsed.errors.is_empty(),
        "{label} failed ES module parse: {:?}",
        parsed.errors
    );
}

fn assert_csp_clean_js(label: &str, source: &str) {
    let code_only: String = source
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    for forbidden in [
        "innerHTML",
        "outerHTML",
        "eval(",
        "new Function",
        "document.write",
        "insertAdjacentHTML",
    ] {
        assert!(
            !code_only.contains(forbidden),
            "{label} must not contain forbidden API `{forbidden}`"
        );
    }
}

#[test]
fn legacy_apps_stay_byte_identical_wir_v7_v10_and_omit_layout_manifest_fields() {
    let plain_src = r#"
app "LegacyPlain" {
  layout workspace;
  actor main {
    state count: number = 1;
    view { <p>{count}</p> }
  }
}
"#;
    let plain_policy = minimal_policy(&["main"]);
    let plain_bundle = compile_wasm(
        plain_src,
        &plain_policy,
        Profile::Legacy,
        &WasmEmitOptions::default(),
    )
    .expect("compile plain legacy app");

    assert_eq!(&plain_bundle.app_wir[0..4], WIR_MAGIC);
    let plain_ver = u32::from_le_bytes(plain_bundle.app_wir[4..8].try_into().unwrap());
    assert_eq!(plain_ver, WIR_VERSION);
    assert_eq!(plain_bundle.manifest.wir_version, WIR_VERSION);
    assert!(plain_bundle.manifest.surfaces.is_empty());
    assert!(plain_bundle.manifest.layout_tree.is_empty());
    assert!(plain_bundle.manifest.layout_html.is_none());
    assert!(plain_bundle.manifest.runtime.actor_modules.is_none());

    let plain_json: serde_json::Value =
        serde_json::from_str(&plain_bundle.manifest_json).expect("parse plain manifest.json");
    assert!(plain_json.get("surfaces").is_none());
    assert!(plain_json.get("layout_tree").is_none());
    assert!(plain_json.get("layout_html").is_none());
    assert!(plain_json["runtime"].get("actor_modules").is_none());

    // Capability-bearing legacy app stays on WIR v10 (not v11).
    let cap_src = r#"
app "LegacyCap" {
  layout workspace;
  data Store {
    count: number = 0;
  }
  capability bump writes Store.count;
  actor main {
    reads Store;
    uses bump;
    action inc() {
      invoke bump(1);
    }
    view { <button on:click={inc()}>{Store.count}</button> }
  }
}
"#;
    let cap_policy = Policy::from_json(
        r#"{
  "schema_version": 3,
  "data": { "Store": { "fields": { "count": "number" } } },
  "capabilities": { "bump": { "store": "Store", "field": "count" } },
  "actors": { "main": { "reads": ["Store"], "uses": ["bump"] } }
}"#,
    )
    .expect("parse cap policy");
    let cap_bundle = compile_wasm(
        cap_src,
        &cap_policy,
        Profile::Legacy,
        &WasmEmitOptions::default(),
    )
    .expect("compile legacy cap app");
    let cap_ver = u32::from_le_bytes(cap_bundle.app_wir[4..8].try_into().unwrap());
    assert_eq!(cap_ver, WIR_CAP_TABLE_VERSION);
    assert_eq!(cap_bundle.manifest.wir_version, WIR_CAP_TABLE_VERSION);
    assert!(cap_bundle.manifest.surfaces.is_empty());
    assert!(cap_bundle.manifest.layout_tree.is_empty());
    assert!(cap_bundle.manifest.layout_html.is_none());
}

#[test]
fn static_layout_multi_surface_and_headless_actor_compile_to_wir_v11_and_manifest() {
    let source = r#"
app "WasmLayoutShell" {
  layout workspace {
    <div class="shell" id="root-shell" role="application" aria-label="Workspace" data-theme="light">
      <header class="top">
        <h1>Dashboard &amp; Tools</h1>
        <actor-slot name="top_bar" />
      </header>
      <main class="body">
        <aside class="nav-pane"><actor-slot name="sidebar"></actor-slot></aside>
        <section class="content"><actor-slot name="main_panel" /></section>
      </main>
    </div>
  }

  headless actor coordinator {
    state ticks: number = 0;
    action tick() {
      set ticks = ticks + 1;
    }
  }

  actor chrome {
    state title: text = "Home";
    state nav_open: bool = true;
    action toggle() {
      set nav_open = !nav_open;
    }
    view in top_bar {
      <div class="bar">
        <span>{title}</span>
        <button on:click={toggle()}>Toggle</button>
      </div>
    }
    view in sidebar {
      <nav>
        {#if nav_open}<p>{title}</p>{/if}
      </nav>
    }
  }

  actor editor {
    state content: text = "Ready";
    view in main_panel {
      <article><p>{content}</p></article>
    }
  }
}
"#;
    let policy = minimal_policy(&["coordinator", "chrome", "editor"]);

    for (profile, expected_profile_byte) in
        [(ValueProfile::Bounded, 0u8), (ValueProfile::Complete, 1u8)]
    {
        let bundle = compile_wasm(
            source,
            &policy,
            Profile::Legacy,
            &WasmEmitOptions {
                value_profile: Some(profile),
                enable_ssr: true,
                minify_js: false,
                ..WasmEmitOptions::default()
            },
        )
        .expect("compile static layout WASM bundle");

        // 1. WIR1 v11 header & profile byte
        assert!(bundle.app_wir.len() >= 9);
        assert_eq!(&bundle.app_wir[0..4], WIR_MAGIC);
        let ver = u32::from_le_bytes(bundle.app_wir[4..8].try_into().unwrap());
        assert_eq!(ver, WIR_LAYOUT_VERSION);
        assert_eq!(bundle.app_wir[8], expected_profile_byte);
        assert_eq!(bundle.manifest.wir_version, WIR_LAYOUT_VERSION);
        assert_eq!(bundle.manifest.value_profile, profile);
        assert_eq!(bundle.manifest.actor_count, 3);

        // 2. Manifest surfaces
        assert_eq!(
            bundle.manifest.surfaces,
            vec![
                SurfaceManifestEntry {
                    slot_id: "top_bar".to_owned(),
                    actor_idx: 1,
                    actor_name: "chrome".to_owned(),
                },
                SurfaceManifestEntry {
                    slot_id: "sidebar".to_owned(),
                    actor_idx: 1,
                    actor_name: "chrome".to_owned(),
                },
                SurfaceManifestEntry {
                    slot_id: "main_panel".to_owned(),
                    actor_idx: 2,
                    actor_name: "editor".to_owned(),
                },
            ]
        );

        // 3. Manifest static layout_tree and layout_html
        assert_eq!(bundle.manifest.layout_tree.len(), 1);
        let layout_html = bundle
            .manifest
            .layout_html
            .as_deref()
            .expect("layout_html emitted for static layout");
        assert!(layout_html.contains("Dashboard &amp; Tools"));
        assert!(layout_html.contains("<div data-wodget-slot=\"top_bar\"></div>"));
        assert!(layout_html.contains("<div data-wodget-slot=\"sidebar\"></div>"));
        assert!(layout_html.contains("<div data-wodget-slot=\"main_panel\"></div>"));
        assert!(!layout_html.contains("<script"));
        assert!(!layout_html.contains("style="));
        assert!(!layout_html.contains("onclick="));

        // Round-trip manifest JSON cleanly.
        let reparsed: wodget::wasm::WasmManifest =
            serde_json::from_str(&bundle.manifest_json).expect("reparse manifest.json");
        assert_eq!(reparsed.surfaces, bundle.manifest.surfaces);
        assert_eq!(reparsed.layout_tree, bundle.manifest.layout_tree);
        assert_eq!(reparsed.layout_html, bundle.manifest.layout_html);
        assert_eq!(reparsed.runtime.actor_modules, None);

        // 4. Unminified and minified dom-shell.mjs are CSP-clean and include all Stage 1 Wave 2A hooks.
        assert_valid_es_module("unminified layout dom-shell.mjs", &bundle.dom_shell_mjs);
        assert_csp_clean_js("unminified layout dom-shell.mjs", &bundle.dom_shell_mjs);
        for required in [
            "wirVersion >= 10",
            "runtimeRefs.actor_modules",
            "function addActorRoot(",
            "function hasActorRoot(",
            "function isWithinActorRoots(",
            "function findActorElementById(",
            "function buildLayoutSkeleton(",
            "function initDeclaredSurfaces(",
            "SURFACE_MISSING",
            "SURFACE_CONFLICT",
            "SURFACE_NESTED",
            "else if (op === 16)",
            "else if (op === 17)",
            "cross-actor MountSlotRoot denied",
            "cross-actor BindSlotRoot",
        ] {
            assert!(
                bundle.dom_shell_mjs.contains(required),
                "dom-shell.mjs missing required Wave 2A symbol/guard: {required}"
            );
        }

        // Minified bundle must also parse cleanly and remain CSP-clean.
        let minified_bundle = compile_wasm(
            source,
            &policy,
            Profile::Legacy,
            &WasmEmitOptions {
                value_profile: Some(profile),
                enable_ssr: true,
                minify_js: true,
                ..WasmEmitOptions::default()
            },
        )
        .expect("compile minified static layout WASM bundle");
        assert_valid_es_module(
            "minified layout dom-shell.mjs",
            &minified_bundle.dom_shell_mjs,
        );
        assert_csp_clean_js(
            "minified layout dom-shell.mjs",
            &minified_bundle.dom_shell_mjs,
        );

        // Stream swapper emitted for SSR handles named slot IDs safely.
        let swap_js = bundle
            .extra_text_files
            .get("stream-swap.mjs")
            .expect("stream-swap.mjs emitted for enable_ssr");
        assert_csp_clean_js("stream-swap.mjs", swap_js);
        assert!(swap_js.contains("data-wodget-slot"));
        assert!(swap_js.contains("data-wodget-swap"));
    }
}

#[test]
fn surface_views_walk_features_and_stage_v11_conversion_schemas() {
    let source = r#"
app "SurfaceFeatureWalk" {
  layout workspace {
    <div class="grid">
      <actor-slot name="board" />
      <actor-slot name="inspector" />
    </div>
  }

  type RawJson = json;

  record Card {
    id: text;
    title: text;
  }

  actor kanban {
    state raw: RawJson = "\"decoded\"";
    state status: text = "idle";

    interaction transfer {
      source text;
      target text;
      placement container;
      keyboard linear-horizontal;
      accept(item, destination) = item != destination;
      drop moved;
    }

    action moved(item: text, destination: text) {
      set status = destination;
    }

    view in board {
      <div drag:surface={transfer}>
        <section drag:target={transfer} drag:key={"col-a"} drag:value={"col-a"} drag:label={"Col A"}>
          <button drag:source={transfer} drag:key={"card-1"} drag:value={"card-1"} drag:label={"Card 1"}>Card</button>
        </section>
      </div>
    }

    view in inspector {
      <p>{value_or(decode_json::<text>(raw), "fallback")}</p>
    }
  }
}
"#;
    let policy = minimal_policy(&["kanban"]);
    let bundle = compile_wasm(
        source,
        &policy,
        Profile::Legacy,
        &WasmEmitOptions {
            minify_js: false,
            ..WasmEmitOptions::default()
        },
    )
    .expect("compile surface feature walk app");

    // WIR v11 with profile byte and conversion type_table populated before section 10.
    let ver = u32::from_le_bytes(bundle.app_wir[4..8].try_into().unwrap());
    assert_eq!(ver, WIR_LAYOUT_VERSION);
    assert_eq!(bundle.manifest.wir_version, WIR_LAYOUT_VERSION);

    // DomShellFeatures must detect drag from the named surface view.
    assert!(
        bundle.manifest.dom_shell_features.has_drag,
        "DomShellFeatures must walk actor.surfaces and enable has_drag"
    );
    assert!(bundle.dom_shell_mjs.contains("findContainingActorRoot("));
    assert!(bundle.dom_shell_mjs.contains("hitTestDragTarget("));
    assert_valid_es_module("surface drag dom-shell.mjs", &bundle.dom_shell_mjs);

    // Verify `$decode_json:0` was interned into the string table while staging section 10.
    let wir_str = String::from_utf8_lossy(&bundle.app_wir);
    assert!(
        wir_str.contains("$decode_json:0"),
        "WIR1 v11 must intern conversion type_table index for decode_json inside named surface"
    );
}

#[test]
fn embed_surfaces_without_layout_nodes_omit_layout_tree_and_html_but_emit_v11() {
    let source = r#"
app "EmbedHostSurfaces" {
  layout workspace;

  headless actor sync_worker {
    state active: bool = true;
  }

  actor panel {
    state label: text = "Ready";
    view in host_header { <header>{label}</header> }
    view in host_footer { <footer>{label}</footer> }
  }
}
"#;
    let policy = minimal_policy(&["sync_worker", "panel"]);
    let bundle = compile_wasm(source, &policy, Profile::Legacy, &WasmEmitOptions::embed())
        .expect("compile embed surfaces bundle");

    assert!(bundle.index_html.is_none());
    assert_eq!(bundle.manifest.wir_version, WIR_LAYOUT_VERSION);
    assert_eq!(bundle.manifest.surfaces.len(), 2);
    assert_eq!(bundle.manifest.surfaces[0].slot_id, "host_header");
    assert_eq!(bundle.manifest.surfaces[1].slot_id, "host_footer");
    assert!(bundle.manifest.layout_tree.is_empty());
    assert!(bundle.manifest.layout_html.is_none());

    let manifest_val: serde_json::Value =
        serde_json::from_str(&bundle.manifest_json).expect("parse embed manifest");
    assert!(manifest_val.get("surfaces").is_some());
    assert!(manifest_val.get("layout_tree").is_none());
    assert!(manifest_val.get("layout_html").is_none());
}

#[test]
fn p8_actor_modules_manifest_and_layout_html_sanitization_behave_deterministically() {
    // 1. RuntimeRefs with P8 actor_modules round-trips cleanly.
    let refs = RuntimeRefs {
        actor_wasm: "./actor_wasm_runtime.wasm".to_owned(),
        broker_wasm: "./fetch_broker_wasm.wasm".to_owned(),
        wir: None,
        css: "./app.css".to_owned(),
        dom_shell: "./dom-shell.mjs".to_owned(),
        stream_swap: None,
        actor_modules: Some(vec![
            ActorModuleRef {
                actor_idx: 0,
                actor_name: "coordinator".to_owned(),
                wasm: "./actors/coordinator.wasm".to_owned(),
                sha256: "a".repeat(64),
                needs_wir: false,
                wir: None,
                headless: true,
            },
            ActorModuleRef {
                actor_idx: 1,
                actor_name: "chrome".to_owned(),
                wasm: "./actors/chrome.wasm".to_owned(),
                sha256: "b".repeat(64),
                needs_wir: true,
                wir: Some("./actors/chrome.wir".to_owned()),
                headless: false,
            },
        ]),
    };
    let json = serde_json::to_string(&refs).expect("serialize RuntimeRefs with actor_modules");
    assert!(json.contains("\"actor_modules\""));
    assert!(json.contains("\"headless\":true"));
    assert!(!json.contains("\"headless\":false"));
    let back: RuntimeRefs = serde_json::from_str(&json).expect("deserialize RuntimeRefs");
    assert_eq!(back, refs);

    // 2. render_layout_html escapes HTML and strips unsafe tags/attributes defensively.
    let tree = vec![LayoutManifestNode::Element {
        tag: "div".to_owned(),
        attrs: vec![
            ("class".to_owned(), "a\"b<c>".to_owned()),
            ("style".to_owned(), "color:red".to_owned()),
            ("onclick".to_owned(), "alert(1)".to_owned()),
        ],
        children: vec![
            LayoutManifestNode::Element {
                tag: "script".to_owned(),
                attrs: Vec::new(),
                children: vec![LayoutManifestNode::Text {
                    text: "alert(1)".to_owned(),
                }],
            },
            LayoutManifestNode::Text {
                text: "Safe <text> & \"quotes\"".to_owned(),
            },
            LayoutManifestNode::Element {
                tag: "hr".to_owned(),
                attrs: Vec::new(),
                children: Vec::new(),
            },
            LayoutManifestNode::Slot {
                slot_id: "main_slot".to_owned(),
            },
        ],
    }];
    let html = render_layout_html(&tree);
    assert_eq!(
        html,
        "<div class=\"a&quot;b&lt;c&gt;\">Safe &lt;text&gt; &amp; &quot;quotes&quot;<hr><div data-wodget-slot=\"main_slot\"></div></div>"
    );
    assert!(!html.contains("<script"));
    assert!(!html.contains("style="));
    assert!(!html.contains("onclick="));

    // 3. CSR dom-shell without hydration still includes op 16 & P8 actor_modules while tree-shaking op 17.
    let csr_shell = dom_shell::emit_for_unminified(dom_shell::DomShellFeatures::default());
    assert!(csr_shell.contains("else if (op === 16)"));
    assert!(!csr_shell.contains("else if (op === 17)"));
    assert!(csr_shell.contains("runtimeRefs.actor_modules"));
    assert_valid_es_module("default CSR dom-shell.mjs", &csr_shell);
}
