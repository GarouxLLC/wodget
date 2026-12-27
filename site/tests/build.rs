//! Builds the site from this repository's real guide and examples, without a
//! compiler for unit checks, plus an in-process isolated-mode compile and SSR
//! prerender check for the real site app.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use wodget_site::repo::Repo;
use wodget_site::site::{self, AppBundle, Demo, Options, PrerenderedRoute, WasmRuntimes};

fn repository() -> Repo {
    Repo::new(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("site/ has a parent"),
    )
}

fn per_actor_manifest_stub() -> Vec<u8> {
    serde_json::json!({
        "actor_isolation": "per_actor",
        "actor_count": 1,
        "runtime_profile": "core",
        "needs_doc_engine": false,
        "runtime": {
            "actor_wasm": "./actor_wasm_runtime_core.wasm",
            "broker_wasm": "./fetch_broker_wasm.wasm",
            "css": "./app.css",
            "dom_shell": "./dom-shell.mjs",
            "actor_modules": [
                {
                    "actor_idx": 0,
                    "actor_name": "site",
                    "wasm": "./actor_wasm_runtime_core.wasm",
                    "sha256": "a6309517d47167bf62b89677048f057cab5cd12e2c822fa9f2df8688261cce4c",
                    "needs_wir": true,
                    "wir": "./actor-0.wir"
                }
            ]
        }
    })
    .to_string()
    .into_bytes()
}

fn shared_manifest_stub() -> Vec<u8> {
    serde_json::json!({
        "actor_isolation": "shared",
        "actor_count": 1,
        "runtime_profile": "core",
        "needs_doc_engine": false,
        "runtime": {
            "actor_wasm": "./actor_wasm_runtime_core.wasm",
            "broker_wasm": "./fetch_broker_wasm.wasm",
            "wir": "./app.wir",
            "css": "./app.css",
            "dom_shell": "./dom-shell.mjs"
        }
    })
    .to_string()
    .into_bytes()
}

/// A stand-in for compiler results in default `per_actor` mode: the site build
/// checks how they are published, not what the compiler produced.
fn demo() -> Demo {
    let stub = |name: &str| (name.to_owned(), Vec::new());
    Demo {
        check_output: "Admitted program; stand-in detail for tests\n".into(),
        app: AppBundle {
            files: BTreeMap::from([
                ("manifest.json".to_owned(), per_actor_manifest_stub()),
                stub("actor-0.wir"),
                stub("app.css"),
                stub("dom-shell.mjs"),
            ]),
            runtime_profile: "core".into(),
            prerendered: BTreeMap::new(),
        },
        wasm: b"\0asm".to_vec(),
        runtimes: WasmRuntimes {
            actor_core: b"\0asm".to_vec(),
            actor_full: b"\0asm".to_vec(),
            broker: b"\0asm".to_vec(),
        },
        catalog: site::Catalog::read(&repository()).unwrap(),
    }
}

fn options(repository: Option<&str>) -> Options {
    Options {
        repository: repository.map(str::to_owned),
        revision: "main".into(),
        base: "/".into(),
    }
}

fn text(site: &site::Site, path: &str) -> String {
    String::from_utf8(site.files[path].clone()).unwrap()
}

#[test]
fn guide_examples_and_notices_build_with_checked_links() {
    let site =
        site::build(&repository(), &options(None), &demo()).unwrap_or_else(|e| panic!("{e}"));
    for page in [
        "index.html",
        "playground.html",
        "overview.html",
        "host.js",
        "preview.html",
        "app/manifest.json",
        "app/actor-0.wir",
        "app/app.css",
        "app/dom-shell.mjs",
        "runtime/actor_wasm_runtime_core.wasm",
        "runtime/actor_wasm_runtime.wasm",
        "runtime/fetch_broker_wasm.wasm",
        "host/wodget.wasm",
        "host/provider.mjs",
        "404.html",
        "docs/index.html",
        "docs/setup.html",
        "docs/hello-world.html",
        "docs/language-tour.html",
        "docs/tutorial.html",
        "docs/language.html",
        "docs/security.html",
        "docs/ssr-and-aot.html",
        "docs/formal-verification.html",
        "docs/building.html",
        "gallery.html",
        "examples/index.html",
        "examples/hello-world/index.html",
        "examples/hello-world/app.wodget.html",
        "examples/hello-world/app.wodget",
        "examples/layout-slots/index.html",
        "examples/layout-slots/app.wodget.html",
        "examples/layout-slots/app.wodget",
        "notices.html",
        "licenses/LICENSE.txt",
        "assets/site.css",
        "site-manifest.json",
    ] {
        assert!(site.files.contains_key(page), "missing {page}");
    }
    for forbidden in ["app/app.js", "app/app.mjs", "app/ses.js", "app/app.wir"] {
        assert!(
            !site.files.contains_key(forbidden),
            "unexpected {forbidden}"
        );
    }
    for page in ["index.html", "playground.html"] {
        let html = text(&site, page);
        assert!(
            html.contains("script-src 'self' 'wasm-unsafe-eval'"),
            "{page} missing strict wasm-unsafe-eval CSP"
        );
        assert!(
            !html.contains("'unsafe-eval'"),
            "{page} must not allow unsafe-eval"
        );
        assert!(!html.contains("ses.js"), "{page} must not load ses.js");
        assert!(
            html.contains(r#"<link rel="preload" href="/app/actor-0.wir" as="fetch""#),
            "{page} must preload manifest-declared actor-0.wir"
        );
        assert!(
            !html.contains("app.wir"),
            "{page} must not preload or reference app.wir in per_actor mode"
        );
        assert!(html.contains("<main id=\"app\" class=\"workspace\"></main>"));
    }
    let preview = text(&site, "preview.html");
    assert!(preview.contains("script-src 'self' blob: 'wasm-unsafe-eval'"));
    assert!(!preview.contains("'unsafe-eval'"));
    let preview_js = text(&site, "host/preview.js");
    assert!(!preview_js.contains("eval("));
    assert!(preview_js.contains("assetBase: 'https://preview.invalid/'"));
    let gallery = text(&site, "gallery.html");
    for needle in [
        "play/themes/index.html",
        "play/components/tabs/index.html",
        "play/components/date-picker/index.html",
        "play/components/data-table/index.html",
        "component/tabs",
        "component/date-picker",
        "component/data-table",
        "play/charts-svg/index.html",
        "play/force-graph/index.html",
        "play/d3-layouts/index.html",
        "play/scatter/index.html",
        "play/tile-map/index.html",
        "play/canvas-board/index.html",
        "play/document-editor/index.html",
        "gallery-component-card-wide",
        "platform.layout.sankey.v1",
        "force_graph",
        "canvas_points",
        "canvas_board",
        "document_editor",
        "tile_map",
    ] {
        assert!(gallery.contains(needle), "gallery.html missing {needle}");
    }
    for forbidden in [
        "play/agent-ui/index.html",
        "flagship",
        "Flagship",
        "opinionated",
        "Opinionated",
        "0 B app.js",
        "0 B <code>app.js</code>",
        "href=\"components\"",
    ] {
        assert!(
            !gallery.contains(forbidden),
            "gallery.html must not contain `{forbidden}`"
        );
    }
    assert!(
        !site.files.contains_key("components.html"),
        "components.html should be replaced by gallery.html#components"
    );
    let ssr_doc = text(&site, "docs/ssr-and-aot.html");
    assert!(ssr_doc.contains("--enable-ssr"));
    assert!(ssr_doc.contains("confirmReplay"));
    let fv_doc = text(&site, "docs/formal-verification.html");
    assert!(fv_doc.contains("FG-01..07"));
    assert!(fv_doc.contains("854"));
    assert!(preview_js.contains("disableAmbientFetch: true"));
    assert!(preview_js.contains("mountOptions.actorWir = actorWir"));
    let provider_js = text(&site, "host/provider.mjs");
    assert!(provider_js.contains("export function compilerCapability("));
    assert!(provider_js.contains("binary_contents"));
    assert!(provider_js.contains("actorWirBytes"));
    assert!(provider_js.contains("actorWasmBytesByFile"));
    assert!(!provider_js.contains("ses.js"));
    let host_js = text(&site, "host.js");
    assert!(!host_js.contains("lockdown("));
    assert!(!host_js.contains("app.wir"));
    assert!(!host_js.contains("\n        wir:"));
    assert!(host_js.contains("import('/app/dom-shell.mjs')"));
    assert!(host_js.contains("const wirFiles = [\"actor-0.wir\"];"));
    assert!(host_js.contains("const actorWasmFiles = [\"actor_wasm_runtime_core.wasm\"];"));
    assert!(host_js.contains("actorWir: actorWir"));
    assert!(host_js.contains("actorWasm: actorWasm"));
    assert!(host_js.contains("fetchBytes('/runtime/fetch_broker_wasm.wasm')"));
    assert!(!host_js.contains("compileWasmUrl"));
    assert!(host_js.contains("compilerCapability"));
    let home = text(&site, "overview.html");
    assert!(home.contains("<span class=\"verdict-ok\">Admitted program</span>"));
    assert!(home.contains("src=\"play/hello-world/index.html\""));
    assert!(home.contains("Built from this source by compile-wasm"));
    assert!(home.contains("compile-wasm examples/hello-world/app.wodget"));
    assert!(!home.contains("compile-web"));
    assert!(home.contains("Focus your review on the code that counts."));
    assert!(!home.contains("id=\"limits-title\""));
    assert!(!home.contains("isolation boundary") && !home.contains("exploratory"));
    // The hand-written chapter navigation line is replaced by the site's own.
    let tour = text(&site, "docs/language-tour.html");
    assert!(!tour.contains("Previous: <a"));
    assert!(tour.contains("rel=\"prev\""));
    // Without a repository URL, out-of-site paths are shown but not linked.
    assert!(!site.unlinked.is_empty());
    assert!(text(&site, "docs/setup.html").contains("class=\"repo-ref\""));
}

#[test]
fn search_llms_errors_why_and_playground_links_are_published() {
    let site = site::build(&repository(), &options(None), &demo()).unwrap();
    let version = site::Catalog::read(&repository()).unwrap().version;
    assert!(version.starts_with("0."));
    // Every page shows the version and offers search.
    for page in ["overview.html", "index.html", "docs/setup.html", "why.html"] {
        let html = text(&site, page);
        assert!(html.contains(&format!(">v{version}</span>")), "{page}");
        assert!(html.contains("class=\"search-button\""), "{page}");
        assert!(html.contains("assets/search.js"), "{page}");
    }
    // Guide snippets marked `example=KEY` open the playground.
    assert!(
        text(&site, "docs/hello-world.html").contains("href=\"../playground?example=hello-world\"")
    );
    assert!(text(&site, "docs/tutorial.html").contains("href=\"../playground?example=notebook\""));
    assert!(text(&site, "why.html").contains("href=\"playground?example=benefits-intake\""));
    // The search index covers guide sections, codes, components and examples.
    let index: serde_json::Value = serde_json::from_str(&text(&site, "search-index.json")).unwrap();
    let urls: Vec<&str> = index["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["u"].as_str().unwrap())
        .collect();
    for url in [
        "docs/building.html#troubleshooting",
        "why.html",
        "errors/CAP_DENIED.html",
        "component/tabs",
        "playground?example=benefits-intake",
        "playground?example=layout-slots",
    ] {
        assert!(urls.contains(&url), "{url} is not in the search index");
    }
    // Diagnostic codes: an index, a page per code, and links to the guide.
    let errors = text(&site, "errors/index.html");
    assert!(errors.contains("href=\"CAP_DENIED.html\""));
    let violation = text(&site, "errors/FLOW_CONTRACT_VIOLATION.html");
    assert!(
        violation.contains("href=\"../docs/building.html\""),
        "{violation}"
    );
    // Text for language models.
    let llms = text(&site, "llms.txt");
    assert!(llms.contains("- [Hello World](docs/hello-world.md)"));
    assert!(llms.contains(&format!("Wodget {version}")));
    assert!(text(&site, "docs/hello-world.md").starts_with("# Hello World"));
    assert!(text(&site, "llms-full.txt").contains("# Why Wodget"));
    // Edit links need a repository.
    assert!(!text(&site, "docs/setup.html").contains("Edit this page"));
}

#[test]
fn repository_links_replace_unlinked_paths() {
    let url = "https://github.com/example/wodget";
    let site = site::build(&repository(), &options(Some(url)), &demo()).unwrap();
    assert!(site.unlinked.is_empty(), "{:?}", site.unlinked);
    let setup = text(&site, "docs/setup.html");
    assert!(setup.contains(&format!("{url}/blob/main/docs/source-extensions.md")));
    assert!(!setup.contains("class=\"repo-ref\""));
    assert!(setup.contains(&format!(
        "href=\"{url}/edit/main/docs/developers/setup.md\">Edit this page"
    )));
    assert!(text(&site, "overview.html").contains(&format!("git clone {url}.git")));
}

#[test]
fn output_is_deterministic() {
    let first = site::build(&repository(), &options(None), &demo()).unwrap();
    let second = site::build(&repository(), &options(None), &demo()).unwrap();
    assert!(first.files == second.files);
}

#[test]
fn a_subpath_base_only_changes_absolute_host_pages() {
    let root = site::build(&repository(), &options(None), &demo()).unwrap();
    let mut nested = options(None);
    nested.base = "/wodget/".into();
    let nested = site::build(&repository(), &nested, &demo()).unwrap();
    let changed: Vec<_> = root
        .files
        .iter()
        .filter(|(path, bytes)| nested.files.get(*path) != Some(*bytes))
        .map(|(path, _)| path.as_str())
        .collect();
    let mut expected = vec![
        "404.html".to_owned(),
        "host.js".to_owned(),
        "index.html".to_owned(),
        "playground.html".to_owned(),
        "preview.html".to_owned(),
        "site-manifest.json".to_owned(),
    ];
    expected.extend(
        wodget_site::components::ENTRIES
            .iter()
            .map(|entry| format!("component/{}.html", entry.key)),
    );
    expected.sort();
    assert_eq!(changed, expected);
    assert!(text(&nested, "404.html").contains("href=\"/wodget/assets/site.css\""));
    // Every component route has a host page, so reloads and shared links work.
    assert!(
        text(&root, "component/tabs.html").contains("src=\"/host.js\"")
            && text(&nested, "component/tabs.html").contains("src=\"/wodget/host.js\"")
    );
    let nested_host = text(&nested, "host.js");
    assert!(nested_host.contains("import('/wodget/app/dom-shell.mjs')"));
    assert!(nested_host.contains("fetchBytes('/wodget/app/' + file)"));
    assert!(nested_host.contains("fetchBytes('/wodget/runtime/' + file)"));
    assert!(nested_host.contains("fetchBytes('/wodget/runtime/fetch_broker_wasm.wasm')"));
    assert!(!nested_host.contains("compileWasmUrl"));
    assert!(!nested_host.contains("app.wir"));
}

#[test]
fn chrome_and_host_css_prevent_header_layout_shifts() {
    let site = site::build(&repository(), &options(None), &demo()).unwrap();
    let chrome = text(&site, "assets/chrome.css");
    assert!(
        chrome.contains("scrollbar-gutter: stable;"),
        "chrome.css must reserve the scrollbar gutter so the centered header does not shift"
    );
    assert!(
        chrome.contains("line-height: 1.6;"),
        "chrome.css must pin header/footer line-height across static and app host pages"
    );
    let host = text(&site, "assets/host.css");
    assert!(
        host.contains("#app {\n  min-height: calc(100vh - var(--header-height));"),
        "host.css must reserve viewport height on #app before WASM mounts"
    );
}

#[test]
fn mobile_nav_dropdown_and_accessibility_are_published() {
    let site = site::build(&repository(), &options(None), &demo()).unwrap();
    assert!(site.files.contains_key("assets/chrome.js"));
    for page in [
        "index.html",
        "docs/index.html",
        "examples/index.html",
        "why.html",
    ] {
        let html = text(&site, page);
        assert!(html.contains("assets/chrome.js"), "{page}");
        assert!(html.contains("id=\"site-nav\""), "{page}");
        assert!(html.contains("aria-label=\"Search\""), "{page}");
        assert!(
            html.contains("class=\"menu-button\""),
            "{page} missing mobile menu toggle"
        );
        assert!(
            html.contains("aria-controls=\"site-nav\""),
            "{page} menu toggle must control #site-nav"
        );
    }
    let chrome = text(&site, "assets/chrome.css");
    assert!(!chrome.contains("overflow-x: auto;\n    scrollbar-width: none;"));
    assert!(chrome.contains("scroll-padding-top:"));
    assert!(chrome.contains("100dvh"));
}

#[test]
fn prerendered_app_pages_embed_per_actor_ssr_html_replay_and_pass_link_check() {
    let mut d = demo();
    d.app
        .files
        .insert("stream-swap.mjs".to_owned(), b"/* swap */".to_vec());
    d.app.prerendered.insert(
        "index.html".to_owned(),
        PrerenderedRoute {
            dom_prefix: "wm-site".to_owned(),
            root_html: r#"<div data-actor-root="site" data-wodget-slot="a0"><section><a href="/wodget/">Home</a><a href="/wodget/playground.html">Playground</a></section></div>"#.to_owned(),
            replay_json: None,
            per_actor_replay_json: BTreeMap::from([(
                0usize,
                r#"{"actor_idx":0,"entries":[{"effect_id":1,"actor":0,"op":"location","body":"{}","kind":"ok","payload":"{\"route\":{\"tag\":\"Home\",\"value\":null}}"}]}"#.to_owned(),
            )]),
        },
    );
    d.app.prerendered.insert(
        "playground.html".to_owned(),
        PrerenderedRoute {
            dom_prefix: "wm-site".to_owned(),
            root_html: r#"<div data-actor-root="site" data-wodget-slot="a0"><section><h1>Playground</h1></section></div>"#.to_owned(),
            replay_json: None,
            per_actor_replay_json: BTreeMap::from([(
                0usize,
                r#"{"actor_idx":0,"entries":[{"effect_id":1,"actor":0,"op":"location","body":"{}","kind":"ok","payload":"{\"route\":{\"tag\":\"Playground\",\"value\":{\"example\":null}}}"}]}"#.to_owned(),
            )]),
        },
    );
    let mut opts = options(None);
    opts.base = "/wodget/".to_owned();
    let site = site::build(&repository(), &opts, &d).unwrap_or_else(|e| panic!("{e}"));
    assert!(site.files.contains_key("app/stream-swap.mjs"));
    let index = text(&site, "index.html");
    assert!(index.contains(r#"<link rel="preload" href="/wodget/app/manifest.json" as="fetch""#));
    assert!(index.contains(r#"<link rel="preload" href="/wodget/app/actor-0.wir" as="fetch""#));
    assert!(!index.contains("app.wir"));
    assert!(index.contains(
        r#"<link rel="preload" href="/wodget/runtime/actor_wasm_runtime_core.wasm" as="fetch""#
    ));
    assert!(index.contains(
        r#"<link rel="preload" href="/wodget/runtime/fetch_broker_wasm.wasm" as="fetch""#
    ));
    assert!(!index.contains(r#"<script src="/wodget/app/stream-swap.mjs"></script>"#));
    assert!(index.contains(
        r#"<main id="app" class="workspace" data-wodget-ssr="true" data-wodget-dom-prefix="wm-site"><div data-actor-root="site" data-wodget-slot="a0">"#
    ));
    assert!(index.contains(
        r#"<script type="application/json" data-wodget-replay="a0" data-wodget-prefix="wm-site">"#
    ));
    assert!(!index.contains(r#"data-wodget-replay="wm-site""#));
    assert!(index.contains("script-src 'self' 'wasm-unsafe-eval'"));
    assert!(!index.contains("'unsafe-inline'"));
    let playground = text(&site, "playground.html");
    assert!(playground.contains(r#"<script src="/wodget/app/stream-swap.mjs"></script>"#));
    assert!(playground.contains(
        r#"<script type="application/json" data-wodget-replay="a0" data-wodget-prefix="wm-site">"#
    ));
    let host_js = text(&site, "host.js");
    assert!(host_js.contains("PopStateEvent('popstate')"));
    assert!(host_js.contains("credentials: 'same-origin'"));
    assert!(!host_js.contains("credentials: 'omit'"));
    assert!(!host_js.contains("app.wir"));
}

#[test]
fn shared_mode_app_bundle_preserves_app_wir_and_shared_replay() {
    let mut d = demo();
    d.app.files = BTreeMap::from([
        ("manifest.json".to_owned(), shared_manifest_stub()),
        ("app.wir".to_owned(), Vec::new()),
        ("app.css".to_owned(), Vec::new()),
        ("dom-shell.mjs".to_owned(), Vec::new()),
    ]);
    d.app.prerendered.insert(
        "index.html".to_owned(),
        PrerenderedRoute {
            dom_prefix: "wm-site".to_owned(),
            root_html: r#"<div data-actor-root="site" data-wodget-slot="a0"><p>Home</p></div>"#
                .to_owned(),
            replay_json: Some(r#"[{"effect_id":1,"actor":0,"op":"location","body":"{}","kind":"ok","payload":"{}"}]"#.to_owned()),
            per_actor_replay_json: BTreeMap::new(),
        },
    );
    let site = site::build(&repository(), &options(None), &d).unwrap_or_else(|e| panic!("{e}"));
    let index = text(&site, "index.html");
    assert!(index.contains(r#"<link rel="preload" href="/app/app.wir" as="fetch""#));
    assert!(index.contains(r#"<script type="application/json" data-wodget-replay="wm-site">"#));
    assert!(!index.contains(r#"data-wodget-replay="a0""#));
    let host_js = text(&site, "host.js");
    assert!(host_js.contains("fetchBytes('/app/app.wir')"));
    assert!(host_js.contains("fetchBytes('/runtime/actor_wasm_runtime_core.wasm')"));
    assert!(host_js.contains("fetchBytes('/runtime/fetch_broker_wasm.wasm')"));
    assert!(!host_js.contains("compileWasmUrl"));
    assert!(host_js.contains("wir: loaded[3]"));
}

#[test]
fn real_site_app_compiles_and_prerenders_in_default_per_actor_mode() {
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("site/ has a parent");
    let repo = Repo::new(repo_root);
    let catalog = site::Catalog::read(&repo).unwrap();

    let mut modules = BTreeMap::new();
    for dir in wodget_site::playground::MODULE_DIRS {
        let native = repo_root.join(dir);
        for entry in fs::read_dir(&native).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".ifc") || name.ends_with(".wodget") {
                let text = fs::read_to_string(entry.path()).unwrap();
                modules.insert(format!("{dir}/{name}"), text.replace("\r\n", "\n"));
            }
        }
    }
    let mut assets = BTreeMap::new();
    let asset_dir = wodget_site::playground::ASSET_DIR;
    for entry in fs::read_dir(repo_root.join(asset_dir)).unwrap().flatten() {
        if entry.file_type().is_ok_and(|k| k.is_file()) {
            let name = entry.file_name().to_string_lossy().into_owned();
            assets.insert(
                format!("{asset_dir}/{name}"),
                fs::read(entry.path()).unwrap(),
            );
        }
    }

    let read = |path: &str| {
        fs::read_to_string(repo_root.join(path))
            .map(|t| t.replace("\r\n", "\n"))
            .map_err(|e| format!("{path}: {e}"))
    };
    let hello = &site::DEMOS[0];
    let hello_source = read(hello.source).unwrap();
    let hello_policy = read(hello.policy).unwrap();
    let hello_contract = read(hello.contract).unwrap();
    let flow_outputs = wodget_site::flow::Outputs {
        written: "checked (1 rules)".into(),
        value: "rejected by value flow".into(),
        control: "rejected by control flow".into(),
    };
    let examples = wodget_site::playground::read_examples(read).unwrap();
    let error_codes = catalog.error_codes();
    let samples = wodget_site::playground::Samples {
        hello_source: &hello_source,
        hello_policy: &hello_policy,
        hello_contract: &hello_contract,
        hello_check: "Admitted program",
        flow: &flow_outputs,
        version: &catalog.version,
        examples: &examples,
        error_codes: &error_codes,
    };
    let content = wodget_site::playground::content(&samples, &modules, None).unwrap();
    let inputs = wodget_site::playground::inputs(
        content,
        &modules,
        "/",
        wodget_site::playground::DEFAULT_REPOSITORY_HOST,
    );

    let work = std::env::temp_dir().join(format!(
        "wodget-site-p45-prerender-test-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&work);
    let input_dir = work.join("inputs");
    let output_dir = work.join("compiled");
    for (rel, text) in &inputs.files {
        let path = rel.split('/').fold(input_dir.clone(), |p, s| p.join(s));
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&path, text).unwrap();
    }
    for (rel, bytes) in &assets {
        let path = rel.split('/').fold(input_dir.clone(), |p, s| p.join(s));
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&path, bytes).unwrap();
    }

    let policy =
        wodget::providers::neutral::admission::read_language_policy(&inputs.files["policy.json"])
            .unwrap();
    let pkg_inputs =
        wodget::providers::neutral::admission::Inputs::parse(&inputs.files["package.json"])
            .unwrap();
    let approval =
        wodget::providers::neutral::admission::parse_policy(&inputs.files["approval.json"])
            .unwrap();
    let linked =
        wodget::source_files::load(&input_dir.join("app.wodget"), Some(&input_dir)).unwrap();
    // Default WasmEmitOptions enables per_actor isolation without a shared-mode exception.
    let options_emit = wodget::wasm::WasmEmitOptions {
        base: wodget::web::ApplicationBase::parse("/").unwrap(),
        embed: true,
        enable_ssr: true,
        value_profile: Some(wodget::wasm::ValueProfile::Complete),
        ..wodget::wasm::WasmEmitOptions::default()
    };
    assert!(options_emit.per_actor_isolation);
    let mut limits = wodget::limits::CompilerLimits::default();
    limits.set("text_bytes", 65_536u64).unwrap();
    let bundle = limits
        .run(|| {
            wodget::wasm::compile_wasm_neutral_linked_with_contract(
                &linked,
                &policy,
                wodget::web::profile::Profile::Uix1,
                &pkg_inputs,
                &approval,
                None,
                &options_emit,
            )
        })
        .unwrap_or_else(|e| panic!("site app compile failed: {}", e.diagnostic));

    assert_eq!(
        bundle.manifest.actor_isolation,
        Some(wodget::wasm::ActorIsolationMode::PerActor)
    );
    assert!(
        bundle.app_wir.is_none(),
        "per_actor bundle must omit app.wir"
    );
    assert!(bundle.binary_files.contains_key("actor-0.wir"));
    assert!(!bundle.binary_files.contains_key("app.wir"));
    assert!(site::declared_wir_paths(&bundle.manifest).unwrap() == vec!["actor-0.wir".to_owned()]);
    for m in bundle.manifest.runtime.actor_modules.as_deref().unwrap() {
        assert!(
            site::is_valid_sha256_hex(&m.sha256),
            "actor_module `{}` must carry real sha256 digest",
            m.actor_name
        );
    }

    bundle.write_to(&output_dir).unwrap();
    assert!(!output_dir.join("app.wir").exists());
    assert!(output_dir.join("actor-0.wir").is_file());

    let ssr_bundle = wodget_ssr::SsrBundle::load_from_dir(&output_dir).unwrap();
    let mut routes: Vec<(String, String)> = vec![
        ("index.html".to_owned(), "/".to_owned()),
        ("playground.html".to_owned(), "/playground".to_owned()),
    ];
    for entry in wodget_site::components::ENTRIES {
        routes.push((
            format!("component/{}.html", entry.key),
            format!("/component/{}", entry.key),
        ));
    }

    let mut prerendered = BTreeMap::new();
    for (output, url_path) in &routes {
        let req = wodget_ssr::SsrRequest::new(url_path, "").with_dom_prefix("wm-site");
        let page = wodget_ssr::prerender_route(&ssr_bundle, &req)
            .unwrap_or_else(|e| panic!("failed to prerender {output} ({url_path}): {e}"));
        assert!(
            page.replay_json.is_none(),
            "{output}: per_actor prerender must not emit shared replay_json"
        );
        assert!(
            page.per_actor_replay_json.contains_key(&0),
            "{output}: per_actor prerender must emit actor 0 replay envelope"
        );
        prerendered.insert(
            output.clone(),
            PrerenderedRoute {
                dom_prefix: page.dom_prefix,
                root_html: page.root_html,
                replay_json: page.replay_json,
                per_actor_replay_json: page.per_actor_replay_json,
            },
        );
    }

    let mut app_files = BTreeMap::new();
    app_files.insert(
        "manifest.json".to_owned(),
        bundle.manifest_json.into_bytes(),
    );
    app_files.insert("app.css".to_owned(), bundle.app_css.into_bytes());
    app_files.insert(
        "dom-shell.mjs".to_owned(),
        bundle.dom_shell_mjs.into_bytes(),
    );
    if let Some(swap) = bundle.extra_text_files.get("stream-swap.mjs") {
        app_files.insert("stream-swap.mjs".to_owned(), swap.as_bytes().to_vec());
    }
    for (name, bytes) in &bundle.binary_files {
        if name == "actor-0.wir" || name.starts_with("assets/") || name.starts_with("licenses/") {
            app_files.insert(name.clone(), bytes.clone());
        }
    }
    for (name, text) in &bundle.extra_text_files {
        if name.starts_with("assets/") || name.starts_with("licenses/") {
            app_files.insert(name.clone(), text.as_bytes().to_vec());
        }
    }

    let built = site::build(
        &repo,
        &options(None),
        &Demo {
            check_output: "Admitted program\n".into(),
            app: AppBundle {
                files: app_files,
                runtime_profile: bundle.manifest.runtime_profile.clone(),
                prerendered,
            },
            wasm: b"\0asm".to_vec(),
            runtimes: WasmRuntimes {
                actor_core: b"\0asm".to_vec(),
                actor_full: b"\0asm".to_vec(),
                broker: b"\0asm".to_vec(),
            },
            catalog,
        },
    )
    .unwrap_or_else(|e| panic!("site::build failed: {e}"));

    assert!(built.files.contains_key("app/actor-0.wir"));
    assert!(!built.files.contains_key("app/app.wir"));
    for (output, _) in &routes {
        let html = text(&built, output);
        assert!(
            html.contains(
                r#"<link rel="preload" href="/app/actor-0.wir" as="fetch" crossorigin="anonymous">"#
            ),
            "{output} missing actor-0.wir preload"
        );
        assert!(
            !html.contains("app.wir"),
            "{output} must not reference app.wir"
        );
        assert!(
            html.contains(
                r#"<script type="application/json" data-wodget-replay="a0" data-wodget-prefix="wm-site">"#
            ),
            "{output} missing per-actor replay script tag"
        );
        assert!(
            !html.contains(r#"data-wodget-replay="wm-site""#),
            "{output} must not emit legacy shared replay tag"
        );
    }
    let host_js = text(&built, "host.js");
    assert!(host_js.contains("actor-0.wir"));
    assert!(host_js.contains("actorWir: actorWir"));
    assert!(host_js.contains("actorWasm: actorWasm"));
    assert!(!host_js.contains("app.wir"));
    assert!(!host_js.contains("\n        wir:"));

    let _ = fs::remove_dir_all(&work);
}
