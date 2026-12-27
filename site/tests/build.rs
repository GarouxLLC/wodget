//! Builds the site from this repository's real guide and examples, without a
//! compiler: the `check` output is a stand-in, and the live examples (which
//! only the command-line driver compiles) are excluded from the link check.

use std::collections::BTreeMap;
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

/// A stand-in for compiler results: the site build checks how they are
/// published, not what the compiler produced.
fn demo() -> Demo {
    let stub = |name: &str| (name.to_owned(), Vec::new());
    Demo {
        check_output: "Admitted program; stand-in detail for tests\n".into(),
        app: AppBundle {
            files: BTreeMap::from([
                stub("manifest.json"),
                stub("app.wir"),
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
        "components.html",
        "overview.html",
        "host.js",
        "preview.html",
        "app/manifest.json",
        "app/app.wir",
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
        "docs/building.html",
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
    for forbidden in ["app/app.js", "app/app.mjs", "app/ses.js"] {
        assert!(
            !site.files.contains_key(forbidden),
            "unexpected {forbidden}"
        );
    }
    for page in ["index.html", "playground.html", "components.html"] {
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
        assert!(html.contains("<main id=\"app\" class=\"workspace\"></main>"));
    }
    let preview = text(&site, "preview.html");
    assert!(preview.contains("script-src 'self' blob: 'wasm-unsafe-eval'"));
    assert!(!preview.contains("'unsafe-eval'"));
    let preview_js = text(&site, "host/preview.js");
    assert!(!preview_js.contains("eval("));
    assert!(preview_js.contains("assetBase: 'https://preview.invalid/'"));
    assert!(preview_js.contains("disableAmbientFetch: true"));
    let provider_js = text(&site, "host/provider.mjs");
    assert!(provider_js.contains("export function compilerCapability("));
    assert!(provider_js.contains("binary_contents"));
    assert!(!provider_js.contains("ses.js"));
    let host_js = text(&site, "host.js");
    assert!(!host_js.contains("lockdown("));
    assert!(host_js.contains("import('/app/dom-shell.mjs')"));
    assert!(host_js.contains("compileWasmUrl('/runtime/actor_wasm_runtime_core.wasm')"));
    assert!(host_js.contains("compileWasmUrl('/runtime/fetch_broker_wasm.wasm')"));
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
        "components.html".to_owned(),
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
    assert!(nested_host.contains("compileWasmUrl('/wodget/runtime/actor_wasm_runtime_core.wasm')"));
    assert!(nested_host.contains("compileWasmUrl('/wodget/runtime/fetch_broker_wasm.wasm')"));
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
fn prerendered_app_pages_embed_ssr_html_replay_and_pass_link_check() {
    let mut d = demo();
    d.app
        .files
        .insert("stream-swap.mjs".to_owned(), b"/* swap */".to_vec());
    d.app.prerendered.insert(
        "index.html".to_owned(),
        PrerenderedRoute {
            dom_prefix: "wm-site".to_owned(),
            root_html: r#"<div data-actor-root="site" data-wodget-slot="a0"><section><a href="/wodget/">Home</a><a href="/wodget/playground.html">Playground</a></section></div>"#.to_owned(),
            replay_json: Some(r#"[{"effect_id":1,"actor":0,"op":"location","body":"{}","kind":"ok","payload":"{\"route\":{\"tag\":\"Home\",\"value\":null}}"}]"#.to_owned()),
        },
    );
    d.app.prerendered.insert(
        "playground.html".to_owned(),
        PrerenderedRoute {
            dom_prefix: "wm-site".to_owned(),
            root_html: r#"<div data-actor-root="site" data-wodget-slot="a0"><section><h1>Playground</h1></section></div>"#.to_owned(),
            replay_json: Some(r#"[{"effect_id":1,"actor":0,"op":"location","body":"{}","kind":"ok","payload":"{\"route\":{\"tag\":\"Playground\",\"value\":{\"example\":null}}}"}]"#.to_owned()),
        },
    );
    let mut opts = options(None);
    opts.base = "/wodget/".to_owned();
    let site = site::build(&repository(), &opts, &d).unwrap_or_else(|e| panic!("{e}"));
    assert!(site.files.contains_key("app/stream-swap.mjs"));
    let index = text(&site, "index.html");
    assert!(index.contains(r#"<link rel="preload" href="/wodget/app/manifest.json" as="fetch""#));
    assert!(index.contains(r#"<link rel="preload" href="/wodget/app/app.wir" as="fetch""#));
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
    assert!(index.contains(r#"<script type="application/json" data-wodget-replay="wm-site">"#));
    assert!(index.contains("script-src 'self' 'wasm-unsafe-eval'"));
    assert!(!index.contains("'unsafe-inline'"));
    let playground = text(&site, "playground.html");
    assert!(playground.contains(r#"<script src="/wodget/app/stream-swap.mjs"></script>"#));
    let host_js = text(&site, "host.js");
    assert!(host_js.contains("PopStateEvent('popstate')"));
    assert!(host_js.contains("credentials: 'same-origin'"));
    assert!(!host_js.contains("credentials: 'omit'"));
}
