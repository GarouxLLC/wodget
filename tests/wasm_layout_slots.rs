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
        document: None,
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
    let legacy_opts = WasmEmitOptions {
        per_actor_isolation: false,
        ..WasmEmitOptions::default()
    };
    let plain_bundle = compile_wasm(plain_src, &plain_policy, Profile::Legacy, &legacy_opts)
        .expect("compile plain legacy app");

    let plain_wir = plain_bundle.app_wir.as_deref().expect("shared app.wir");
    assert_eq!(&plain_wir[0..4], WIR_MAGIC);
    let plain_ver = u32::from_le_bytes(plain_wir[4..8].try_into().unwrap());
    assert_eq!(plain_ver, WIR_VERSION);
    assert_eq!(plain_bundle.manifest.wir_version, WIR_VERSION);
    assert_eq!(
        plain_bundle.manifest.actor_isolation,
        Some(wodget::wasm::ActorIsolationMode::Shared)
    );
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
    let cap_bundle = compile_wasm(cap_src, &cap_policy, Profile::Legacy, &legacy_opts)
        .expect("compile legacy cap app");
    let cap_wir = cap_bundle.app_wir.as_deref().expect("shared cap app.wir");
    let cap_ver = u32::from_le_bytes(cap_wir[4..8].try_into().unwrap());
    assert_eq!(cap_ver, WIR_CAP_TABLE_VERSION);
    assert_eq!(cap_bundle.manifest.wir_version, WIR_CAP_TABLE_VERSION);
    assert!(cap_bundle.manifest.surfaces.is_empty());
    assert!(cap_bundle.manifest.layout_tree.is_empty());
    assert!(cap_bundle.manifest.layout_html.is_none());
    assert!(cap_bundle.manifest.runtime.actor_modules.is_none());
    assert!(cap_bundle.manifest.relays.is_none());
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

        // 1. Default per-actor mode emits WIR1 v12 slices (no aggregate app.wir) with exact profile byte
        assert!(bundle.app_wir.is_none());
        assert_eq!(bundle.manifest.runtime.wir, None);
        assert_eq!(
            bundle.manifest.actor_isolation,
            Some(wodget::wasm::ActorIsolationMode::PerActor)
        );
        for idx in 0..3 {
            let slice = bundle
                .binary_files
                .get(&format!("actor-{idx}.wir"))
                .expect("per-actor slice");
            assert!(slice.len() >= 9);
            assert_eq!(&slice[0..4], WIR_MAGIC);
            let ver = u32::from_le_bytes(slice[4..8].try_into().unwrap());
            assert_eq!(ver, wodget::wasm::ir_encode::WIR_STORE_SCHEMA_VERSION);
            assert_eq!(slice[8], expected_profile_byte);
        }
        assert_eq!(
            bundle.manifest.wir_version,
            wodget::wasm::ir_encode::WIR_STORE_SCHEMA_VERSION
        );
        assert_eq!(bundle.manifest.value_profile, profile);
        assert_eq!(bundle.manifest.actor_count, 3);

        // Explicit shared opt-out preserves WIR1 v11 header & profile byte on app.wir.
        let shared_bundle = compile_wasm(
            source,
            &policy,
            Profile::Legacy,
            &WasmEmitOptions {
                value_profile: Some(profile),
                enable_ssr: true,
                minify_js: false,
                per_actor_isolation: false,
                ..WasmEmitOptions::default()
            },
        )
        .expect("compile shared static layout WASM bundle");
        let shared_wir = shared_bundle.app_wir.as_deref().expect("shared app.wir");
        assert!(shared_wir.len() >= 9);
        assert_eq!(&shared_wir[0..4], WIR_MAGIC);
        let ver = u32::from_le_bytes(shared_wir[4..8].try_into().unwrap());
        assert_eq!(ver, WIR_LAYOUT_VERSION);
        assert_eq!(shared_wir[8], expected_profile_byte);
        assert_eq!(shared_bundle.manifest.wir_version, WIR_LAYOUT_VERSION);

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

        // Round-trip manifest JSON cleanly (default per-actor isolation populates actor_modules).
        let reparsed: wodget::wasm::WasmManifest =
            serde_json::from_str(&bundle.manifest_json).expect("reparse manifest.json");
        assert_eq!(reparsed.surfaces, bundle.manifest.surfaces);
        assert_eq!(reparsed.layout_tree, bundle.manifest.layout_tree);
        assert_eq!(reparsed.layout_html, bundle.manifest.layout_html);
        assert_eq!(
            reparsed.runtime.actor_modules,
            bundle.manifest.runtime.actor_modules
        );
        let mods = reparsed
            .runtime
            .actor_modules
            .as_ref()
            .expect("default per-actor isolation emits actor_modules");
        assert_eq!(mods.len(), 3);
        assert!(mods[0].headless);
        assert!(!mods[1].headless);
        assert!(!mods[2].headless);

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

    // Per-actor WIR v12 slice with profile byte and conversion type_table populated before section 10.
    assert!(bundle.app_wir.is_none());
    let slice0 = bundle.binary_files.get("actor-0.wir").expect("actor-0.wir");
    let ver = u32::from_le_bytes(slice0[4..8].try_into().unwrap());
    assert_eq!(ver, wodget::wasm::ir_encode::WIR_STORE_SCHEMA_VERSION);
    assert_eq!(
        bundle.manifest.wir_version,
        wodget::wasm::ir_encode::WIR_STORE_SCHEMA_VERSION
    );

    // DomShellFeatures must detect drag from the named surface view and emit lazy adapters/drag.mjs.
    assert!(
        bundle.manifest.dom_shell_features.has_drag,
        "DomShellFeatures must walk actor.surfaces and enable has_drag"
    );
    assert!(bundle.dom_shell_mjs.contains("findContainingActorRoot("));
    assert!(!bundle.dom_shell_mjs.contains("hitTestDragTarget("));
    let drag_adapter = bundle
        .extra_text_files
        .get("adapters/drag.mjs")
        .expect("drag surface bundle must emit standalone adapters/drag.mjs");
    assert!(drag_adapter.contains("hitTestDragTarget("));
    assert!(bundle.manifest.runtime.adapters.contains_key("drag"));
    assert_valid_es_module("surface drag dom-shell.mjs", &bundle.dom_shell_mjs);
    assert_valid_es_module("surface drag adapters/drag.mjs", drag_adapter);

    // Verify `$decode_json:0` was interned into the string table while staging section 10.
    let wir_str = String::from_utf8_lossy(slice0);
    assert!(
        wir_str.contains("$decode_json:0"),
        "WIR slice must intern conversion type_table index for decode_json inside named surface"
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
    assert!(bundle.app_wir.is_none());
    assert_eq!(
        bundle.manifest.actor_isolation,
        Some(wodget::wasm::ActorIsolationMode::PerActor)
    );
    assert_eq!(
        bundle.manifest.wir_version,
        wodget::wasm::ir_encode::WIR_STORE_SCHEMA_VERSION
    );
    assert_eq!(bundle.manifest.surfaces.len(), 2);
    assert_eq!(bundle.manifest.surfaces[0].slot_id, "host_header");
    assert_eq!(bundle.manifest.surfaces[1].slot_id, "host_footer");
    assert!(bundle.manifest.layout_tree.is_empty());
    assert!(bundle.manifest.layout_html.is_none());

    let shared_embed = compile_wasm(
        source,
        &policy,
        Profile::Legacy,
        &WasmEmitOptions {
            per_actor_isolation: false,
            ..WasmEmitOptions::embed()
        },
    )
    .expect("compile shared embed surfaces bundle");
    assert_eq!(shared_embed.manifest.wir_version, WIR_LAYOUT_VERSION);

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
                required_capabilities: None,
            },
            ActorModuleRef {
                actor_idx: 1,
                actor_name: "chrome".to_owned(),
                wasm: "./actors/chrome.wasm".to_owned(),
                sha256: "b".repeat(64),
                needs_wir: true,
                wir: Some("./actors/chrome.wir".to_owned()),
                headless: false,
                required_capabilities: None,
            },
        ]),
        adapters: std::collections::BTreeMap::new(),
    };
    let json = serde_json::to_string(&refs).expect("serialize RuntimeRefs with actor_modules");
    assert!(json.contains("\"actor_modules\""));
    assert!(json.contains("\"headless\":true"));
    assert!(!json.contains("\"headless\":false"));
    let back: RuntimeRefs = serde_json::from_str(&json).expect("deserialize RuntimeRefs");
    assert_eq!(back, refs);

    // 2. render_layout_html enforces the exact 21-tag structural allowlist,
    // closed attribute allowlist, strict slot IDs, deduplication, and bounds.
    let tree = vec![LayoutManifestNode::Element {
        tag: "div".to_owned(),
        attrs: vec![
            ("class".to_owned(), "a\"b<c>".to_owned()),
            ("id".to_owned(), "shell-id".to_owned()),
            ("role".to_owned(), "region".to_owned()),
            ("aria-label".to_owned(), "Main".to_owned()),
            ("data-theme".to_owned(), "dark".to_owned()),
            ("style".to_owned(), "color:red".to_owned()),
            ("onclick".to_owned(), "alert(1)".to_owned()),
            ("href".to_owned(), "javascript:alert(1)".to_owned()),
            ("data-wodget-slot".to_owned(), "spoof".to_owned()),
            ("data-wodget".to_owned(), "1".to_owned()),
            ("data-actor-root".to_owned(), "spoof".to_owned()),
            ("data-compartment".to_owned(), "spoof".to_owned()),
            ("data-ifc-actor".to_owned(), "spoof".to_owned()),
        ],
        children: vec![
            LayoutManifestNode::Element {
                tag: "script".to_owned(),
                attrs: Vec::new(),
                children: vec![LayoutManifestNode::Text {
                    text: "alert(1)".to_owned(),
                }],
            },
            LayoutManifestNode::Element {
                tag: "a".to_owned(),
                attrs: vec![("class".to_owned(), "bad-link".to_owned())],
                children: vec![LayoutManifestNode::Text {
                    text: "nope".to_owned(),
                }],
            },
            LayoutManifestNode::Element {
                tag: "form".to_owned(),
                attrs: Vec::new(),
                children: Vec::new(),
            },
            LayoutManifestNode::Element {
                tag: "input".to_owned(),
                attrs: Vec::new(),
                children: Vec::new(),
            },
            LayoutManifestNode::Element {
                tag: "hr".to_owned(),
                attrs: Vec::new(),
                children: Vec::new(),
            },
            LayoutManifestNode::Text {
                text: "Safe <text> & \"quotes\"".to_owned(),
            },
            LayoutManifestNode::Element {
                tag: "figcaption".to_owned(),
                attrs: Vec::new(),
                children: vec![LayoutManifestNode::Text {
                    text: "Cap".to_owned(),
                }],
            },
            LayoutManifestNode::Slot {
                slot_id: "main_slot".to_owned(),
            },
            // Duplicate slot and invalid slot_id must not be emitted.
            LayoutManifestNode::Slot {
                slot_id: "main_slot".to_owned(),
            },
            LayoutManifestNode::Slot {
                slot_id: "9bad".to_owned(),
            },
        ],
    }];
    let html = render_layout_html(&tree);
    assert_eq!(
        html,
        "<div class=\"a&quot;b&lt;c&gt;\" id=\"shell-id\" role=\"region\" aria-label=\"Main\" data-theme=\"dark\">Safe &lt;text&gt; &amp; &quot;quotes&quot;<figcaption>Cap</figcaption><div data-wodget-slot=\"main_slot\"></div></div>"
    );
    assert!(!html.contains("<script"));
    assert!(!html.contains("<a "));
    assert!(!html.contains("<form"));
    assert!(!html.contains("<input"));
    assert!(!html.contains("<hr"));
    assert!(!html.contains("style="));
    assert!(!html.contains("onclick="));
    assert!(!html.contains("href="));
    assert!(!html.contains("data-actor-root"));
    assert!(!html.contains("data-compartment"));
    assert!(!html.contains("data-ifc-actor"));
    assert_eq!(html.matches("data-wodget-slot=").count(), 1);

    // 3. CSR dom-shell without hydration still includes op 16, P8 actor_modules,
    // and sha256Hex while tree-shaking op 17.
    let csr_shell = dom_shell::emit_for_unminified(dom_shell::DomShellFeatures::default());
    assert!(csr_shell.contains("else if (op === 16)"));
    assert!(!csr_shell.contains("else if (op === 17)"));
    assert!(csr_shell.contains("runtimeRefs.actor_modules"));
    assert!(
        csr_shell.contains("async function sha256Hex("),
        "default CSR dom-shell.mjs must always emit sha256Hex for actor_modules verification"
    );
    assert_valid_es_module("default CSR dom-shell.mjs", &csr_shell);
}

#[test]
fn render_layout_html_enforces_exact_21_tags_and_depth_node_slot_bounds() {
    let allowed_tags = [
        "div",
        "section",
        "main",
        "header",
        "footer",
        "nav",
        "aside",
        "article",
        "span",
        "p",
        "h1",
        "h2",
        "h3",
        "h4",
        "h5",
        "h6",
        "ul",
        "ol",
        "li",
        "figure",
        "figcaption",
    ];
    assert_eq!(allowed_tags.len(), 21);
    let nodes: Vec<LayoutManifestNode> = allowed_tags
        .iter()
        .map(|t| LayoutManifestNode::Element {
            tag: (*t).to_owned(),
            attrs: Vec::new(),
            children: Vec::new(),
        })
        .collect();
    let html = render_layout_html(&nodes);
    for t in allowed_tags {
        assert!(
            html.contains(&format!("<{t}></{t}>")),
            "allowed layout tag <{t}> must render"
        );
    }

    // Depth bound: 33 nested <div>s must stop at depth 32.
    let mut deep = LayoutManifestNode::Element {
        tag: "div".to_owned(),
        attrs: vec![("id".to_owned(), "d33".to_owned())],
        children: Vec::new(),
    };
    for lvl in (1..=32).rev() {
        deep = LayoutManifestNode::Element {
            tag: "div".to_owned(),
            attrs: vec![("id".to_owned(), format!("d{lvl}"))],
            children: vec![deep],
        };
    }
    let deep_html = render_layout_html(&[deep]);
    assert!(deep_html.contains("id=\"d32\""));
    assert!(!deep_html.contains("id=\"d33\""));

    // Node bound: 520 sibling <span>s must cap at 512 nodes.
    let many_nodes: Vec<LayoutManifestNode> = (0..520)
        .map(|i| LayoutManifestNode::Element {
            tag: "span".to_owned(),
            attrs: vec![("id".to_owned(), format!("n{i}"))],
            children: Vec::new(),
        })
        .collect();
    let many_html = render_layout_html(&many_nodes);
    assert_eq!(many_html.matches("<span ").count(), 512);
    assert!(many_html.contains("id=\"n511\""));
    assert!(!many_html.contains("id=\"n512\""));

    // Slot bound: 70 distinct slots must cap at 64 slots.
    let many_slots: Vec<LayoutManifestNode> = (0..70)
        .map(|i| LayoutManifestNode::Slot {
            slot_id: format!("slot_{i}"),
        })
        .collect();
    let slots_html = render_layout_html(&many_slots);
    assert_eq!(slots_html.matches("data-wodget-slot=").count(), 64);
    assert!(slots_html.contains("data-wodget-slot=\"slot_63\""));
    assert!(!slots_html.contains("data-wodget-slot=\"slot_64\""));
}

#[test]
fn stage1_remediation_hardens_shell_slots_skeleton_actor_modules_and_surfaces() {
    let shell = dom_shell::emit_all_unminified();
    assert_valid_es_module("hardened full dom-shell.mjs", &shell);
    assert_csp_clean_js("hardened full dom-shell.mjs", &shell);

    let swap_js = dom_shell::emit_stream_swap_mjs_unminified();
    assert_csp_clean_js("hardened stream-swap.mjs", &swap_js);

    // P0-1: stream-swap.mjs, flushSwaps, and BindSlotRoot reject nested [data-wodget-slot] decoys.
    assert!(swap_js.contains("function hasSlotAncestorWithin(el, root)"));
    assert!(swap_js.contains("function findTopLevelSlot(root, slotId)"));
    assert!(swap_js.contains("|| findTopLevelSlot(root, slotId);"));
    assert!(!swap_js.contains("root.querySelector(`[data-wodget-slot=\"${slotId}\"]`)"));

    assert!(shell.contains("function hasSlotAncestorWithin(el, root)"));
    assert!(shell.contains("if (hasSlotAncestorWithin(cand, rootEl)) continue;"));
    assert!(
        !shell.contains("rootEl.querySelector(`[data-wodget-slot=\"${slotId}\"]`)"),
        "flushSwaps must not use raw rootEl.querySelector for [data-wodget-slot]"
    );

    // P0-1: op 4 SetAttr rejects reserved shell attributes (except controlled data-wodget-cid).
    assert!(shell.contains("function isReservedShellAttr(name, allowWodgetCid = false)"));
    assert!(shell.contains("} else if (isReservedShellAttr(k, true)) {"));
    assert!(shell.contains("reserved attribute SetAttr denied"));

    // P0-2: op 16 & op 17 fail closed unconditionally without slotOwners.size > 0 && and verify actor_names.
    assert!(
        !shell.contains("slotOwners.size > 0 &&"),
        "op 16 and op 17 must fail closed unconditionally when slotOwners is empty"
    );
    assert!(shell.contains("function actorNameMatchesManifest(actorIdx, name)"));
    assert!(shell.contains("|| slotOwners.get(slotId) !== actorIdx"));
    assert!(shell.contains("|| !actorNameMatchesManifest(actorIdx, name)"));
    assert!(shell.contains("if (slotOwners.get(slotId) !== actorIdx)"));
    assert!(shell.contains("if (!actorNameMatchesManifest(actorIdx, name))"));

    // P0-3: Closed 21-tag allowlist, closed attr allowlist, bounds, and fail-closed buildLayoutSkeleton.
    assert!(!shell.contains("UNSAFE_LAYOUT_TAGS"));
    assert!(shell.contains("const ALLOWED_LAYOUT_TAGS = new Set(["));
    assert!(shell.contains("const MAX_LAYOUT_DEPTH = 32;"));
    assert!(shell.contains("const MAX_LAYOUT_NODES = 512;"));
    assert!(shell.contains("const MAX_LAYOUT_SLOTS = 64;"));
    assert!(shell.contains("function isAllowedLayoutAttr(name)"));
    assert!(shell.contains("LAYOUT_INVALID: disallowed layout tag"));
    assert!(shell.contains("LAYOUT_INVALID: disallowed layout attribute"));
    assert!(shell.contains("LAYOUT_INVALID: duplicate layout slot_id"));
    assert!(shell.contains("LAYOUT_INVALID: layout_tree exceeds maximum depth"));
    assert!(shell.contains("LAYOUT_INVALID: layout_tree exceeds maximum node count"));
    assert!(shell.contains("LAYOUT_INVALID: layout_tree exceeds maximum slot count"));

    // P0-4: actor_modules validation, sha256 verification before compile, and Stage 1 multi-module fail-closed.
    assert!(shell.contains("const SHA256_HEX_RE = /^[0-9a-f]{64}$/;"));
    assert!(shell.contains("async function loadVerifiedWasmModule("));
    assert!(shell.contains("INVALID_ACTOR_MODULES"));
    assert!(shell.contains("ACTOR_MODULE_DIGEST_MISMATCH"));
    assert!(shell.contains("MULTI_ACTOR_WASM_UNSUPPORTED"));
    assert!(
        !shell.contains("extraActorRuntimes"),
        "Stage 1 must fail closed on distinct multi-module actor_modules rather than running colliding extraActorRuntimes"
    );
    let verify_pos = shell
        .find("const actual = await sha256Hex(snapshot);")
        .expect("loadVerifiedWasmModule must hash snapshot");
    let compile_pos = shell[verify_pos..]
        .find("const mod = await WebAssembly.compile(snapshot);")
        .expect("loadVerifiedWasmModule must compile snapshot after hash check");
    assert!(
        shell[verify_pos..verify_pos + compile_pos].contains("ACTOR_MODULE_DIGEST_MISMATCH"),
        "loadVerifiedWasmModule must reject digest mismatch BEFORE WebAssembly.compile"
    );

    // P1-2: Unconditional config.surfaces validation, same-actor nesting rejection, root/body/html/detached/mountedRoots checks.
    assert!(!shell.contains("nestsWithOtherActorRoot"));
    assert!(shell.contains("function nestsWithAnyActorRoot(candidateEl)"));
    assert!(
        !shell
            .contains("a.actorIdx !== b.actorIdx && (a.el.contains(b.el) || b.el.contains(a.el))"),
        "initDeclaredSurfaces must reject nesting across ALL surface pairs including same-actor pairs"
    );
    assert!(
        shell.contains(
            "function invalidSurface(detail) { shellFailure('SURFACE_INVALID', detail); }"
        )
    );
    assert!(shell.contains("invalidSurface('manifest.surfaces must be an array')"));
    assert!(shell.contains(
        "function conflictingSurface(detail) { shellFailure('SURFACE_CONFLICT', detail); }"
    ));
    assert!(shell.contains("conflictingSurface(`duplicate declared surface slot"));
    assert!(shell.contains("el === rootEl"));
    assert!(shell.contains("el.contains(rootEl)"));
    assert!(shell.contains("el === document.documentElement || el === document.body"));
    assert!(shell.contains("mountedRoots.has(el) || el._isActorRoot"));
    assert!(shell.contains("rootEl.isConnected && !el.isConnected"));
    assert!(shell.contains("mountedRoots.add(item.el);"));
    assert!(shell.contains("mountedRoots.delete(sEl);"));

    // P1-3: Shared clearHostSurfaceElements helper invoked across unmount + all 4 hydration fallback/error paths.
    assert!(shell.contains(
        "function clearHostSurfaceElements(releaseMounted = false, preserveChildren = false)"
    ));
    assert!(
        shell.matches("clearHostSurfaceElements(").count() >= 6,
        "clearHostSurfaceElements must be defined once and called in unmount() plus all 4 hydration fallback/error paths"
    );

    // P2-1: flushSwaps validates both slotId and tplPrefix against /^[A-Za-z0-9_-]{1,64}$/.
    assert!(shell.contains("const swapTokenRe = /^[A-Za-z0-9_-]{1,64}$/;"));
    assert!(shell.contains("if (!slotId || !swapTokenRe.test(slotId)) continue;"));
    assert!(shell.contains("if (tplPrefix && !swapTokenRe.test(tplPrefix)) continue;"));

    // P2-5: dom-shell enforces per-actor (64) and total (1023) surface limits while keeping layout_tree at 64.
    assert!(shell.contains("const MAX_SURFACES_PER_ACTOR = 64;"));
    assert!(shell.contains("const MAX_TOTAL_SURFACES = 1023;"));
    assert!(shell.contains("exceeds maximum total surface count"));
    assert!(shell.contains("exceeds maximum surface count"));

    // P2-6: dom-shell layout attribute validation enforces <= 64 bytes and strict lowercase ASCII.
    assert!(
        shell.contains("if (typeof name !== 'string' || !name || name.length > 64) return false;")
    );
    assert!(shell.contains("const k = pair[0];"));
    assert!(!shell.contains("const k = pair[0].toLowerCase();"));
}

#[test]
fn p2_6_layout_attr_64_byte_limit_and_lowercase_parity_across_parser_manifest_and_shell() {
    let ok_data_64 = format!("data-{}", "a".repeat(59));
    let ok_aria_64 = format!("aria-{}", "a".repeat(59));
    let bad_data_65 = format!("data-{}", "a".repeat(60));
    let bad_aria_65 = format!("aria-{}", "a".repeat(60));
    assert_eq!(ok_data_64.len(), 64);
    assert_eq!(ok_aria_64.len(), 64);
    assert_eq!(bad_data_65.len(), 65);
    assert_eq!(bad_aria_65.len(), 65);

    // 1. 64-byte lowercase `data-*` and `aria-*` succeed at parse, compile, and render_layout_html.
    let ok_src = format!(
        r#"
app "AttrLen64" {{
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
    wodget::parser::parse(&ok_src).expect("64-byte layout attr names must parse");
    let policy = minimal_policy(&["panel"]);
    let bundle = compile_wasm(
        &ok_src,
        &policy,
        Profile::Legacy,
        &WasmEmitOptions::default(),
    )
    .expect("64-byte layout attr names must compile to WASM");
    let layout_html = bundle
        .manifest
        .layout_html
        .as_deref()
        .expect("layout_html emitted");
    assert!(layout_html.contains(&format!("{ok_data_64}=\"ok\"")));
    assert!(layout_html.contains(&format!("{ok_aria_64}=\"ok\"")));

    // 2. 65-byte `data-*`/`aria-*` and uppercase attrs fail at parser::parse AND are rejected by render_layout_html.
    for bad_attr in [
        bad_data_65.as_str(),
        bad_aria_65.as_str(),
        "CLASS",
        "Data-Theme",
        "Aria-Label",
    ] {
        let bad_src = format!(
            r#"
app "BadAttr" {{
  layout workspace {{
    <div {bad_attr}="x"><actor-slot name="main" /></div>
  }}
  actor panel {{
    view in main {{ <p>ok</p> }}
  }}
}}
"#
        );
        let err = wodget::parser::parse(&bad_src)
            .expect_err(&format!("parser must reject layout attr `{bad_attr}`"));
        assert!(
            err.message.contains("disallowed attribute"),
            "unexpected parse error for `{bad_attr}`: {err:?}"
        );

        let rendered = render_layout_html(&[LayoutManifestNode::Element {
            tag: "div".to_owned(),
            attrs: vec![
                (ok_data_64.clone(), "keep".to_owned()),
                (bad_attr.to_owned(), "drop".to_owned()),
            ],
            children: Vec::new(),
        }]);
        assert!(rendered.contains(&format!("{ok_data_64}=\"keep\"")));
        assert!(
            !rendered.contains(bad_attr) && !rendered.contains("=\"drop\""),
            "render_layout_html must reject `{bad_attr}`, got: {rendered}"
        );
    }
}
