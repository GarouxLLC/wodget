//! Assemble the documentation site as an in-memory file map.
//!
//! This module reads repository files but performs no process, network or
//! output effects. Compiler results arrive as a [`Demo`]; the caller writes
//! the returned files. Every internal link and fragment in the generated
//! HTML is checked before the map is returned.

use crate::highlight;
use crate::markdown::{self, Document, Heading, Href, Resolver, escape_attr, escape_text};
use crate::repo::{self, Repo};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use wodget::wasm::{ActorIsolationMode, WasmManifest};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub struct Options {
    /// Repository web URL such as `https://github.com/OWNER/REPO`. Without
    /// it, links to files outside the site are shown as unlinked paths.
    pub repository: Option<String>,
    /// Branch, tag or commit used in repository links.
    pub revision: String,
    /// Absolute path where the site is served, `/` or `/a/b/`.
    pub base: String,
}

/// Prebuilt WebAssembly runtime modules published once under `runtime/`.
pub struct WasmRuntimes {
    /// Slim actor VM (`crates/actor-wasm-runtime` with `--no-default-features`).
    pub actor_core: Vec<u8>,
    /// Full actor VM with document engine (`crates/actor-wasm-runtime` default features).
    pub actor_full: Vec<u8>,
    /// Verus-verified fetch broker (`crates/fetch-broker-wasm`).
    pub broker: Vec<u8>,
}

/// Compiler results the CLI obtains before assembling the site.
pub struct Demo {
    /// Standard output of `check` for the Hello World source and policy,
    /// checked against its flow contract.
    pub check_output: String,
    /// The site app (`site/app/`) compiled to WebAssembly by `providers-compile`.
    pub app: AppBundle,
    /// The browser compiler, `crates/wodget-wasm` built for wasm32-wasip1.
    pub wasm: Vec<u8>,
    /// Shared WebAssembly runtime modules published under `runtime/`.
    pub runtimes: WasmRuntimes,
    /// The version and diagnostic codes, read once so the app and the static
    /// pages agree.
    pub catalog: Catalog,
}

/// What the site reads about the compiler itself.
pub struct Catalog {
    /// The compiler package's version, from the repository's `Cargo.toml`.
    /// Every page shows it.
    pub version: String,
    /// Every diagnostic code with a page under `errors/`.
    pub codes: Vec<crate::errors::Code>,
}

impl Catalog {
    pub fn read(repo: &Repo) -> Result<Self, String> {
        let manifest = repo.read_text("Cargo.toml")?;
        let version = package_version(&manifest)
            .ok_or("Cargo.toml has no [package] version")?
            .to_owned();
        if !version.starts_with("0.") {
            return Err(format!(
                "Wodget is versioned below 1.0, but Cargo.toml says {version}"
            ));
        }
        let mut sources = Vec::new();
        for path in repo.files_below("src") {
            if path.ends_with(".rs") {
                let text = repo.read_text(&path)?;
                sources.push((path, text));
            }
        }
        let codes = crate::errors::scan(sources.iter().map(|(p, t)| (p.as_str(), t.as_str())));
        Ok(Self { version, codes })
    }

    pub fn error_codes(&self) -> Vec<String> {
        self.codes.iter().map(|code| code.code.clone()).collect()
    }
}

/// The `version` of the `[package]` table of a Cargo manifest.
fn package_version(manifest: &str) -> Option<&str> {
    let mut in_package = false;
    for line in manifest.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_package = line == "[package]";
        } else if in_package
            && let Some(value) = line.strip_prefix("version")
            && let Some(value) = value.trim_start().strip_prefix('=')
        {
            return value.trim().strip_prefix('"')?.strip_suffix('"');
        }
    }
    None
}

/// Build-time SSR prerendered HTML and hydration replay payload for a single
/// static app route (`index.html`, `playground.html`, `component/<key>.html`).
#[derive(Clone, Debug, Default)]
pub struct PrerenderedRoute {
    /// Deterministic DOM prefix shared between prerendered IDs and hydration replay.
    pub dom_prefix: String,
    /// Final route-resolved actor slot HTML rendered inside `<main id="app">`.
    pub root_html: String,
    /// HTML-escaped JSON array for shared-mode `<script type="application/json" data-wodget-replay="{prefix}">`.
    pub replay_json: Option<String>,
    /// Per-actor HTML-escaped `PerActorReplayEnvelope` JSON keyed by `actor_idx`,
    /// emitted as `<script type="application/json" data-wodget-replay="a{r}" data-wodget-prefix="{prefix}">`.
    pub per_actor_replay_json: BTreeMap<usize, String>,
}

/// A compiled provider-neutral WebAssembly bundle (`manifest.json`, declared
/// portable `.wir` files such as `actor-0.wir` or shared `app.wir`, `app.css`,
/// `dom-shell.mjs`, optional `stream-swap.mjs`, and declared assets/licenses).
pub struct AppBundle {
    /// Digest-checked bundle entries by relative path (`manifest.json`,
    /// manifest-declared `.wir` slice(s), `app.css`, `dom-shell.mjs`, ...).
    pub files: BTreeMap<String, Vec<u8>>,
    /// Runtime profile required by the compiled app (`"core"` or `"full"`).
    pub runtime_profile: String,
    /// Optional build-time prerendered HTML keyed by site output path (`"index.html"`, `"playground.html"`, etc.).
    pub prerendered: BTreeMap<String, PrerenderedRoute>,
}

/// Validate a manifest-declared relative WIR path (`app.wir` or `actor-<idx>.wir`,
/// optionally prefixed with `./`) and return its canonical relative filename.
pub fn portable_wir_path(raw: &str) -> Result<String, String> {
    let rel = raw.strip_prefix("./").unwrap_or(raw);
    let valid = if rel == "app.wir" {
        true
    } else if let Some(digits) = rel
        .strip_prefix("actor-")
        .and_then(|rest| rest.strip_suffix(".wir"))
    {
        !digits.is_empty()
            && digits.bytes().all(|b| b.is_ascii_digit())
            && !(digits.len() > 1 && digits.starts_with('0'))
            && digits.parse::<u32>().is_ok()
    } else {
        false
    };
    if valid {
        Ok(rel.to_owned())
    } else {
        Err(format!("manifest declares non-portable WIR path `{raw}`"))
    }
}

/// Validate a lowercase 64-character hex SHA-256 digest string.
pub fn is_valid_sha256_hex(digest: &str) -> bool {
    digest.len() == 64
        && digest
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Map a manifest runtime URL (`./actor_wasm_runtime_core.wasm`,
/// `/runtime/actor_wasm_runtime.wasm`, etc.) to its canonical runtime filename.
pub fn runtime_wasm_filename(url: &str, fallback_full: bool) -> &'static str {
    let trimmed = url.trim_start_matches("./");
    let file = trimmed.rsplit('/').next().unwrap_or(trimmed);
    match file {
        "actor_wasm_runtime_core.wasm" => "actor_wasm_runtime_core.wasm",
        "actor_wasm_runtime.wasm" => "actor_wasm_runtime.wasm",
        _ if fallback_full => "actor_wasm_runtime.wasm",
        _ => "actor_wasm_runtime_core.wasm",
    }
}

/// Enumerate the canonical portable `.wir` filenames declared by a compiled
/// [`WasmManifest`], enforcing mode consistency across `per_actor`, `shared`,
/// `not_applicable`, and legacy manifests.
pub fn declared_wir_paths(manifest: &WasmManifest) -> Result<Vec<String>, String> {
    match manifest.actor_isolation {
        Some(ActorIsolationMode::PerActor) => {
            if manifest.runtime.wir.is_some() {
                return Err(
                    "per_actor manifest unexpectedly declares aggregate runtime.wir".into(),
                );
            }
            if manifest.artifacts.contains_key("app.wir") {
                return Err("per_actor manifest unexpectedly lists app.wir in artifacts".into());
            }
            if manifest.actor_count == 0 {
                return Err("per_actor manifest must declare at least one actor".into());
            }
            let modules = manifest
                .runtime
                .actor_modules
                .as_deref()
                .ok_or("per_actor manifest has no runtime.actor_modules")?;
            if modules.len() != manifest.actor_count {
                return Err(format!(
                    "per_actor manifest has {} actor_modules for actor_count={}",
                    modules.len(),
                    manifest.actor_count
                ));
            }
            let mut wir_files = Vec::new();
            let mut seen = BTreeSet::new();
            for (expected_idx, module) in modules.iter().enumerate() {
                if module.actor_idx != expected_idx {
                    return Err(format!(
                        "per_actor actor_modules must be in contiguous actor_idx order (expected {expected_idx}, got {})",
                        module.actor_idx
                    ));
                }
                if !module.needs_wir {
                    continue;
                }
                let raw = module.wir.as_deref().ok_or_else(|| {
                    format!(
                        "per_actor module actor[{}] (`{}`) is missing a WIR slice path",
                        module.actor_idx, module.actor_name
                    )
                })?;
                let rel = portable_wir_path(raw)?;
                if rel == "app.wir" {
                    return Err(format!(
                        "per_actor module actor[{}] (`{}`) cannot reference aggregate app.wir",
                        module.actor_idx, module.actor_name
                    ));
                }
                if seen.insert(rel.clone()) {
                    wir_files.push(rel);
                }
            }
            Ok(wir_files)
        }
        Some(ActorIsolationMode::Shared) => {
            if manifest.runtime.actor_modules.is_some() {
                return Err("shared manifest unexpectedly declares runtime.actor_modules".into());
            }
            let raw = manifest
                .runtime
                .wir
                .as_deref()
                .ok_or("shared manifest has no runtime.wir")?;
            Ok(vec![portable_wir_path(raw)?])
        }
        Some(ActorIsolationMode::NotApplicable) => {
            if manifest.actor_count != 0
                || manifest.runtime.wir.is_some()
                || manifest.runtime.actor_modules.is_some()
            {
                return Err(
                    "not_applicable manifest must have actor_count=0 and no WIR or actor_modules"
                        .into(),
                );
            }
            Ok(Vec::new())
        }
        None => {
            if let Some(modules) = manifest.runtime.actor_modules.as_deref()
                && !modules.is_empty()
            {
                let mut wir_files = Vec::new();
                let mut seen = BTreeSet::new();
                for module in modules {
                    if !module.needs_wir {
                        continue;
                    }
                    let raw = module
                        .wir
                        .as_deref()
                        .or(manifest.runtime.wir.as_deref())
                        .ok_or_else(|| {
                            format!(
                                "legacy actor_module `{}` requires WIR but declares no wir path",
                                module.actor_name
                            )
                        })?;
                    let rel = portable_wir_path(raw)?;
                    if seen.insert(rel.clone()) {
                        wir_files.push(rel);
                    }
                }
                Ok(wir_files)
            } else if let Some(raw) = manifest.runtime.wir.as_deref() {
                Ok(vec![portable_wir_path(raw)?])
            } else if manifest.actor_count == 0 {
                Ok(Vec::new())
            } else {
                Err("manifest declares neither runtime.actor_modules nor runtime.wir".into())
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct AppRuntimeLayout {
    is_per_actor: bool,
    wir_files: Vec<String>,
    actor_wasm_files: Vec<String>,
}

fn actor_wasm_for_profile(runtime_profile: &str) -> Result<&'static str, String> {
    match runtime_profile {
        "core" | "" => Ok("actor_wasm_runtime_core.wasm"),
        "full" => Ok("actor_wasm_runtime.wasm"),
        other => Err(format!(
            "unsupported app runtime_profile `{other}`; expected `core` or `full`"
        )),
    }
}

fn push_unique(list: &mut Vec<String>, item: String) {
    if !list.contains(&item) {
        list.push(item);
    }
}

impl AppRuntimeLayout {
    fn from_bundle(app: &AppBundle) -> Result<Self, String> {
        let fallback_actor_wasm = actor_wasm_for_profile(&app.runtime_profile)?;
        let fallback_full = fallback_actor_wasm == "actor_wasm_runtime.wasm";
        if let Some(manifest_bytes) = app.files.get("manifest.json")
            && !manifest_bytes.is_empty()
        {
            if let Ok(manifest) = serde_json::from_slice::<WasmManifest>(manifest_bytes) {
                let wir_files = declared_wir_paths(&manifest)?;
                let is_per_actor = manifest.actor_isolation == Some(ActorIsolationMode::PerActor)
                    || (manifest.actor_isolation.is_none()
                        && manifest
                            .runtime
                            .actor_modules
                            .as_ref()
                            .is_some_and(|m| !m.is_empty()));
                let mut actor_wasm_files = Vec::new();
                if let Some(modules) = manifest.runtime.actor_modules.as_deref()
                    && !modules.is_empty()
                {
                    for module in modules {
                        push_unique(
                            &mut actor_wasm_files,
                            runtime_wasm_filename(&module.wasm, fallback_full).to_owned(),
                        );
                    }
                } else {
                    push_unique(
                        &mut actor_wasm_files,
                        runtime_wasm_filename(&manifest.runtime.actor_wasm, fallback_full)
                            .to_owned(),
                    );
                }
                return Ok(Self {
                    is_per_actor,
                    wir_files,
                    actor_wasm_files,
                });
            }

            // Lightweight manifest JSON (used by synthetic tests without full compiler fields).
            let raw: serde_json::Value = serde_json::from_slice(manifest_bytes)
                .map_err(|e| format!("invalid app manifest.json: {e}"))?;
            let isolation = raw.get("actor_isolation").and_then(|v| v.as_str());
            let runtime = raw.get("runtime").and_then(|v| v.as_object());
            let actor_modules = runtime
                .and_then(|r| r.get("actor_modules"))
                .and_then(|v| v.as_array());
            let runtime_wir = runtime.and_then(|r| r.get("wir")).and_then(|v| v.as_str());
            let runtime_actor_wasm = runtime
                .and_then(|r| r.get("actor_wasm"))
                .and_then(|v| v.as_str());

            match isolation {
                Some("per_actor") => {
                    if runtime_wir.is_some() {
                        return Err(
                            "per_actor manifest unexpectedly declares aggregate runtime.wir".into(),
                        );
                    }
                    let modules = actor_modules
                        .filter(|m| !m.is_empty())
                        .ok_or("per_actor manifest has no runtime.actor_modules")?;
                    let mut wir_files = Vec::new();
                    let mut actor_wasm_files = Vec::new();
                    for (expected_idx, module) in modules.iter().enumerate() {
                        let idx = module
                            .get("actor_idx")
                            .and_then(|v| v.as_u64())
                            .map(|v| v as usize);
                        if idx != Some(expected_idx) {
                            return Err(format!(
                                "per_actor actor_modules must be in contiguous actor_idx order (expected {expected_idx})"
                            ));
                        }
                        let wasm = module.get("wasm").and_then(|v| v.as_str()).unwrap_or("");
                        push_unique(
                            &mut actor_wasm_files,
                            runtime_wasm_filename(wasm, fallback_full).to_owned(),
                        );
                        let needs_wir = module
                            .get("needs_wir")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(true);
                        if needs_wir {
                            let raw_wir = module
                                .get("wir")
                                .and_then(|v| v.as_str())
                                .ok_or("per_actor module is missing a WIR slice path")?;
                            let rel = portable_wir_path(raw_wir)?;
                            if rel == "app.wir" {
                                return Err(
                                    "per_actor module cannot reference aggregate app.wir".into()
                                );
                            }
                            push_unique(&mut wir_files, rel);
                        }
                    }
                    return Ok(Self {
                        is_per_actor: true,
                        wir_files,
                        actor_wasm_files,
                    });
                }
                Some("shared") => {
                    if actor_modules.is_some() {
                        return Err(
                            "shared manifest unexpectedly declares runtime.actor_modules".into(),
                        );
                    }
                    let raw_wir = runtime_wir.ok_or("shared manifest has no runtime.wir")?;
                    let wir_files = vec![portable_wir_path(raw_wir)?];
                    let actor_wasm_files = vec![
                        runtime_actor_wasm
                            .map_or(fallback_actor_wasm, |u| {
                                runtime_wasm_filename(u, fallback_full)
                            })
                            .to_owned(),
                    ];
                    return Ok(Self {
                        is_per_actor: false,
                        wir_files,
                        actor_wasm_files,
                    });
                }
                Some("not_applicable") => {
                    return Ok(Self {
                        is_per_actor: false,
                        wir_files: Vec::new(),
                        actor_wasm_files: vec![fallback_actor_wasm.to_owned()],
                    });
                }
                Some(other) => {
                    return Err(format!("unsupported manifest actor_isolation `{other}`"));
                }
                None => {
                    if let Some(modules) = actor_modules.filter(|m| !m.is_empty()) {
                        let mut wir_files = Vec::new();
                        let mut actor_wasm_files = Vec::new();
                        for module in modules {
                            let wasm = module.get("wasm").and_then(|v| v.as_str()).unwrap_or("");
                            push_unique(
                                &mut actor_wasm_files,
                                runtime_wasm_filename(wasm, fallback_full).to_owned(),
                            );
                            if module
                                .get("needs_wir")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(true)
                                && let Some(raw_wir) =
                                    module.get("wir").and_then(|v| v.as_str()).or(runtime_wir)
                            {
                                push_unique(&mut wir_files, portable_wir_path(raw_wir)?);
                            }
                        }
                        return Ok(Self {
                            is_per_actor: true,
                            wir_files,
                            actor_wasm_files,
                        });
                    }
                    if let Some(raw_wir) = runtime_wir {
                        return Ok(Self {
                            is_per_actor: false,
                            wir_files: vec![portable_wir_path(raw_wir)?],
                            actor_wasm_files: vec![
                                runtime_actor_wasm
                                    .map_or(fallback_actor_wasm, |u| {
                                        runtime_wasm_filename(u, fallback_full)
                                    })
                                    .to_owned(),
                            ],
                        });
                    }
                }
            }
        }

        // Fallback when manifest.json is empty in synthetic unit tests: infer from published WIR keys.
        let mut actor_slices: Vec<(u32, String)> = app
            .files
            .keys()
            .filter_map(|key| {
                let digits = key.strip_prefix("actor-")?.strip_suffix(".wir")?;
                let idx = digits.parse::<u32>().ok()?;
                if digits.len() > 1 && digits.starts_with('0') {
                    return None;
                }
                Some((idx, key.clone()))
            })
            .collect();
        actor_slices.sort_by_key(|(idx, _)| *idx);
        if !actor_slices.is_empty() {
            Ok(Self {
                is_per_actor: true,
                wir_files: actor_slices.into_iter().map(|(_, path)| path).collect(),
                actor_wasm_files: vec![fallback_actor_wasm.to_owned()],
            })
        } else if app.files.contains_key("app.wir") {
            Ok(Self {
                is_per_actor: false,
                wir_files: vec!["app.wir".to_owned()],
                actor_wasm_files: vec![fallback_actor_wasm.to_owned()],
            })
        } else {
            Ok(Self {
                is_per_actor: false,
                wir_files: Vec::new(),
                actor_wasm_files: vec![fallback_actor_wasm.to_owned()],
            })
        }
    }
}

/// Paths of the site app. Both serve the same host page; the app reads the
/// location and shows the matching route, so reloads and shared links work.
pub const APP_PAGES: [&str; 2] = ["index.html", "playground.html"];
/// The paths, relative to the base, at which the host page is served: the
/// app's own routes. A trailing `/` marks a prefix. Every other path is a
/// static page, which the host loads when the app routes to it.
const APP_PATHS: [&str; 5] = [
    "",
    "index.html",
    "playground",
    "playground.html",
    "component/",
];
const OVERVIEW_OUTPUT: &str = "overview.html";
const HOST_STYLE: &str = include_str!("../assets/host.css");
const HOST_COMPILER: &str = include_str!("../host/compiler.mjs");
const HOST_PREVIEW: &str = include_str!("../host/preview.js");

/// The app host may compile WebAssembly (`'wasm-unsafe-eval'`, zero JS
/// `'unsafe-eval'`), fetch same-origin files such as the compiler and shared
/// WASM runtimes, and frame its own sandboxed preview page. Nothing else.
const APP_CSP: &str = "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; connect-src 'self'; frame-src 'self'; img-src 'self'; font-src 'self'; base-uri 'none'; form-action 'none'";

/// The preview frame is sandboxed without allow-same-origin. Programs run as
/// WebAssembly via a Blob ES module shell (`blob:` + `'wasm-unsafe-eval'`,
/// zero JS `'unsafe-eval'`) with inline styles and zero network access.
const PREVIEW_CSP: &str = "default-src 'none'; script-src 'self' blob: 'wasm-unsafe-eval'; style-src 'unsafe-inline'; img-src data:; font-src data:; base-uri 'none'; form-action 'none'";

/// A program the CLI compiles into `play/NAME/` with `compile-wasm`.
pub struct DemoSpec {
    pub name: &'static str,
    pub source: &'static str,
    pub policy: &'static str,
    /// The flow contract `check` reads, so the published check output says
    /// its rules were checked.
    pub contract: &'static str,
}

pub const DEMOS: &[DemoSpec] = &[DemoSpec {
    name: "hello-world",
    source: "examples/hello-world/app.wodget",
    policy: "examples/hello-world/policy.json",
    contract: "examples/hello-world/flow.contract.json",
}];

/// Which Gallery section a live demo belongs to.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum GalleryCategory {
    Themes,
    Charts,
    Interactive,
}

/// A live `web-uix-1` example compiled into `play/NAME/` for `gallery.html`.
pub struct GalleryDemo {
    pub name: &'static str,
    pub category: GalleryCategory,
    pub anchor: &'static str,
    pub title: &'static str,
    pub summary: &'static str,
    pub source: &'static str,
    pub policy: &'static str,
    pub contract: Option<&'static str>,
    pub height: u32,
}

pub const GALLERY_DEMOS: &[GalleryDemo] = &[
    GalleryDemo {
        name: "themes",
        category: GalleryCategory::Themes,
        anchor: "themes",
        title: "Themes",
        summary: "Five scoped themes (Corollary with bundled SIL OFL Outfit fonts, U.S. Web Design System 3.x, Monolith, Atelier, and Obsidian) applied to libraries/ui components alongside CSS transition and keyframe utilities.",
        source: "examples/tier1-themes/app.wodget",
        policy: "examples/tier1-themes/policy.json",
        contract: None,
        height: 820,
    },
    GalleryDemo {
        name: "charts-svg",
        category: GalleryCategory::Charts,
        anchor: "charts-svg",
        title: "Statistical SVG Charts (libraries/charts)",
        summary: "Capability-free local-SVG chart components (SparklineCard, BarChart, AreaLineChart, RadarChart, and DonutChart) with quarterly dataset switching and a shared selection inspector.",
        source: "examples/tier1-charts/app.wodget",
        policy: "examples/tier1-charts/policy.json",
        contract: None,
        height: 920,
    },
    GalleryDemo {
        name: "force-graph",
        category: GalleryCategory::Charts,
        anchor: "force-graph",
        title: "Force-Directed Network Graph (force_graph)",
        summary: "Interactive physics network graph rendered by the force_graph host view adapter. Drag nodes to pin them, click nodes to inspect links, and toggle 1-hop neighborhood isolation.",
        source: "examples/viz-force-network/app.wodget",
        policy: "examples/viz-force-network/policy.json",
        contract: None,
        height: 610,
    },
    GalleryDemo {
        name: "d3-layouts",
        category: GalleryCategory::Charts,
        anchor: "d3-layouts",
        title: "Sankey Flow, Squarified Treemap, and Heatmap",
        summary: "Interactive local-SVG spatial diagrams matching the coordinate surfaces of platform.layout.sankey.v1 and platform.layout.treemap.v1 alongside a clickable regional heatmap.",
        source: "examples/viz-d3-layouts/app.wodget",
        policy: "examples/viz-d3-layouts/policy.json",
        contract: None,
        height: 760,
    },
    GalleryDemo {
        name: "scatter",
        category: GalleryCategory::Charts,
        anchor: "scatter",
        title: "Canvas Scatter Plot (canvas_points)",
        summary: "Interactive scatter plot with hover crosshair and tooltip, pinch or scroll zoom up to 8x, drag pan, region filters, and switchable X/Y metric projections linked to actor state.",
        source: "examples/viz-scatter/app.wodget",
        policy: "examples/viz-scatter/policy.json",
        contract: None,
        height: 580,
    },
    GalleryDemo {
        name: "tile-map",
        category: GalleryCategory::Charts,
        anchor: "tile-map",
        title: "World Tile Map (tile_map)",
        summary: "Slippy-tile world basemap using public-domain NASA GIBS Blue Marble imagery (zoom 1-8) configured through policy tile_origin with clickable hubs, curved routes, and camera controls.",
        source: "examples/viz-tile-map/app.wodget",
        policy: "examples/viz-tile-map/policy.json",
        contract: None,
        height: 640,
    },
    GalleryDemo {
        name: "canvas-board",
        category: GalleryCategory::Interactive,
        anchor: "canvas-board",
        title: "Spatial Whiteboard (canvas_board)",
        summary: "Infinite 2D canvas with sticky notes, cards, frames, and directed arrows. Supports dragging, 4-corner resizing, double-click inline text editing, pinch-to-zoom, and a controlled inspector panel bound to actor state.",
        source: "examples/canvas-board/app.wodget",
        policy: "examples/canvas-board/policy.json",
        contract: None,
        height: 700,
    },
    GalleryDemo {
        name: "document-editor",
        category: GalleryCategory::Interactive,
        anchor: "document-editor",
        title: "Document Editor (document_editor)",
        summary: "Structured rich-text editor backed by Wodget's actor-owned document engine, initialized locally with document_parse and exported to Markdown via document_export.",
        source: "examples/document-editor/app.wodget",
        policy: "examples/document-editor/policy.json",
        contract: None,
        height: 680,
    },
];

pub struct Site {
    pub files: BTreeMap<String, Vec<u8>>,
    /// Repository paths shown without a link because no repository URL was set.
    pub unlinked: Vec<String>,
}

struct Chapter {
    source: &'static str,
    output: &'static str,
    nav: &'static str,
    summary: &'static str,
}

/// The developer guide, in reading order. The first entry is its index.
const GUIDE: &[Chapter] = &[
    Chapter {
        source: "docs/developers/README.md",
        output: "docs/index.html",
        nav: "Overview",
        summary: "Why Wodget makes effects explicit, the documents you review, and the samples to start from.",
    },
    Chapter {
        source: "docs/developers/setup.md",
        output: "docs/setup.html",
        nav: "Setup",
        summary: "Install the pinned Rust toolchain, build the compiler and open your first app.",
    },
    Chapter {
        source: "docs/developers/hello-world.md",
        output: "docs/hello-world.html",
        nav: "Hello World",
        summary: "A complete greeting and counter app, its policy, and a first edit, check and run loop.",
    },
    Chapter {
        source: "docs/developers/language-tour.md",
        output: "docs/language-tour.html",
        nav: "Language tour",
        summary: "Typed values, actors and components, views, capabilities, resources and modules.",
    },
    Chapter {
        source: "docs/developers/tutorial.md",
        output: "docs/tutorial.html",
        nav: "Shared data and capabilities",
        summary: "A two-actor app with a reusable component, an independent policy and a flow contract.",
    },
    Chapter {
        source: "docs/developers/language.md",
        output: "docs/language.html",
        nav: "Language and UI model",
        summary: "Values, actors, components, templates, actions, resources, modules and lifetimes in detail.",
    },
    Chapter {
        source: "docs/developers/security.md",
        output: "docs/security.html",
        nav: "Authority and information flow",
        summary: "What the compiler checks, what a flow contract states, and what stays with the host and the server.",
    },
    Chapter {
        source: "docs/developers/ssr-and-aot.md",
        output: "docs/ssr-and-aot.html",
        nav: "SSR and AOT compilation",
        summary: "Per-actor WASM linear-memory isolation, static layout slots, streaming HTML SSR, strict hydration receipts, and the AOT roadmap.",
    },
    Chapter {
        source: "docs/developers/formal-verification.md",
        output: "docs/formal-verification.html",
        nav: "Formal models and proofs",
        summary: "Verification goals, the four Verus formal models (854 obligations across FG, FM, AI, FL/FS), unproved premises, and Stage 6-7 plans.",
    },
    Chapter {
        source: "docs/developers/building.md",
        output: "docs/building.html",
        nav: "Build, test and integrate",
        summary: "CLI reference, generated artifacts, providers, deployment modes and diagnostics.",
    },
];

const NOTICES_SOURCE: &str = "THIRD_PARTY_NOTICES.md";
const NOTICES_OUTPUT: &str = "notices.html";
const LICENSE_OUTPUT: &str = "licenses/LICENSE.txt";
const EXAMPLES: &str = "examples";
const EXAMPLES_OUTPUT: &str = "examples/index.html";

/// The page that compares Wodget with component frameworks.
const WHY_SOURCE: &str = "docs/developers/why.md";
const WHY_OUTPUT: &str = "why.html";
/// The live showcase gallery: themes and charts/visualizations.
const GALLERY_OUTPUT: &str = "gallery.html";
/// The diagnostic-code reference: an index and one page per code.
const ERRORS_OUTPUT: &str = "errors/index.html";
const SEARCH_INDEX: &str = "search-index.json";
const SEARCH_SCRIPT: &str = include_str!("../assets/search.js");

const STYLE: &str = include_str!("../assets/site.css");
const CHROME_STYLE: &str = include_str!("../assets/chrome.css");
const CHROME_SCRIPT: &str = include_str!("../assets/chrome.js");
const SCRIPT: &str = include_str!("../assets/site.js");
const ICON: &str = include_str!("../assets/mark.svg");

/// Same-origin only: no third-party scripts, styles, fonts or frames. The brand
/// fonts are served from `assets/fonts/`.
const PAGE_CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self'; font-src 'self'; frame-src 'self'; base-uri 'none'; form-action 'none'";

const MARK: &str = "<svg class=\"mark\" viewBox=\"0 0 32 32\" aria-hidden=\"true\" focusable=\"false\"><path class=\"mark-frame\" d=\"M28 12V9a5 5 0 0 0-5-5H9a5 5 0 0 0-5 5v14a5 5 0 0 0 5 5h14a5 5 0 0 0 5-5v-3\"/><circle class=\"mark-grant\" cx=\"23\" cy=\"16\" r=\"3.4\"/></svg>";

#[derive(Clone, Copy, PartialEq)]
enum Section {
    Home,
    Guide,
    Gallery,
    Examples,
    /// The app's playground route, served by its host page.
    Playground,
    Other,
}

#[derive(Clone, PartialEq)]
enum Route {
    Chapter(usize),
    Notices,
    License,
    ExampleIndex,
    Why,
    /// A directory page: its README, if any, followed by its files.
    ExampleDir(String),
    /// A text file with a highlighted page and a raw copy.
    ExampleSource(String),
    /// A non-text file, published as a raw copy only.
    ExampleBinary(String),
}

pub fn build(repo: &Repo, options: &Options, demo: &Demo) -> Result<Site, String> {
    validate_options(options)?;
    let mut builder = Builder {
        repo,
        options,
        catalog: &demo.catalog,
        routes: BTreeMap::new(),
        queue: Vec::new(),
        backlinks: BTreeMap::new(),
        anchors: BTreeMap::new(),
        unlinked: BTreeSet::new(),
    };
    for demo in DEMOS {
        builder.route(repo::parent(demo.source))?;
    }
    for demo in GALLERY_DEMOS {
        let parent = repo::parent(demo.source);
        if parent == EXAMPLES {
            builder.route(demo.source)?;
        } else {
            builder.route(parent)?;
        }
    }
    let mut chapters = Vec::new();
    for (index, chapter) in GUIDE.iter().enumerate() {
        let source = strip_navigation_line(&repo.read_text(chapter.source)?);
        let doc = builder.markdown(chapter.source, chapter.output, &source)?;
        chapters.push((index, doc));
    }
    let why = builder.markdown(WHY_SOURCE, WHY_OUTPUT, &repo.read_text(WHY_SOURCE)?)?;
    let notices = builder.markdown(
        NOTICES_SOURCE,
        NOTICES_OUTPUT,
        &repo.read_text(NOTICES_SOURCE)?,
    )?;
    // Directory pages render their README, which may route further files.
    let mut readmes = BTreeMap::new();
    while let Some(path) = builder.queue.pop() {
        if let Some(Route::ExampleDir(output)) = builder.routes.get(&path).cloned() {
            for file in repo.files_below(&path) {
                builder.route(&file)?;
            }
            let readme = format!("{path}/README.md");
            if repo.kind(&readme) == Some(false) {
                let doc = builder.markdown(&readme, &output, &repo.read_text(&readme)?)?;
                readmes.insert(path, doc);
            }
        }
    }

    let mut titles: BTreeMap<String, String> = BTreeMap::new();
    for (index, doc) in &chapters {
        titles.insert(GUIDE[*index].output.into(), doc.title.text.clone());
    }
    titles.insert(NOTICES_OUTPUT.into(), notices.title.text.clone());
    for (path, doc) in &readmes {
        titles.insert(dir_output(path), doc.title.text.clone());
    }

    let mut files = Files::default();
    for (index, doc) in &chapters {
        files.html(GUIDE[*index].output, builder.chapter_page(*index, doc))?;
    }
    files.html(NOTICES_OUTPUT, builder.notices_page(&notices))?;
    files.html(WHY_OUTPUT, builder.why_page(&why))?;
    let mentions = builder.code_mentions()?;
    files.html(ERRORS_OUTPUT, builder.errors_page())?;
    for code in &builder.catalog.codes {
        files.html(
            &format!("errors/{}.html", code.code),
            builder.error_page(code, mentions.get(&code.code)),
        )?;
    }
    files.add(
        SEARCH_INDEX,
        builder.search_index(&chapters, &why).into_bytes(),
    )?;
    for (name, text) in builder.llms_files()? {
        files.add(&name, text.into_bytes())?;
    }
    files.add(LICENSE_OUTPUT, repo.read("LICENSE")?)?;
    files.add("licenses/NOTICE.txt", repo.read("NOTICE")?)?;
    for license in ses_licenses(repo) {
        files.add(
            &format!("licenses/ses/{}.txt", repo::file_name(&license)),
            repo.read(&license)?,
        )?;
    }
    let routes: Vec<(String, Route)> = builder
        .routes
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    for (path, route) in &routes {
        match route {
            Route::ExampleDir(output) => {
                let page = builder.directory_page(path, output, readmes.get(path), &titles)?;
                files.html(output, page)?;
            }
            Route::ExampleSource(output) => {
                let page = builder.source_page(path, output, &titles)?;
                files.html(output, page)?;
                files.add(&raw_output(path), repo.read(path)?)?;
            }
            Route::ExampleBinary(output) => files.add(output, repo.read(path)?)?,
            _ => {}
        }
    }
    files.html(EXAMPLES_OUTPUT, builder.examples_page(&routes, &titles))?;
    files.html(GALLERY_OUTPUT, builder.gallery_page())?;
    files.html(OVERVIEW_OUTPUT, builder.home_page(demo)?)?;
    files.html("404.html", builder.not_found_page())?;
    for page in APP_PAGES {
        let section = match page {
            "playground.html" => Section::Playground,
            _ => Section::Home,
        };
        files.html(page, builder.app_host_page(section, page, &demo.app)?)?;
    }
    for entry in crate::components::ENTRIES {
        let page = format!("component/{}.html", entry.key);
        files.html(
            &page,
            builder.app_host_page(Section::Gallery, &page, &demo.app)?,
        )?;
    }
    files.add("host.js", builder.app_host_script(&demo.app)?.into_bytes())?;
    for (path, bytes) in &demo.app.files {
        files.add(&format!("app/{path}"), bytes.clone())?;
    }
    files.add(
        "runtime/actor_wasm_runtime_core.wasm",
        demo.runtimes.actor_core.clone(),
    )?;
    files.add(
        "runtime/actor_wasm_runtime.wasm",
        demo.runtimes.actor_full.clone(),
    )?;
    files.add(
        "runtime/fetch_broker_wasm.wasm",
        demo.runtimes.broker.clone(),
    )?;
    files.add("host/compiler.mjs", HOST_COMPILER.into())?;
    files.add("host/provider.mjs", crate::playground::PROVIDER.into())?;
    files.add("host/wodget.wasm", demo.wasm.clone())?;
    files.add("host/preview.js", HOST_PREVIEW.into())?;
    files.html("preview.html", builder.preview_page())?;
    files.add("assets/host.css", HOST_STYLE.into())?;
    files.add("assets/site.css", STYLE.into())?;
    files.add("assets/chrome.css", CHROME_STYLE.into())?;
    files.add("assets/chrome.js", CHROME_SCRIPT.into())?;
    files.add("assets/site.js", SCRIPT.into())?;
    files.add("assets/search.js", SEARCH_SCRIPT.into())?;
    files.add("assets/mark.svg", ICON.into())?;
    for name in crate::playground::FONT_FILES {
        let source = format!("{}/{name}", crate::playground::ASSET_DIR);
        files.add(&format!("assets/fonts/{name}"), repo.read(&source)?)?;
    }
    let manifest = manifest(options, &files.0);
    files.add("site-manifest.json", manifest.into_bytes())?;
    check_links(&files.0, &options.base)?;
    Ok(Site {
        files: files.0,
        unlinked: builder.unlinked.into_iter().collect(),
    })
}

fn validate_options(options: &Options) -> Result<(), String> {
    let base = &options.base;
    let segments_ok = base
        .trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .all(|s| {
            s != "."
                && s != ".."
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        });
    if !base.starts_with('/') || !base.ends_with('/') || !segments_ok {
        return Err(format!(
            "--base must be / or an absolute directory path such as /wodget/, not `{base}`"
        ));
    }
    if let Some(url) = &options.repository
        && (!url.starts_with("https://")
            || url.ends_with('/')
            || url.contains(['"', '<', '>', ' ']))
    {
        return Err(format!(
            "--repository must be an https URL without a trailing slash, not `{url}`"
        ));
    }
    if options.revision.is_empty()
        || !options
            .revision
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_./".contains(&b))
    {
        return Err("--revision must be a branch, tag or commit name".into());
    }
    Ok(())
}

#[derive(Default)]
struct Files(BTreeMap<String, Vec<u8>>);

impl Files {
    fn add(&mut self, path: &str, bytes: Vec<u8>) -> Result<(), String> {
        if self.0.insert(path.to_owned(), bytes).is_some() {
            return Err(format!("two site files would be written to {path}"));
        }
        Ok(())
    }

    fn html(&mut self, path: &str, html: String) -> Result<(), String> {
        self.add(path, html.into_bytes())
    }
}

/// The SES license files the live examples redistribute.
fn ses_licenses(repo: &Repo) -> Vec<String> {
    repo.files_below("vendor")
        .into_iter()
        .filter(|p| repo::file_name(p).starts_with("SES-LICENSE"))
        .collect()
}

fn dir_output(path: &str) -> String {
    format!("{path}/index.html")
}

fn raw_output(path: &str) -> String {
    path.to_owned()
}

/// A page that names a diagnostic code, and the section that names it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Mention {
    output: String,
    title: String,
    section: String,
}

/// The text of each section of a rendered page: what precedes the first
/// heading, then each level-2 or level-3 heading with the text below it.
fn sections(doc: &Document) -> Vec<(Option<&Heading>, String)> {
    let html = &doc.html;
    let mut marks: Vec<(usize, usize, &Heading)> = Vec::new();
    for heading in doc.headings.iter().filter(|h| h.level <= 3) {
        let open = format!("<h{} id=\"{}\">", heading.level, escape_attr(&heading.id));
        if let Some(start) = html.find(&open) {
            let close = format!("</h{}>", heading.level);
            let end = html[start..]
                .find(&close)
                .map_or(html.len(), |e| start + e + close.len());
            marks.push((start, end, heading));
        }
    }
    marks.sort_by_key(|mark| mark.0);
    let first = marks.first().map_or(html.len(), |mark| mark.0);
    let mut out = vec![(None, plain_text(&html[..first]))];
    for (i, (_, end, heading)) in marks.iter().enumerate() {
        let next = marks.get(i + 1).map_or(html.len(), |mark| mark.0);
        out.push((Some(*heading), plain_text(&html[*end..next])));
    }
    out.retain(|(heading, text)| heading.is_some() || !text.is_empty());
    out
}

/// Rendered HTML as searchable text: tags dropped, entities decoded,
/// whitespace collapsed.
fn plain_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => {
                in_tag = true;
                out.push(' ');
            }
            '>' if in_tag => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    let decoded = out
        .replace("Link to this section", "")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&");
    decoded.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// At most `limit` bytes of `text`, ending on a character boundary.
fn clip(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_owned();
    }
    let mut end = limit;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

/// Drop the hand-written "Previous · Next" line under a chapter title; the
/// site supplies its own chapter navigation.
fn strip_navigation_line(source: &str) -> String {
    let lines: Vec<&str> = source.lines().collect();
    let Some(title) = lines.iter().position(|l| l.starts_with("# ")) else {
        return source.to_owned();
    };
    let Some(start) = (title + 1..lines.len()).find(|i| !lines[*i].trim().is_empty()) else {
        return source.to_owned();
    };
    let end = (start..lines.len())
        .find(|i| lines[*i].trim().is_empty())
        .unwrap_or(lines.len());
    let paragraph = lines[start..end].join(" ");
    let mut rest = paragraph.as_str();
    let mut links = 0;
    let mut residue = String::new();
    while let Some(open) = rest.find('[') {
        residue.push_str(&rest[..open]);
        let Some(close) = rest[open..].find("](").map(|c| c + open) else {
            break;
        };
        let Some(end) = rest[close..].find(')').map(|e| e + close) else {
            break;
        };
        links += 1;
        rest = &rest[end + 1..];
    }
    residue.push_str(rest);
    let residue = residue
        .replace("Previous:", "")
        .replace("Next:", "")
        .replace('·', "");
    if links == 0 || !residue.trim().is_empty() {
        return source.to_owned();
    }
    let mut kept: Vec<&str> = lines[..start].to_vec();
    kept.extend_from_slice(&lines[end..]);
    let mut out = kept.join("\n");
    out.push('\n');
    out
}

struct Builder<'a> {
    repo: &'a Repo,
    options: &'a Options,
    catalog: &'a Catalog,
    routes: BTreeMap<String, Route>,
    queue: Vec<String>,
    /// Repository path to the outputs of the pages that link to it.
    backlinks: BTreeMap<String, BTreeSet<String>>,
    anchors: BTreeMap<String, Vec<String>>,
    unlinked: BTreeSet<String>,
}

struct PageResolver<'b, 'a> {
    builder: &'b mut Builder<'a>,
    source: String,
    output: String,
    fragments: Vec<String>,
}

impl Resolver for PageResolver<'_, '_> {
    /// A compiled component demo, shown after a snippet that must be an
    /// excerpt of the demo's source so the two can never disagree.
    fn demo(&mut self, name: &str, code: &str) -> Result<String, String> {
        let entry = crate::components::ENTRIES
            .iter()
            .find(|e| e.key == name)
            .ok_or_else(|| format!("there is no component demo named `{name}`"))?;
        let file = entry.demo_file();
        let source = self.builder.repo.read_text(&file)?;
        if !excerpt_of(&source, code) {
            return Err(format!(
                "this `demo={name}` snippet is not an excerpt of {file}; copy it from the file again"
            ));
        }
        let source_page = self
            .builder
            .route(&file)?
            .ok_or_else(|| format!("{file} has no page"))?;
        self.builder
            .backlinks
            .entry(file.clone())
            .or_default()
            .insert(self.output.clone());
        Ok(format!(
            "<div class=\"live-demo-frame\"><iframe src=\"{}\" title=\"Live {} demo\" loading=\"lazy\" height=\"{}\"></iframe></div>\n<figcaption class=\"live-demo-caption\">Running above: <a href=\"{}\">{}</a>, compiled by the site build. <a href=\"{}\">Open {} API and source</a>.</figcaption>\n",
            relative(&self.output, &format!("play/components/{name}/index.html")),
            escape_text(entry.name),
            entry.height,
            relative(&self.output, &source_page),
            escape_text(&file),
            relative(&self.output, &format!("component/{name}")),
            escape_text(entry.name),
        ))
    }

    /// A link that opens a playground example, after a snippet that must be an
    /// excerpt of the example's source.
    fn example(&mut self, key: &str, code: &str) -> Result<String, String> {
        let example = crate::playground::EXAMPLES
            .iter()
            .find(|e| e.key == key)
            .ok_or_else(|| format!("there is no playground example named `{key}`"))?;
        let file = format!("{}/app.wodget", example.dir);
        let source = self.builder.repo.read_text(&file)?;
        if !excerpt_of(&source, code) {
            return Err(format!(
                "this `example={key}` snippet is not an excerpt of {file}; copy it from the file again"
            ));
        }
        let href = format!("{}?example={key}", relative(&self.output, "playground"));
        Ok(format!(
            "<p class=\"try-it\"><a href=\"{}\">Open {} in the playground</a></p>\n",
            escape_attr(&href),
            escape_text(example.name)
        ))
    }

    fn resolve(&mut self, destination: &str) -> Result<Href, String> {
        if destination.starts_with("https://")
            || destination.starts_with("http://")
            || destination.starts_with("mailto:")
        {
            return Ok(Href::External(destination.to_owned()));
        }
        if let Some(fragment) = destination.strip_prefix('#') {
            self.fragments.push(fragment.to_owned());
            return Ok(Href::Internal(destination.to_owned()));
        }
        if destination.is_empty() || destination.starts_with('/') || destination.contains("://") {
            return Err(format!(
                "unsupported link `{destination}`; use a relative path or an http(s) URL"
            ));
        }
        let (path, fragment) = match destination.split_once('#') {
            Some((path, fragment)) => (path, Some(fragment)),
            None => (destination, None),
        };
        let target = repo::normalize(repo::parent(&self.source), path)?;
        let builder = &mut *self.builder;
        let Some(is_dir) = builder.repo.kind(&target) else {
            return Err(format!(
                "link `{destination}` points to `{target}`, which does not exist (paths are case-sensitive)"
            ));
        };
        if let Some(fragment) = fragment {
            if !target.ends_with(".md") {
                return Err(format!(
                    "link `{destination}` has a fragment, but only Markdown headings can be targeted"
                ));
            }
            if !builder.anchors_of(&target)?.iter().any(|a| a == fragment) {
                return Err(format!("`{target}` has no heading for `#{fragment}`"));
            }
        }
        let suffix = fragment.map(|f| format!("#{f}")).unwrap_or_default();
        if let Some(output) = builder.route(&target)? {
            builder
                .backlinks
                .entry(target)
                .or_default()
                .insert(self.output.clone());
            return Ok(Href::Internal(format!(
                "{}{suffix}",
                relative(&self.output, &output)
            )));
        }
        match &builder.options.repository {
            Some(url) => Ok(Href::External(format!(
                "{url}/{}/{}/{}{suffix}",
                if is_dir { "tree" } else { "blob" },
                builder.options.revision,
                encode_path(&target)
            ))),
            None => {
                builder.unlinked.insert(target.clone());
                Ok(Href::Unlinked(target))
            }
        }
    }
}

impl Builder<'_> {
    fn anchors_of(&mut self, path: &str) -> Result<Vec<String>, String> {
        if let Some(anchors) = self.anchors.get(path) {
            return Ok(anchors.clone());
        }
        let anchors = markdown::anchors(&self.repo.read_text(path)?);
        self.anchors.insert(path.to_owned(), anchors.clone());
        Ok(anchors)
    }

    /// The site output for a repository path, routing examples on first use.
    fn route(&mut self, path: &str) -> Result<Option<String>, String> {
        if let Some(route) = self.routes.get(path) {
            return Ok(Some(self.output_of(route)));
        }
        if let Some(index) = GUIDE.iter().position(|c| c.source == path) {
            return Ok(Some(self.output_of(&Route::Chapter(index))));
        }
        match path {
            NOTICES_SOURCE => return Ok(Some(self.output_of(&Route::Notices))),
            "LICENSE" => return Ok(Some(self.output_of(&Route::License))),
            EXAMPLES => return Ok(Some(self.output_of(&Route::ExampleIndex))),
            WHY_SOURCE => return Ok(Some(self.output_of(&Route::Why))),
            _ => {}
        }
        if !path.starts_with("examples/") {
            return Ok(None);
        }
        if repo::file_name(path) == "README.md" {
            return self.route(repo::parent(path));
        }
        let route = match self.repo.kind(path) {
            Some(true) => {
                self.queue.push(path.to_owned());
                Route::ExampleDir(dir_output(path))
            }
            Some(false) => {
                let bytes = self.repo.read(path)?;
                if std::str::from_utf8(&bytes).is_ok() {
                    Route::ExampleSource(format!("{path}.html"))
                } else {
                    Route::ExampleBinary(raw_output(path))
                }
            }
            None => return Err(format!("{path} does not exist")),
        };
        let output = self.output_of(&route);
        self.routes.insert(path.to_owned(), route);
        Ok(Some(output))
    }

    fn output_of(&self, route: &Route) -> String {
        match route {
            Route::Chapter(index) => GUIDE[*index].output.into(),
            Route::Notices => NOTICES_OUTPUT.into(),
            Route::License => LICENSE_OUTPUT.into(),
            Route::ExampleIndex => EXAMPLES_OUTPUT.into(),
            Route::Why => WHY_OUTPUT.into(),
            Route::ExampleDir(output)
            | Route::ExampleSource(output)
            | Route::ExampleBinary(output) => output.clone(),
        }
    }

    fn markdown(&mut self, source: &str, output: &str, text: &str) -> Result<Document, String> {
        let mut resolver = PageResolver {
            builder: self,
            source: source.to_owned(),
            output: output.to_owned(),
            fragments: Vec::new(),
        };
        let doc = markdown::render(text, &mut resolver).map_err(|e| format!("{source}: {e}"))?;
        for fragment in &resolver.fragments {
            let known = fragment == &doc.title.id || doc.headings.iter().any(|h| &h.id == fragment);
            if !known {
                return Err(format!(
                    "{source}: no heading on this page for `#{fragment}`"
                ));
            }
        }
        Ok(doc)
    }

    fn repository_url(&self, path: &str, is_dir: bool) -> Option<String> {
        self.options.repository.as_ref().map(|url| {
            format!(
                "{url}/{}/{}/{}",
                if is_dir { "tree" } else { "blob" },
                self.options.revision,
                encode_path(path)
            )
        })
    }

    /// The skip link and site header. The static pages and the app's host page
    /// both use it, with `chrome.css`, so the header is the same on every page.
    /// `main` is the id the skip link targets. A link into the app lists, in
    /// `data-app-paths`, the app paths it covers relative to the site root (a
    /// trailing `/` marks a prefix), so the host script can move the current
    /// mark when the app changes its route without reloading the page.
    fn header(&self, root: &str, current: Section, main: &str) -> String {
        let link = |href: &str, label: &str, section: Section, app_paths: &str| {
            let current = if current == section {
                " class=\"current\" aria-current=\"true\""
            } else {
                ""
            };
            let app_paths = if app_paths.is_empty() {
                String::new()
            } else {
                format!(" data-app-paths=\"{app_paths}\"")
            };
            format!("<a href=\"{root}{href}\"{current}{app_paths}>{label}</a>")
        };
        let mut nav = vec![
            link("docs/index.html", "Guide", Section::Guide, ""),
            link(GALLERY_OUTPUT, "Gallery", Section::Gallery, "component/"),
            link("examples/index.html", "Examples", Section::Examples, ""),
            link(
                "playground",
                "Playground",
                Section::Playground,
                "playground playground.html",
            ),
        ];
        if let Some(url) = &self.options.repository {
            nav.push(format!("<a href=\"{}\">Source</a>", escape_attr(url)));
        }
        // search.js reveals the search button and loads the index on first use;
        // chrome.js reveals the mobile menu button and toggles the dropdown.
        format!(
            "<a class=\"skip-link\" href=\"#{main}\">Skip to content</a>\n<header class=\"site-header\">\n<div class=\"header-inner\">\n<a class=\"brand\" href=\"{root}index.html\">{MARK}<span>Wodget</span></a>\n<span class=\"version\" title=\"Wodget compiler version\">v{version}</span>\n<nav id=\"site-nav\" class=\"site-nav\" aria-label=\"Site\">{}</nav>\n<button class=\"search-button\" type=\"button\" hidden data-root=\"{root}\" aria-label=\"Search\"><svg viewBox=\"0 0 24 24\" aria-hidden=\"true\" focusable=\"false\"><path d=\"M10.5 4a6.5 6.5 0 1 0 4 11.6l4.4 4.4 1.4-1.4-4.4-4.4A6.5 6.5 0 0 0 10.5 4zm0 2a4.5 4.5 0 1 1 0 9 4.5 4.5 0 0 1 0-9z\"/></svg><span class=\"search-label\">Search</span><kbd>/</kbd></button>\n<button class=\"menu-button\" type=\"button\" hidden aria-expanded=\"false\" aria-controls=\"site-nav\" aria-label=\"Navigation menu\"><svg class=\"menu-icon-open\" viewBox=\"0 0 24 24\" aria-hidden=\"true\" focusable=\"false\"><path d=\"M4 6h16v2H4zm0 5h16v2H4zm0 5h16v2H4z\"/></svg><svg class=\"menu-icon-close\" viewBox=\"0 0 24 24\" aria-hidden=\"true\" focusable=\"false\"><path d=\"M6.4 5 5 6.4 10.6 12 5 17.6 6.4 19 12 13.4 17.6 19 19 17.6 13.4 12 19 6.4 17.6 5 12 10.6z\"/></svg></button>\n</div>\n</header>",
            nav.join(""),
            version = escape_text(&self.catalog.version),
        )
    }

    /// The site footer, shared like [`Builder::header`].
    fn footer(&self, root: &str) -> String {
        let mut links = vec![
            format!("<a href=\"{root}{WHY_OUTPUT}\">Why Wodget</a>"),
            format!("<a href=\"{root}{ERRORS_OUTPUT}\">Diagnostic codes</a>"),
            format!("<a href=\"{root}llms.txt\">llms.txt</a>"),
            format!("<a href=\"{root}{LICENSE_OUTPUT}\">Apache-2.0 license</a>"),
            format!("<a href=\"{root}{NOTICES_OUTPUT}\">Third-party notices</a>"),
        ];
        if let Some(url) = &self.options.repository {
            links.push(format!(
                "<a href=\"{}\">Source repository</a>",
                escape_attr(url)
            ));
        }
        format!(
            "<footer class=\"site-footer\">\n<div class=\"footer-inner\">\n<p class=\"footer-links\">{}</p>\n</div>\n</footer>",
            links.join("")
        )
    }

    fn page(&self, page: Page<'_>) -> String {
        let root = page
            .root
            .map_or_else(|| root_of(page.output), str::to_owned);
        let title = if page.title == "Wodget" {
            page.title.to_owned()
        } else {
            format!("{} – Wodget", page.title)
        };
        format!(
            "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\n<meta http-equiv=\"Content-Security-Policy\" content=\"{PAGE_CSP}\">\n<title>{}</title>\n<meta name=\"description\" content=\"{}\">\n<link rel=\"icon\" href=\"{root}assets/mark.svg\" type=\"image/svg+xml\">\n<link rel=\"stylesheet\" href=\"{root}assets/site.css\">\n<link rel=\"stylesheet\" href=\"{root}assets/chrome.css\">\n<script src=\"{root}assets/site.js\"></script>\n<script src=\"{root}assets/chrome.js\" defer></script>\n<script src=\"{root}assets/search.js\" defer></script>\n</head>\n<body class=\"{}\">\n{}\n{}\n{}\n</body>\n</html>\n",
            escape_text(&title),
            escape_attr(page.description),
            page.class,
            self.header(&root, page.section, "main"),
            page.body,
            self.footer(&root),
        )
    }

    fn chapter_page(&self, index: usize, doc: &Document) -> String {
        let chapter = &GUIDE[index];
        let output = chapter.output;
        let list = |class: &str| {
            let mut items = String::new();
            for (i, c) in GUIDE.iter().enumerate().skip(1) {
                let current = if i == index {
                    " aria-current=\"page\""
                } else {
                    ""
                };
                items.push_str(&format!(
                    "<li><a href=\"{}\"{current}>{}</a></li>",
                    relative(output, c.output),
                    escape_text(c.nav)
                ));
            }
            let overview_current = if index == 0 {
                " aria-current=\"page\""
            } else {
                ""
            };
            format!(
                "<a class=\"{class}-overview\" href=\"{}\"{overview_current}>Overview</a><ol class=\"{class}-chapters\">{items}</ol>",
                relative(output, GUIDE[0].output)
            )
        };
        let mut toc = String::new();
        let entries: Vec<_> = doc.headings.iter().filter(|h| h.level <= 3).collect();
        if entries.len() >= 2 {
            toc.push_str("<aside class=\"toc\" aria-labelledby=\"toc-title\"><p class=\"toc-title\" id=\"toc-title\">On this page</p><ul>");
            for heading in entries {
                toc.push_str(&format!(
                    "<li class=\"toc-level-{}\"><a href=\"#{}\">{}</a></li>",
                    heading.level,
                    escape_attr(&heading.id),
                    escape_text(&heading.text)
                ));
            }
            toc.push_str("</ul></aside>");
        }
        let mut pager = String::new();
        if index > 0 {
            let previous = &GUIDE[index - 1];
            pager.push_str(&format!(
                "<a class=\"pager-previous\" href=\"{}\" rel=\"prev\"><span class=\"pager-direction\">Previous</span><span class=\"pager-title\">{}</span></a>",
                relative(output, previous.output),
                escape_text(previous.nav)
            ));
        }
        if let Some(next) = GUIDE.get(index + 1) {
            pager.push_str(&format!(
                "<a class=\"pager-next\" href=\"{}\" rel=\"next\"><span class=\"pager-direction\">Next</span><span class=\"pager-title\">{}</span></a>",
                relative(output, next.output),
                escape_text(next.nav)
            ));
        }
        let body = format!(
            "<div class=\"docs-layout\">\n<nav class=\"guide-nav\" aria-label=\"Developer guide\">{}</nav>\n<details class=\"guide-menu\"><summary>Developer guide chapters</summary><nav aria-label=\"Developer guide\">{}</nav></details>\n<main id=\"main\" class=\"doc\" tabindex=\"-1\">\n<article class=\"prose\">\n<h1>{}</h1>\n{}{}</article>\n<nav class=\"pager\" aria-label=\"Previous and next chapters\">{pager}</nav>\n</main>\n{toc}\n</div>",
            list("guide-nav"),
            list("guide-menu"),
            doc.title.html,
            doc.html,
            self.edit_link(chapter.source),
        );
        self.page(Page {
            output,
            root: None,
            title: &doc.title.text,
            description: chapter.summary,
            section: Section::Guide,
            class: "page-guide",
            body,
        })
    }

    /// A link to edit `source` on the repository host, when one is configured.
    /// It follows the same `URL/edit/REVISION/PATH` convention as the
    /// `blob` and `tree` links.
    fn edit_link(&self, source: &str) -> String {
        self.options
            .repository
            .as_ref()
            .map_or_else(String::new, |url| {
                format!(
                    "<p class=\"edit-link\"><a href=\"{}/edit/{}/{}\">Edit this page</a></p>\n",
                    escape_attr(url),
                    escape_attr(&self.options.revision),
                    encode_path(source)
                )
            })
    }

    fn why_page(&self, doc: &Document) -> String {
        let body = format!(
            "<main id=\"main\" class=\"plain-page\" tabindex=\"-1\">\n<article class=\"prose\">\n<h1>{}</h1>\n{}{}</article>\n</main>",
            doc.title.html,
            doc.html,
            self.edit_link(WHY_SOURCE)
        );
        self.page(Page {
            output: WHY_OUTPUT,
            root: None,
            title: &doc.title.text,
            description: "Why Wodget is a typed UI language agents can write in with bounded security impact: capabilities mediate effects, flow contracts control data, and the flow-contract graph checker and an actor-fetch reference model have machine-checked Verus proofs.",
            section: Section::Other,
            class: "page-plain",
            body,
        })
    }

    /// Where each diagnostic code is named in the guide and the Why page: the
    /// page, its title, and the section heading above the mention.
    fn code_mentions(&self) -> Result<BTreeMap<String, Vec<Mention>>, String> {
        let known: BTreeSet<&str> = self.catalog.codes.iter().map(|c| c.code.as_str()).collect();
        let mut pages: Vec<(&str, &str)> = GUIDE.iter().map(|c| (c.source, c.output)).collect();
        pages.push((WHY_SOURCE, WHY_OUTPUT));
        let mut mentions: BTreeMap<String, Vec<Mention>> = BTreeMap::new();
        for (source, output) in pages {
            let text = strip_navigation_line(&self.repo.read_text(source)?);
            let mut title = String::new();
            let mut section = String::new();
            let mut fenced = false;
            for line in text.lines() {
                if line.trim_start().starts_with("```") {
                    fenced = !fenced;
                }
                if !fenced && let Some(heading) = line.strip_prefix('#') {
                    let level = 1 + heading.chars().take_while(|c| *c == '#').count();
                    let heading = heading.trim_start_matches('#').trim().replace('`', "");
                    if level == 1 {
                        title = heading;
                    } else {
                        section = heading;
                    }
                    continue;
                }
                for word in line.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) {
                    if !known.contains(word) {
                        continue;
                    }
                    let list = mentions.entry(word.to_owned()).or_default();
                    let mention = Mention {
                        output: output.to_owned(),
                        title: title.clone(),
                        section: section.clone(),
                    };
                    if !list.contains(&mention) {
                        list.push(mention);
                    }
                }
            }
        }
        Ok(mentions)
    }

    fn errors_page(&self) -> String {
        let codes = &self.catalog.codes;
        let mut body = format!(
            "<main id=\"main\" class=\"plain-page\" tabindex=\"-1\">\n<article class=\"prose\">\n<h1>Diagnostic codes</h1>\n<p>When the compiler rejects a program, or warns about one, it names the problem with a code such as <code>CAP_DENIED</code> and gives a message about your program. This list holds the {} codes the compiler reports at a call site written in its source, read when this site was built from compiler version {}. Each page shows the message texts written beside the code, with <code>…</code> where the compiler fills in a name from your program, and the guide sections that discuss it.</p>\n<p>The playground links each problem it shows to its page here. A code the compiler assembles from other text is not listed.</p>\n",
            codes.len(),
            escape_text(&self.catalog.version)
        );
        for area in crate::errors::AREAS {
            let in_area: Vec<_> = codes.iter().filter(|c| c.area() == area).collect();
            if in_area.is_empty() {
                continue;
            }
            body.push_str(&format!(
                "<h2 id=\"{}\">{}</h2>\n<dl class=\"code-list\">\n",
                markdown::slug(area),
                escape_text(area)
            ));
            for code in in_area {
                let summary = code
                    .messages
                    .iter()
                    .next()
                    .map_or("Its message is built where it is reported.", String::as_str);
                body.push_str(&format!(
                    "<dt><a href=\"{0}.html\"><code>{0}</code></a></dt><dd>{1}</dd>\n",
                    code.code,
                    escape_text(summary)
                ));
            }
            body.push_str("</dl>\n");
        }
        body.push_str("</article>\n</main>");
        self.page(Page {
            output: ERRORS_OUTPUT,
            root: None,
            title: "Diagnostic codes",
            description: "Every diagnostic code the Wodget compiler reports, with its messages and the guide sections that discuss it.",
            section: Section::Other,
            class: "page-plain",
            body,
        })
    }

    fn error_page(&self, code: &crate::errors::Code, mentions: Option<&Vec<Mention>>) -> String {
        let output = format!("errors/{}.html", code.code);
        let mut body = format!(
            "<main id=\"main\" class=\"plain-page\" tabindex=\"-1\">\n<article class=\"prose\">\n<p class=\"code-crumbs\"><a href=\"index.html\">Diagnostic codes</a> / {}</p>\n<h1><code>{}</code></h1>\n",
            escape_text(code.area()),
            code.code
        );
        if code.messages.is_empty() {
            body.push_str("<p>The compiler builds this code's message where it reports it, from the construct it rejects.</p>\n");
        } else {
            body.push_str("<p>The compiler reports this code with messages such as these, where <code>…</code> stands for a name or value from your program:</p>\n<ul class=\"code-messages\">\n");
            for message in code.messages.iter().take(12) {
                body.push_str(&format!("<li><code>{}</code></li>\n", escape_text(message)));
            }
            body.push_str("</ul>\n");
            if code.messages.len() > 12 {
                body.push_str(&format!(
                    "<p>{} more messages are written in the source files below.</p>\n",
                    code.messages.len() - 12
                ));
            }
        }
        body.push_str("<h2 id=\"described\">Where it is discussed</h2>\n");
        match mentions {
            Some(mentions) if !mentions.is_empty() => {
                body.push_str("<ul>\n");
                for mention in mentions {
                    let section = if mention.section.is_empty() {
                        String::new()
                    } else {
                        format!(", under {}", escape_text(&mention.section))
                    };
                    body.push_str(&format!(
                        "<li><a href=\"{}\">{}</a>{section}</li>\n",
                        relative(&output, &mention.output),
                        escape_text(&mention.title)
                    ));
                }
                body.push_str("</ul>\n");
            }
            _ => body.push_str("<p>No guide chapter names this code. Search the guide for the construct in the message, or read where the compiler reports it.</p>\n"),
        }
        body.push_str(
            "<h2 id=\"source\">Where the compiler reports it</h2>\n<ul class=\"code-sources\">\n",
        );
        for file in &code.files {
            match self.repository_url(file, false) {
                Some(url) => body.push_str(&format!(
                    "<li><a href=\"{}\"><code>{}</code></a></li>\n",
                    escape_attr(&url),
                    escape_text(file)
                )),
                None => body.push_str(&format!("<li><code>{}</code></li>\n", escape_text(file))),
            }
        }
        body.push_str("</ul>\n</article>\n</main>");
        let title = format!("{} – Diagnostic codes", code.code);
        self.page(Page {
            output: &output,
            root: None,
            title: &title,
            description: "A Wodget diagnostic code: its messages, where the guide discusses it, and where the compiler reports it.",
            section: Section::Other,
            class: "page-plain",
            body,
        })
    }

    /// The index `assets/search.js` reads: one entry per section of the guide
    /// and the Why page, and one per diagnostic code, component and
    /// playground example. URLs are relative to the site root.
    fn search_index(&self, chapters: &[(usize, Document)], why: &Document) -> String {
        let mut entries = Vec::new();
        let mut pages: Vec<(&str, &Document)> = chapters
            .iter()
            .map(|(index, doc)| (GUIDE[*index].output, doc))
            .collect();
        pages.push((WHY_OUTPUT, why));
        for (output, doc) in pages {
            for (heading, text) in sections(doc) {
                let (section, url) = match heading {
                    Some(h) => (h.text.clone(), format!("{output}#{}", h.id)),
                    None => (String::new(), output.to_owned()),
                };
                entries.push(json!({"k":"page","t":doc.title.text,"s":section,"u":url,"x":clip(&text, 1600)}));
            }
        }
        for code in &self.catalog.codes {
            let messages: Vec<&str> = code.messages.iter().map(String::as_str).collect();
            entries.push(json!({"k":"code","t":code.code,"s":format!("Diagnostic code, {}", code.area()),"u":format!("errors/{}.html", code.code),"x":clip(&messages.join("; "), 600)}));
        }
        for entry in crate::components::ENTRIES {
            entries.push(json!({"k":"component","t":entry.name,"s":"Gallery component","u":format!("component/{}", entry.key),"x":entry.summary}));
        }
        for example in crate::playground::EXAMPLES {
            entries.push(json!({"k":"example","t":example.name,"s":"Playground example","u":format!("playground?example={}", example.key),"x":example.summary}));
        }
        for demo in GALLERY_DEMOS {
            entries.push(json!({"k":"page","t":demo.title,"s":"Gallery","u":format!("{GALLERY_OUTPUT}#{}", demo.anchor),"x":demo.summary}));
        }
        entries.push(json!({"k":"page","t":"Components","s":"Gallery","u":format!("{GALLERY_OUTPUT}#components"),"x":"Reusable headless UI components from libraries/ui with live interactive demos and API documentation."}));
        entries.push(json!({"k":"page","t":"Interactive Components","s":"Gallery","u":format!("{GALLERY_OUTPUT}#interactive"),"x":"Complex interactive host view adapters including Spatial Whiteboard (canvas_board) and Document Editor (document_editor)."}));
        serde_json::to_string(&json!({"version":self.catalog.version,"entries":entries}))
            .expect("json")
    }

    /// `llms.txt`, `llms-full.txt` and the Markdown of each guide chapter
    /// beside its page, for language models and other text readers.
    fn llms_files(&self) -> Result<Vec<(String, String)>, String> {
        let markdown_of = |output: &str| output.replace(".html", ".md");
        let mut files = Vec::new();
        let mut index = format!(
            "# Wodget\n\n> Wodget {} is a typed UI language that AI agents can write in while the security impact of their code stays bounded. The source requests capabilities; a separately approved policy grants them; an optional flow contract states where data must not go. The Rust compiler checks types, capabilities, and flow contracts (`--flow-contract=FILE`) before emitting per-actor isolated WebAssembly bundles (`compile-wasm`, with optional `--enable-ssr` streaming HTML SSR and strict `confirmReplay` hydration receipts) or legacy JS/SES bundles. Four scoped Verus formal families are verified in CI (854 obligations across `FG-01..07`, `FM-01..08`, `AI-02..06`, `FL-01..03`, and `FS-01`); guarantees remain conditional on explicit unproved premises (`W-A1..W-A5`, `F-A1..F-A6`, `L-A1..L-A3`), and the browser, WASM engine, Rust-to-WASM compiler, and thin DOM shell remain outside formal scope.\n\n## Developer guide\n\nRead in order. Each link is the chapter's Markdown.\n\n",
            self.catalog.version
        );
        let mut full = format!(
            "# Wodget {} developer guide\n\nEvery chapter of the guide, in reading order, followed by the Why Wodget page. Relative links point into the repository.\n",
            self.catalog.version
        );
        let mut pages: Vec<(&str, &str, &str, &str)> = GUIDE
            .iter()
            .map(|c| (c.source, c.output, c.nav, c.summary))
            .collect();
        pages.push((
            WHY_SOURCE,
            WHY_OUTPUT,
            "Why Wodget",
            "How agents can write Wodget with bounded security impact, and what is proved.",
        ));
        for (i, (source, output, name, summary)) in pages.iter().enumerate() {
            let text = strip_navigation_line(&self.repo.read_text(source)?);
            let copy = markdown_of(output);
            if i == GUIDE.len() {
                index.push_str("\n## More\n\n");
            }
            index.push_str(&format!("- [{name}]({copy}): {summary}\n"));
            full.push_str(&format!("\n---\n\n{}\n", text.trim()));
            files.push((copy, text));
        }
        index.push_str(&format!(
            "- [Diagnostic codes]({ERRORS_OUTPUT}): every code the compiler reports, with its messages.\n- [The whole guide in one file](llms-full.txt)\n"
        ));
        files.push(("llms.txt".into(), index));
        files.push(("llms-full.txt".into(), full));
        Ok(files)
    }

    fn notices_page(&self, doc: &Document) -> String {
        let mut licenses = format!(
            "<li><a href=\"{LICENSE_OUTPUT}\">Apache License 2.0</a>, the project license</li><li><a href=\"licenses/NOTICE.txt\">Project NOTICE</a></li>"
        );
        for license in ses_licenses(self.repo) {
            let name = repo::file_name(&license);
            licenses.push_str(&format!(
                "<li><a href=\"licenses/ses/{name}.txt\">{}</a>, distributed with the legacy JavaScript + SES compilation target</li>",
                escape_text(name)
            ));
        }
        let body = format!(
            "<main id=\"main\" class=\"plain-page\" tabindex=\"-1\">\n<article class=\"prose\">\n<h1>{}</h1>\n{}<h2 id=\"license-texts\">License texts published with this site</h2>\n<ul>{licenses}</ul>\n</article>\n</main>",
            doc.title.html, doc.html
        );
        self.page(Page {
            output: NOTICES_OUTPUT,
            root: None,
            title: &doc.title.text,
            description: "Licenses and notices for Wodget and the third-party material it includes.",
            section: Section::Other,
            class: "page-plain",
            body,
        })
    }

    fn crumbs(&self, path: &str, output: &str) -> String {
        let mut items = vec![format!(
            "<li><a href=\"{}\">Examples</a></li>",
            relative(output, EXAMPLES_OUTPUT)
        )];
        let segments: Vec<&str> = path.split('/').skip(1).collect();
        for (i, segment) in segments.iter().enumerate() {
            let prefix = format!("examples/{}", segments[..=i].join("/"));
            let last = i + 1 == segments.len();
            if last {
                items.push(format!(
                    "<li aria-current=\"page\">{}</li>",
                    escape_text(segment)
                ));
            } else if let Some(Route::ExampleDir(dir)) = self.routes.get(&prefix) {
                items.push(format!(
                    "<li><a href=\"{}\">{}</a></li>",
                    relative(output, dir),
                    escape_text(segment)
                ));
            } else {
                items.push(format!("<li>{}</li>", escape_text(segment)));
            }
        }
        format!(
            "<nav class=\"crumbs\" aria-label=\"Breadcrumb\"><ol>{}</ol></nav>",
            items.join("")
        )
    }

    fn backlinks(&self, path: &str, output: &str, titles: &BTreeMap<String, String>) -> String {
        let Some(sources) = self.backlinks.get(path) else {
            return String::new();
        };
        let items: Vec<String> = sources
            .iter()
            .filter(|source| source.as_str() != output)
            .filter_map(|source| {
                let title = titles.get(source)?;
                Some(format!(
                    "<li><a href=\"{}\">{}</a></li>",
                    relative(output, source),
                    escape_text(title)
                ))
            })
            .collect();
        if items.is_empty() {
            return String::new();
        }
        format!(
            "<section class=\"backlinks\" aria-labelledby=\"referenced-in\"><h2 id=\"referenced-in\">Referenced in</h2><ul>{}</ul></section>",
            items.join("")
        )
    }

    fn source_page(
        &self,
        path: &str,
        output: &str,
        titles: &BTreeMap<String, String>,
    ) -> Result<String, String> {
        let text = self.repo.read_text(path)?;
        let language = language_of(path);
        let highlighted = highlight::highlight(language, text.trim_end_matches('\n'));
        let mut lines = String::new();
        for (number, line) in highlighted.split('\n').enumerate() {
            lines.push_str(&format!(
                "<span class=\"line\" id=\"L{}\">{line}</span>\n",
                number + 1
            ));
        }
        let count = highlighted.split('\n').count();
        let name = repo::file_name(path);
        let mut meta = format!(
            "{}, {count} line{}. <a href=\"{}\" download>Download</a>",
            kind_of(path),
            if count == 1 { "" } else { "s" },
            encode_path(name)
        );
        if let Some(url) = self.repository_url(path, false) {
            meta.push_str(&format!(
                " <a href=\"{}\">View in the repository</a>",
                escape_attr(&url)
            ));
        }
        let body = format!(
            "<main id=\"main\" class=\"source-page\" tabindex=\"-1\">\n{}\n<h1 class=\"source-title\">{}</h1>\n<p class=\"source-meta\">{meta}</p>\n<div class=\"code source\"><pre><code class=\"{} numbered\">{lines}</code></pre></div>\n{}\n</main>",
            self.crumbs(path, output),
            escape_text(name),
            highlight::class_for(language),
            self.backlinks(path, output, titles)
        );
        Ok(self.page(Page {
            output,
            root: None,
            title: path.strip_prefix("examples/").unwrap_or(path),
            description: &format!("Source of {path}, an example from the Wodget developer guide."),
            section: Section::Examples,
            class: "page-source",
            body,
        }))
    }

    fn directory_page(
        &self,
        path: &str,
        output: &str,
        readme: Option<&Document>,
        titles: &BTreeMap<String, String>,
    ) -> Result<String, String> {
        let mut files = String::new();
        for file in self.repo.files_below(path) {
            if repo::file_name(&file) == "README.md" && repo::parent(&file) == path {
                continue;
            }
            let Some(route) = self.routes.get(&file) else {
                continue;
            };
            let relative_name = file.strip_prefix(&format!("{path}/")).unwrap_or(&file);
            files.push_str(&format!(
                "<li><a href=\"{}\">{}</a><span class=\"file-kind\">{}</span></li>",
                relative(output, &self.output_of(route)),
                escape_text(relative_name),
                kind_of(&file)
            ));
        }
        let name = path.strip_prefix("examples/").unwrap_or(path);
        let (title, heading, intro) = match readme {
            Some(doc) => (
                doc.title.text.clone(),
                doc.title.html.clone(),
                doc.html.clone(),
            ),
            None => (
                name.to_owned(),
                escape_text(name),
                format!(
                    "<p>The files of the <code>{}</code> example.</p>\n",
                    escape_text(path)
                ),
            ),
        };
        let mut repository = String::new();
        if let Some(url) = self.repository_url(path, true) {
            repository = format!(
                "<p class=\"source-meta\"><a href=\"{}\">View this directory in the repository</a></p>",
                escape_attr(&url)
            );
        }
        let readme_path = format!("{path}/README.md");
        let mut backlinks = self.backlinks(path, output, titles);
        if backlinks.is_empty() {
            backlinks = self.backlinks(&readme_path, output, titles);
        }
        let body = format!(
            "<main id=\"main\" class=\"source-page\" tabindex=\"-1\">\n{}\n<article class=\"prose\">\n<h1>{heading}</h1>\n{intro}</article>\n{repository}<section class=\"file-section\" aria-labelledby=\"files\"><h2 id=\"files\">Files</h2><ul class=\"file-list\">{files}</ul></section>\n{backlinks}\n</main>",
            self.crumbs(path, output)
        );
        Ok(self.page(Page {
            output,
            root: None,
            title: &title,
            description: &format!("The {name} example from the Wodget developer guide."),
            section: Section::Examples,
            class: "page-source",
            body,
        }))
    }

    fn examples_page(
        &self,
        routes: &[(String, Route)],
        titles: &BTreeMap<String, String>,
    ) -> String {
        // Group routed files under their top-level example.
        let mut groups: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
        for (path, route) in routes {
            let Some(rest) = path.strip_prefix("examples/") else {
                continue;
            };
            let top = rest.split('/').next().unwrap_or(rest).to_owned();
            if matches!(route, Route::ExampleDir(_)) && path != &format!("examples/{top}") {
                continue;
            }
            groups
                .entry(top)
                .or_default()
                .push((path.clone(), self.output_of(route)));
        }
        let mut items = String::new();
        for (top, entries) in &groups {
            let path = format!("examples/{top}");
            let mut referenced: BTreeSet<&String> = BTreeSet::new();
            for (entry, _) in entries {
                if let Some(sources) = self.backlinks.get(entry) {
                    referenced.extend(
                        sources
                            .iter()
                            .filter(|s| GUIDE.iter().any(|c| c.output == s.as_str())),
                    );
                }
            }
            let (href, label) = match self.routes.get(&path) {
                Some(Route::ExampleDir(output)) => (
                    relative(EXAMPLES_OUTPUT, output),
                    titles.get(output).cloned().unwrap_or_else(|| top.clone()),
                ),
                _ => (
                    relative(EXAMPLES_OUTPUT, &entries[0].1),
                    entries[0]
                        .0
                        .strip_prefix("examples/")
                        .unwrap_or(top)
                        .to_owned(),
                ),
            };
            let files: Vec<String> = entries
                .iter()
                .filter(|(entry, _)| entry != &path)
                .map(|(entry, output)| {
                    format!(
                        "<li><a href=\"{}\">{}</a></li>",
                        relative(EXAMPLES_OUTPUT, output),
                        escape_text(entry.strip_prefix(&format!("{path}/")).unwrap_or(entry))
                    )
                })
                .collect();
            let chapters: Vec<String> = referenced
                .iter()
                .filter_map(|source| {
                    let title = GUIDE.iter().find(|c| c.output == source.as_str())?.nav;
                    Some(format!(
                        "<a href=\"{}\">{}</a>",
                        relative(EXAMPLES_OUTPUT, source),
                        escape_text(title)
                    ))
                })
                .collect();
            items.push_str(&format!(
                "<li class=\"example\"><h2 class=\"example-name\"><a href=\"{href}\">{}</a></h2>{}{}</li>\n",
                escape_text(&label),
                if chapters.is_empty() {
                    String::new()
                } else {
                    format!("<p class=\"example-used\">Used in {}</p>", join_words(&chapters))
                },
                if files.len() > 1 || (files.len() == 1 && self.routes.contains_key(&path)) {
                    format!("<ul class=\"example-files\">{}</ul>", files.join(""))
                } else {
                    String::new()
                }
            ));
        }
        let body = format!(
            "<main id=\"main\" class=\"plain-page\" tabindex=\"-1\">\n<div class=\"prose\"><h1>Examples</h1>\n<p>These are the example sources the developer guide links to, shown as they are in the repository. Each chapter explains how to check, compile and run its examples.</p></div>\n<ul class=\"example-list\">\n{items}</ul>\n</main>"
        );
        self.page(Page {
            output: EXAMPLES_OUTPUT,
            root: None,
            title: "Examples",
            description: "Example Wodget sources from the developer guide.",
            section: Section::Examples,
            class: "page-plain",
            body,
        })
    }

    fn home_page(&self, demo: &Demo) -> Result<String, String> {
        let spec = &DEMOS[0];
        let source = self.repo.read_text(spec.source)?;
        let policy = self.repo.read_text(spec.policy)?;
        let contract = self.repo.read_text(spec.contract)?;
        let check = demo.check_output.trim();
        let (verdict, detail) = check.split_once("; ").unwrap_or((check, ""));
        let source_href = format!("{}.html", spec.source);
        let contract_href = format!("{}.html", spec.contract);
        let policy_href = format!("{}.html", spec.policy);
        let chapters: String = GUIDE
            .iter()
            .skip(1)
            .map(|c| {
                format!(
                    "<li><a href=\"{}\">{}</a><p>{}</p></li>",
                    c.output,
                    escape_text(c.nav),
                    escape_text(c.summary)
                )
            })
            .collect();
        let clone = match &self.options.repository {
            Some(url) => format!("git clone {url}.git\n"),
            None => String::new(),
        };
        let commands = format!(
            "{clone}cargo build --locked\ncargo run --locked -- --flow-contract={contract} check {source} {policy}\ncargo run --locked -- compile-wasm {source} {policy} dist-hello\ncargo run --locked -- serve dist-hello 4000",
            source = spec.source,
            policy = spec.policy,
            contract = spec.contract
        );
        let body = format!(
            r#"<main id="main" class="home" tabindex="-1">
<section class="hero" aria-labelledby="hero-title">
<div class="hero-split">
<div class="hero-copy">
<p class="hero-eyebrow">Capability-based UI language &amp; compiler</p>
<h1 id="hero-title" class="hero-title"><span>Let agents build the UI.</span> <span>Focus your review on the code that counts.</span></h1>
<p class="hero-lede">Wodget lets your agents build user interfaces with verifiable security properties. Security-sensitive effects like API connections and loading third-party assets are separated from presentation and display logic, so your agent can develop the visual design freely while you focus your review on the capability code.</p>
<p class="hero-actions"><a class="button button-primary" href="playground?example=benefits-intake">Try the Playground</a><a class="button" href="docs/index.html">Read the Guide</a><a class="button" href="why.html">Why Wodget</a></p>
</div>
<aside class="stack-card" aria-label="Separated ownership layers">
<div class="stack-head"><span class="stack-kicker">Separated by design</span><span class="stack-badge">Verified at compile time</span></div>
<div class="stack-layer stack-source"><div class="stack-layer-top"><span class="stack-file">app.wodget</span><span class="stack-role">Agent-authored</span></div><p>Layout, state, styling, animation, and display logic. Cannot call arbitrary APIs or load unlisted third-party assets.</p></div>
<div class="stack-layer stack-policy"><div class="stack-layer-top"><span class="stack-file">policy.json</span><span class="stack-role">Owner-reviewed</span></div><p>Declares approved API capabilities, endpoints, and third-party asset grants in one auditable file.</p></div>
<div class="stack-layer stack-admit"><div class="stack-layer-top"><span class="stack-file">flow.contract.json</span><span class="stack-role">Compiler-checked</span></div><p>PII and PHI allowed on screen, rejected before build if routed to an unapproved external API integration.</p></div>
</aside>
</div>
</section>

<section class="features" aria-label="Core properties">
<div class="feature-grid">
<article class="feature-card"><span class="feature-bar bar-source"></span><h2>Capability-based separation</h2><p>Security-sensitive effects like API connections and loading third-party assets live behind explicit capabilities, separate from presentation, animation, and display logic.</p></article>
<article class="feature-card"><span class="feature-bar bar-admit"></span><h2>Compiler-verified flow contracts</h2><p>Control the flow of information through your application with a contract verified by the Wodget compiler. Allow sensitive data like PII or PHI on screen while blocking it from unapproved APIs; violations fail to compile.</p></article>
<article class="feature-card"><span class="feature-bar bar-policy"></span><h2>Review the code that counts</h2><p>By isolating the security-sensitive parts of frontend development, developers focus their review on the capability boundary while benefiting from the speed of agentic coding for display and visuals.</p></article>
</div>
</section>

<section class="flow" aria-labelledby="flow-title">
<h2 id="flow-title">See a flow contract stop a leak at compile time</h2>
<p class="section-lede">An applicant enters an SSN into an intake form. The policy lets the intake actor file it with the system of record and post a status to a public lobby screen. The owner's flow contract adds one rule: nothing that depends on the SSN may reach <code>post_status</code>. The compiler checked each edit below when this site was built.</p>
<div class="flow-frame"><iframe src="play/flow/index.html" title="An intake form's two actors and flow contract, with two edits that would leak the SSN" loading="lazy"></iframe></div>
<p class="section-more"><a href="docs/tutorial.html">Write a flow contract in the tutorial</a></p>
</section>

<section class="owners" aria-labelledby="owners-title">
<h2 id="owners-title">Three documents, three owners</h2>
<p class="section-lede">Routine interface work changes only the source. A new network destination, a database credential or access to another actor's state needs a visible policy decision.</p>
<div class="owner-grid">
<div class="owner owner-source"><h3>Source</h3><p>Application authors and agents describe typed state, views, pure computations, actions and the capabilities they request.</p></div>
<div class="owner owner-policy"><h3>Policy</h3><p>The application or environment owner approves schemas, actor grants and provider bindings. Source cannot grant itself authority.</p></div>
<div class="owner owner-compiler"><h3>Compiler and host</h3><p>They admit the source and policy pair, emit the program, render views and mediate validated effects. Server authorization stays independent.</p></div>
</div>
<p class="owners-note">A flow contract is an optional fourth document, also the owner's. It names sources and sinks and forbids edges between them, and only <code>check --flow-contract=FILE</code> reads it. Hello World below has one.</p>
<div class="admission">
<section class="pane pane-source" aria-labelledby="pane-source">
<header class="pane-head"><h2 id="pane-source" class="pane-file"><a href="{source_href}">app.wodget</a></h2><p class="pane-owner">Source, written by you or an agent</p></header>
{source_code}</section>
<div class="admission-side">
<section class="pane pane-policy" aria-labelledby="pane-policy">
<header class="pane-head"><h2 id="pane-policy" class="pane-file"><a href="{policy_href}">policy.json</a></h2><p class="pane-owner">Policy, approved by the environment owner</p></header>
{policy_code}<p class="pane-note">The greeter may post to the board, and the reader may only read it. Neither gets anything else.</p>
</section>
<section class="pane pane-contract" aria-labelledby="pane-contract">
<header class="pane-head"><h2 id="pane-contract" class="pane-file"><a href="{contract_href}">flow.contract.json</a></h2><p class="pane-owner">Flow contract, also the owner's</p></header>
{contract_code}<p class="pane-note">The name typed into the greeter must never reach the board. Post it instead of the count and <code>check</code> rejects the program.</p>
</section>
<section class="pane pane-verdict" aria-labelledby="pane-verdict">
<header class="pane-head"><h2 id="pane-verdict" class="pane-file">check</h2><p class="pane-owner">The compiler admits the program and checks the rule</p></header>
<pre class="verdict"><code><span class="verdict-command">cargo run -- --flow-contract=flow.contract.json check app.wodget policy.json</span>
<span class="verdict-ok">{verdict}</span>{detail}</code></pre>
</section>
<section class="pane pane-live" aria-labelledby="pane-live">
<header class="pane-head"><h2 id="pane-live" class="pane-file"><a href="play/{name}/index.html">Compiled app</a></h2><p class="pane-owner">Built from this source by compile-wasm</p></header>
<iframe class="live-frame" src="play/{name}/index.html" title="Hello World, compiled from the source shown on this page" loading="lazy"></iframe>
</section>
</div>
</div>
</section>

<section class="model" aria-labelledby="model-title">
<h2 id="model-title">The language in brief</h2>
<dl class="model-list">
<div><dt><code>actor</code></dt><dd>An authority boundary with local state, resources, actions and a view. It is not an authenticated user.</dd></div>
<div><dt><code>state</code> and <code>derive</code></dt><dd>Mutable local data, and pure read-only computations over it.</dd></div>
<div><dt><code>component</code></dt><dd>Reusable presentation with typed props, events, slots and instance-local state. It never becomes a new authority.</dd></div>
<div><dt><code>data</code></dt><dd>A declared shared compartment with closed fields, not a remote database table.</dd></div>
<div><dt><code>capability</code></dt><dd>A named effect contract: a shared-field write, query, mutation, stream or host view service.</dd></div>
<div><dt><code>resource</code></dt><dd>Actor-owned query or stream state with explicit scheduling and disposal, so stale replies cannot replace current results.</dd></div>
<div><dt><code>module</code></dt><dd>Compile-time organization of reusable definitions. Importing one adds no grants.</dd></div>
</dl>
<p class="section-more"><a href="docs/language-tour.html">Take the language tour</a></p>
</section>

<section class="start" aria-labelledby="start-title">
<h2 id="start-title">Run Hello World</h2>
<p class="section-lede">You need the pinned Rust toolchain and a Chromium-based browser. There is no Node, npm, TypeScript or Python step. Run these from the repository root, then open <code>http://127.0.0.1:4000</code>.</p>
{commands_code}<p class="section-more"><a href="docs/setup.html">Full setup and troubleshooting</a></p>
</section>

<section class="guide" aria-labelledby="guide-title">
<h2 id="guide-title">Read the guide in order</h2>
<ol class="guide-list">{chapters}</ol>
</section>
</main>"#,
            source_code = markdown::code_block("wodget", source.trim_end()),
            policy_code = markdown::code_block("json", policy.trim_end()),
            contract_code = markdown::code_block("json", contract.trim_end()),
            verdict = escape_text(verdict),
            detail = if detail.is_empty() {
                String::new()
            } else {
                format!("\n{}", escape_text(detail))
            },
            name = spec.name,
            commands_code = markdown::code_block("text", &commands),
        );
        Ok(self.page(Page {
            output: OVERVIEW_OUTPUT,
            root: None,
            title: "Overview",
            description: "Wodget lets your agents build user interfaces with verifiable security properties: capabilities separate APIs and assets from presentation, and compiler-verified flow contracts control where sensitive data can go.",
            section: Section::Home,
            class: "page-home",
            body,
        }))
    }

    /// Gallery page covering themes, individual headless components from
    /// `libraries/ui`, charts and data visualizations, and complex interactive
    /// host adapters (`canvas_board`, `document_editor`).
    fn gallery_page(&self) -> String {
        let source_link = |demo: &GalleryDemo| {
            let parent = repo::parent(demo.source);
            if parent == EXAMPLES {
                format!("{}.html", demo.source)
            } else {
                format!("{parent}/index.html")
            }
        };

        let render_demo_block = |demo: &GalleryDemo, heading_tag: &str| {
            let source_href = source_link(demo);
            format!(
                "<div class=\"gallery-demo-block\" id=\"{anchor}\">\n\
<div class=\"gallery-head\">\n\
<div>\n\
<{heading_tag}>{title}</{heading_tag}>\n\
<p class=\"gallery-summary\">{summary}</p>\n\
</div>\n\
<div class=\"gallery-actions\">\n\
<a class=\"button button-primary\" href=\"play/{name}/index.html\">Open full screen</a>\n\
<a class=\"button\" href=\"{source_href}\">Browse source</a>\n\
</div>\n\
</div>\n\
<div class=\"gallery-frame-wrap\">\n\
<iframe class=\"gallery-frame\" src=\"play/{name}/index.html\" title=\"{title}\" height=\"{height}\" loading=\"lazy\"></iframe>\n\
</div>\n\
</div>\n",
                anchor = demo.anchor,
                heading_tag = heading_tag,
                title = escape_text(demo.title),
                summary = escape_text(demo.summary),
                name = demo.name,
                source_href = source_href,
                height = demo.height,
            )
        };

        let mut themes_html = String::new();
        let mut charts_html = String::new();
        let mut interactive_html = String::new();
        for demo in GALLERY_DEMOS {
            match demo.category {
                GalleryCategory::Themes => themes_html.push_str(&render_demo_block(demo, "h2")),
                GalleryCategory::Charts => charts_html.push_str(&render_demo_block(demo, "h3")),
                GalleryCategory::Interactive => {
                    interactive_html.push_str(&render_demo_block(demo, "h3"))
                }
            }
        }

        let render_component_card = |entry: &crate::components::Entry, wide: bool| {
            let height = entry.height.clamp(240, 480);
            let card_class = if wide {
                "gallery-component-card gallery-component-card-wide"
            } else {
                "gallery-component-card"
            };
            format!(
                "<article class=\"{card_class}\">\n\
<div class=\"gallery-component-head\">\n\
<div>\n\
<h4><a href=\"component/{key}\">{name}</a></h4>\n\
<p class=\"gallery-component-module\"><code>{module}</code></p>\n\
</div>\n\
<div class=\"gallery-component-links\">\n\
<a class=\"gallery-component-link\" href=\"component/{key}\">API &amp; source</a>\n\
<a class=\"gallery-component-link\" href=\"play/components/{key}/index.html\">Full screen</a>\n\
</div>\n\
</div>\n\
<p class=\"gallery-component-summary\">{summary}</p>\n\
<div class=\"gallery-component-stage\">\n\
<iframe class=\"gallery-frame\" src=\"play/components/{key}/index.html\" title=\"{name} example\" height=\"{height}\" loading=\"lazy\"></iframe>\n\
</div>\n\
</article>\n",
                card_class = card_class,
                key = entry.key,
                name = escape_text(entry.name),
                module = escape_text(entry.module),
                summary = escape_text(entry.summary),
                height = height,
            )
        };

        const STANDARD_KEYS: &[&str] = &[
            "disclosure",
            "notices",
            "form-field",
            "date-picker",
            "data-table",
            "tabs",
            "combobox",
            "menu-button",
            "listbox",
        ];
        let mut standard_cards = String::new();
        let mut primitive_cards = String::new();
        for entry in crate::components::ENTRIES {
            if STANDARD_KEYS.contains(&entry.key) {
                let wide = entry.key == "data-table";
                standard_cards.push_str(&render_component_card(entry, wide));
            } else {
                let wide = entry.key == "split-pane";
                primitive_cards.push_str(&render_component_card(entry, wide));
            }
        }

        let jump_links = "\
<a class=\"gallery-jump-link\" href=\"#themes\">Themes</a>\
<a class=\"gallery-jump-link\" href=\"#components\">Components</a>\
<a class=\"gallery-jump-link\" href=\"#charts\">Charts and Data Visualizations</a>\
<a class=\"gallery-jump-link\" href=\"#interactive\">Interactive Components</a>";

        let body = format!(
            "<main id=\"main\" class=\"doc gallery-page\" tabindex=\"-1\">\n\
<header class=\"gallery-hero\">\n\
<p class=\"eyebrow\">Gallery</p>\n\
<h1>Themes, Components, and Visualizations</h1>\n\
<p class=\"lede\">Interactive examples compiled from Wodget source to WebAssembly. Explore built-in themes, individual headless components from <code>libraries/ui</code>, charts and data visualizations, and complex interactive host view adapters.</p>\n\
<nav class=\"gallery-jump\" aria-label=\"Gallery sections\">{jump_links}</nav>\n\
</header>\n\
<section class=\"gallery-section\">\n\
{themes_html}\
</section>\n\
<section class=\"gallery-section\" id=\"components\">\n\
<div class=\"gallery-head\">\n\
<div>\n\
<h2>Components</h2>\n\
<p class=\"gallery-summary\">Reusable, headless components in <code>libraries/ui</code>. Each component is controlled: the parent actor passes state in, handles typed events back, and holds any capability grants. The Themes example above shows standard controls styled together; each card below runs its standalone example.</p>\n\
</div>\n\
</div>\n\
<h3 class=\"gallery-subhead\">Standard UI Controls</h3>\n\
<p class=\"gallery-summary\">Common form, navigation, accordion, and alert patterns comparable to standard design systems such as USWDS.</p>\n\
<div class=\"gallery-components-grid\">\n\
{standard_cards}\
</div>\n\
<h3 class=\"gallery-subhead\">Positioned and Layout Primitives</h3>\n\
<p class=\"gallery-summary\">Controls that demonstrate browser-coordinated positioning, pointer-drag resizing, and document-adjacent interaction in Wodget.</p>\n\
<div class=\"gallery-components-grid\">\n\
{primitive_cards}\
</div>\n\
</section>\n\
<section class=\"gallery-section\" id=\"charts\">\n\
<div class=\"gallery-head\">\n\
<div>\n\
<h2>Charts and Data Visualizations</h2>\n\
<p class=\"gallery-summary\">Statistical charts in <code>libraries/charts</code> render directly to local SVG without capabilities. Force-directed networks (<code>force_graph</code>), scatter plots (<code>canvas_points</code>), and slippy tile maps (<code>tile_map</code>) use typed host view adapters. Iterative spatial layouts such as Sankey diagrams and squarified treemaps run in <code>local_only</code> WebAssembly modules and return coordinates for SVG rendering.</p>\n\
</div>\n\
</div>\n\
<div class=\"gallery-interactive-stack\">\n\
{charts_html}\
</div>\n\
<div class=\"gallery-viz-table prose\" id=\"viz-layers\">\n\
<h3>Visualization Layers</h3>\n\
<p>Wodget separates statistical chart rendering from iterative layout algorithms and interactive viewports:</p>\n\
<div class=\"table-wrap\"><table>\n\
<thead><tr><th>Layer</th><th>Module or Capability</th><th>Execution Model</th><th>Examples</th></tr></thead>\n\
<tbody>\n\
<tr><td>Local SVG Charts</td><td><code>libraries/charts/*.wodget</code></td><td>Pure Wodget expressions and local SVG elements; no capabilities</td><td><code>BarChart</code>, <code>AreaLineChart</code>, <code>RadarChart</code>, <code>DonutChart</code>, <code>SparklineCard</code></td></tr>\n\
<tr><td>Host View Adapters</td><td><code>force_graph</code>, <code>canvas_points</code>, <code>tile_map</code></td><td>Typed <code>&lt;host capability=&quot;...&quot;&gt;</code> viewports</td><td>Force-directed networks, scatter plots, policy-scoped slippy tile maps</td></tr>\n\
<tr><td>Local-only WASM Layouts</td><td><code>platform.layout.sankey.v1</code>, <code>treemap.v1</code>, <code>hierarchy.v1</code>, <code>chord.v1</code>, <code>contour.v1</code>, <code>force.v1</code>, <code>geo_project.v1</code></td><td>Digest-pinned <code>local_only</code> WebAssembly modules returning coordinates for SVG rendering</td><td>Multi-stage Sankey diagrams, squarified treemaps, trees, dendrograms, chord ribbons, contours</td></tr>\n\
</tbody></table></div>\n\
</div>\n\
</section>\n\
<section class=\"gallery-section\" id=\"interactive\">\n\
<div class=\"gallery-head\">\n\
<div>\n\
<h2>Interactive Components</h2>\n\
<p class=\"gallery-summary\">Complex interactive surfaces use typed host view adapters. The actor passes a structured scene or document state into a <code>&lt;host&gt;</code> element, and user interactions return as typed events.</p>\n\
</div>\n\
</div>\n\
<div class=\"gallery-interactive-stack\">\n\
{interactive_html}\
</div>\n\
</section>\n\
<section class=\"gallery-section prose\">\n\
<p>Gallery examples and layout capabilities are covered by C1 test evidence; scoped Verus proofs cover <code>FG-01..07</code>, <code>FM-01..08</code>, <code>AI-02..06</code>, <code>FL-01..03</code>, and <code>FS-01</code> under explicit unproved premises. Read <a href=\"docs/ssr-and-aot.html\">SSR and AOT compilation</a>, <a href=\"docs/formal-verification.html\">Formal models and proofs</a>, or browse all <a href=\"examples/index.html\">Examples</a>.</p>\n\
</section>\n\
</main>",
        );
        self.page(Page {
            output: GALLERY_OUTPUT,
            root: None,
            title: "Gallery",
            description: "Interactive WebAssembly examples for Wodget themes, reusable libraries/ui components, charts and data visualizations, spatial whiteboard, and rich-text document editor.",
            section: Section::Gallery,
            class: "page-gallery",
            body,
        })
    }

    /// The host page of the site app. It is trusted HTML: it mounts the
    /// WebAssembly-compiled site app (`dom-shell.mjs` + manifest-declared WIR
    /// slices) against the shared WASM runtime modules and the compiler
    /// capability provider, and owns the sandboxed preview panel beside the
    /// app. Its header and footer are the static pages' own; `current` marks
    /// the route the page is first served for, and the host script follows
    /// later routes.
    fn app_host_page(
        &self,
        current: Section,
        page_output: &str,
        app: &AppBundle,
    ) -> Result<String, String> {
        let base = &self.options.base;
        let layout = AppRuntimeLayout::from_bundle(app)?;
        let mut preloads = String::new();
        for wir in &layout.wir_files {
            preloads.push_str(&format!(
                "\n<link rel=\"preload\" href=\"{base}app/{wir}\" as=\"fetch\" crossorigin=\"anonymous\">"
            ));
        }
        for actor_wasm_file in &layout.actor_wasm_files {
            preloads.push_str(&format!(
                "\n<link rel=\"preload\" href=\"{base}runtime/{actor_wasm_file}\" as=\"fetch\" crossorigin=\"anonymous\">"
            ));
        }
        let prerendered = app.prerendered.get(page_output);
        let needs_prehydrate_capture =
            page_output == "playground.html" || page_output.starts_with("component/");
        let swap_script = if prerendered.is_some()
            && needs_prehydrate_capture
            && app.files.contains_key("stream-swap.mjs")
        {
            format!("\n<script src=\"{base}app/stream-swap.mjs\"></script>")
        } else {
            String::new()
        };
        let (main_html, replay_script) = match prerendered {
            Some(pre) => {
                let prefix = escape_attr(&pre.dom_prefix);
                let main = format!(
                    "<main id=\"app\" class=\"workspace\" data-wodget-ssr=\"true\" data-wodget-dom-prefix=\"{prefix}\">{}</main>",
                    pre.root_html
                );
                let mut replay = String::new();
                if let Some(json) = &pre.replay_json {
                    replay.push_str(&format!(
                        "\n<script type=\"application/json\" data-wodget-replay=\"{prefix}\">{json}</script>"
                    ));
                }
                for (actor_idx, json) in &pre.per_actor_replay_json {
                    replay.push_str(&format!(
                        "\n<script type=\"application/json\" data-wodget-replay=\"a{actor_idx}\" data-wodget-prefix=\"{prefix}\">{json}</script>"
                    ));
                }
                (main, replay)
            }
            None => (
                "<main id=\"app\" class=\"workspace\"></main>".to_owned(),
                String::new(),
            ),
        };
        Ok(format!(
            "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\n<meta http-equiv=\"Content-Security-Policy\" content=\"{APP_CSP}\">\n<title>Wodget</title>\n<meta name=\"description\" content=\"Wodget lets your agents build user interfaces with verifiable security properties: capabilities separate APIs and third-party assets from presentation, and compiler-verified flow contracts control sensitive data.\">\n<link rel=\"icon\" href=\"{base}assets/mark.svg\" type=\"image/svg+xml\">\n<link rel=\"modulepreload\" href=\"{base}app/dom-shell.mjs\">\n<link rel=\"modulepreload\" href=\"{base}host/provider.mjs\">\n<link rel=\"preload\" href=\"{base}app/manifest.json\" as=\"fetch\" crossorigin=\"anonymous\">{preloads}\n<link rel=\"preload\" href=\"{base}runtime/fetch_broker_wasm.wasm\" as=\"fetch\" crossorigin=\"anonymous\">\n<link rel=\"stylesheet\" href=\"{base}app/app.css\">\n<link rel=\"stylesheet\" href=\"{base}assets/host.css\">\n<link rel=\"stylesheet\" href=\"{base}assets/chrome.css\">{swap_script}\n<script src=\"{base}assets/chrome.js\" defer></script>\n<script src=\"{base}assets/search.js\" defer></script>\n</head>\n<body>\n{}\n<noscript><p class=\"host-noscript\">This page is a Wodget program and needs JavaScript. The <a href=\"{base}{OVERVIEW_OUTPUT}\">static overview</a> and the <a href=\"{base}docs/index.html\">developer guide</a> work without it.</p></noscript>\n{main_html}\n{}\n<aside id=\"preview-panel\" class=\"preview-panel\" aria-label=\"Program preview\" hidden><div class=\"preview-bar\"><span>Preview, sandboxed with no network access</span><button id=\"preview-close\" type=\"button\">Close</button></div><div id=\"preview-slot\" class=\"preview-slot\"></div></aside>{replay_script}\n<script src=\"{base}host.js\"></script>\n</body>\n</html>\n",
            self.header(base, current, "app"),
            self.footer(base),
        ))
    }

    /// Mount the WebAssembly-compiled site app with the shared WASM runtimes
    /// and the trusted-host compiler capability provider.
    fn app_host_script(&self, app: &AppBundle) -> Result<String, String> {
        let base = &self.options.base;
        let layout = AppRuntimeLayout::from_bundle(app)?;
        let binding = serde_json::to_string(crate::playground::BINDING).expect("json");
        let boot_block = if layout.is_per_actor {
            let wir_files_json = serde_json::to_string(&layout.wir_files).expect("json");
            let actor_wasm_files_json =
                serde_json::to_string(&layout.actor_wasm_files).expect("json");
            format!(
                r#"  const wirFiles = {wir_files_json};
  const actorWasmFiles = {actor_wasm_files_json};
  // Fetch modules, manifest, per-actor WIR slices, actor WASM runtime bytes,
  // and broker WASM runtime bytes in parallel so every pinned binary is
  // SHA-256-verified before compilation without sequential boot waterfalls.
  Promise.all([
    import('{base}app/dom-shell.mjs'),
    import('{base}host/provider.mjs'),
    fetchJson('{base}app/manifest.json'),
    Promise.all(wirFiles.map(function (file) {{
      return fetchBytes('{base}app/' + file).then(function (bytes) {{ return [file, bytes]; }});
    }})),
    Promise.all(actorWasmFiles.map(function (file) {{
      return fetchBytes('{base}runtime/' + file).then(function (bytes) {{ return [file, bytes]; }});
    }})),
    fetchBytes('{base}runtime/fetch_broker_wasm.wasm'),
  ])
    .then(function (loaded) {{
      const actorWir = {{}};
      loaded[3].forEach(function (entry) {{ actorWir[entry[0]] = entry[1]; }});
      const actorWasm = {{}};
      loaded[4].forEach(function (entry) {{ actorWasm[entry[0]] = entry[1]; }});
      return loaded[0].mount(root, {{
        manifest: loaded[2],
        assetBase: new URL('{base}app/', location.href).href,
        actorWir: actorWir,
        actorWasm: actorWasm,
        brokerWasm: loaded[5],
        navigation: true,
        capabilities: {{
          {binding}: {{ kind: 'js', create: loaded[1].compilerCapability }},
        }},
      }});
    }})"#
            )
        } else if let Some(shared_wir) = layout.wir_files.first() {
            let actor_wasm_file = layout
                .actor_wasm_files
                .first()
                .map(String::as_str)
                .unwrap_or("actor_wasm_runtime_core.wasm");
            format!(
                r#"  // Fetch modules, manifest, shared WIR bytecode, and verifiable WASM runtime bytes
  // in parallel so every pinned binary is SHA-256-verified before compilation.
  Promise.all([
    import('{base}app/dom-shell.mjs'),
    import('{base}host/provider.mjs'),
    fetchJson('{base}app/manifest.json'),
    fetchBytes('{base}app/{shared_wir}'),
    fetchBytes('{base}runtime/{actor_wasm_file}'),
    fetchBytes('{base}runtime/fetch_broker_wasm.wasm'),
  ])
    .then(function (loaded) {{
      return loaded[0].mount(root, {{
        manifest: loaded[2],
        assetBase: new URL('{base}app/', location.href).href,
        wir: loaded[3],
        actorWasm: loaded[4],
        brokerWasm: loaded[5],
        navigation: true,
        capabilities: {{
          {binding}: {{ kind: 'js', create: loaded[1].compilerCapability }},
        }},
      }});
    }})"#
            )
        } else {
            let actor_wasm_file = layout
                .actor_wasm_files
                .first()
                .map(String::as_str)
                .unwrap_or("actor_wasm_runtime_core.wasm");
            format!(
                r#"  // Fetch modules, manifest, and verifiable WASM runtime bytes in parallel.
  Promise.all([
    import('{base}app/dom-shell.mjs'),
    import('{base}host/provider.mjs'),
    fetchJson('{base}app/manifest.json'),
    fetchBytes('{base}runtime/{actor_wasm_file}'),
    fetchBytes('{base}runtime/fetch_broker_wasm.wasm'),
  ])
    .then(function (loaded) {{
      return loaded[0].mount(root, {{
        manifest: loaded[2],
        assetBase: new URL('{base}app/', location.href).href,
        actorWasm: loaded[3],
        brokerWasm: loaded[4],
        navigation: true,
        capabilities: {{
          {binding}: {{ kind: 'js', create: loaded[1].compilerCapability }},
        }},
      }});
    }})"#
            )
        };
        Ok(format!(
            r#"'use strict';
(function () {{
  const root = document.getElementById('app');
  // Dispose the mounted WASM runtime on pagehide; a bfcache restore reloads.
  window.addEventListener('pageshow', function (event) {{
    if (event.persisted) window.location.reload();
  }});
  const panel = document.getElementById('preview-panel');
  document.getElementById('preview-close').addEventListener('click', function () {{
    panel.hidden = true;
    document.getElementById('preview-slot').replaceChildren();
    document.body.classList.remove('preview-open');
  }});
  // The header is the static pages' own. When the app changes its route
  // without reloading, mark the header link whose app paths cover the new one.
  // The app also links to static pages (the guide, the Why page, the
  // diagnostic codes) through routes this page does not serve: when it moves
  // to one, load that page.
  const base = {base_json};
  const appPaths = {app_paths};
  const appLinks = Array.from(document.querySelectorAll('.site-nav a[data-app-paths]'));
  let markedPath = null;
  function served(relative) {{
    return appPaths.some(function (entry) {{
      return entry.endsWith('/') ? relative.indexOf(entry) === 0 : relative === entry;
    }});
  }}
  function markCurrent() {{
    const path = location.pathname;
    if (path === markedPath) return;
    markedPath = path;
    const relative = path.indexOf(base) === 0 ? path.slice(base.length) : path;
    if (!served(relative)) {{
      location.reload();
      return;
    }}
    appLinks.forEach(function (link) {{
      const on = link.dataset.appPaths.split(' ').some(function (entry) {{
        return entry.endsWith('/') ? relative.indexOf(entry) === 0 : relative === entry;
      }});
      link.classList.toggle('current', on);
      if (on) link.setAttribute('aria-current', 'true');
      else link.removeAttribute('aria-current');
    }});
  }}
  markCurrent();
  window.addEventListener('popstate', markCurrent);
  new MutationObserver(markCurrent).observe(root, {{ childList: true, subtree: true }});
  // Keep in-app header navigation (Home, Playground) client-side
  // so switching tabs reuses the live WASM runtime instead of reloading.
  const spaLinks = appLinks.concat(Array.from(document.querySelectorAll('.site-header a.brand')));
  spaLinks.forEach(function (link) {{
    link.addEventListener('click', function (event) {{
      if (event.defaultPrevented || event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
      const target = new URL(link.href, location.href);
      if (target.origin !== location.origin) return;
      const nextPath = target.pathname === base + 'index.html' ? base : target.pathname;
      const relative = nextPath.indexOf(base) === 0 ? nextPath.slice(base.length) : nextPath;
      if (!served(relative)) return;
      event.preventDefault();
      if (location.pathname + location.search !== nextPath + target.search) {{
        history.pushState(null, '', nextPath + target.search);
      }}
      markCurrent();
      window.dispatchEvent(new PopStateEvent('popstate'));
    }});
  }});
  let mounted = null;
  window.addEventListener('pagehide', function () {{
    if (mounted && typeof mounted.unmount === 'function') {{
      mounted.unmount();
      mounted = null;
    }}
  }});
  // Use `credentials: 'same-origin'` so fetches match `<link rel="preload" as="fetch" crossorigin="anonymous">`
  // cache keys and reuse preloaded WASM/WIR bytes without duplicate downloads.
  function fetchJson(url) {{
    return fetch(url, {{ credentials: 'same-origin' }}).then(function (r) {{
      if (!r.ok) throw new Error('failed to fetch ' + url + ': HTTP ' + r.status);
      return r.json();
    }});
  }}
  function fetchBytes(url) {{
    return fetch(url, {{ credentials: 'same-origin' }}).then(function (r) {{
      if (!r.ok) throw new Error('failed to fetch ' + url + ': HTTP ' + r.status);
      return r.arrayBuffer();
    }}).then(function (buf) {{ return new Uint8Array(buf); }});
  }}
{boot_block}
    .then(function (handle) {{
      mounted = handle;
      globalThis.__WODGET_SITE__ = handle;
      // If a static prerendered page was opened with a live query string
      // (for example `/playground?example=hello-world`), synchronize the
      // hydrated history_watch listener once hydration completes.
      if (root.dataset && root.dataset.wodgetSsr === 'true' && location.search) {{
        window.dispatchEvent(new PopStateEvent('popstate'));
      }}
    }})
    .catch(function (error) {{
      root.textContent = 'This page could not start: ' + error.message;
    }});
}})();
"#,
            base_json = serde_json::to_string(base).expect("json"),
            app_paths = serde_json::to_string(&APP_PATHS).expect("json"),
        ))
    }

    fn preview_page(&self) -> String {
        let base = &self.options.base;
        format!(
            "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\n<meta http-equiv=\"Content-Security-Policy\" content=\"{PREVIEW_CSP}\">\n<title>Preview</title>\n</head>\n<body>\n<script src=\"{base}host/preview.js\"></script>\n</body>\n</html>\n"
        )
    }

    fn not_found_page(&self) -> String {
        let base = &self.options.base;
        let body = format!(
            "<main id=\"main\" class=\"plain-page\" tabindex=\"-1\">\n<div class=\"prose\"><h1>Page not found</h1>\n<p>No page exists at this address. It may have moved when the guide was reorganized.</p>\n<p><a href=\"{base}docs/index.html\">Open the developer guide</a> or <a href=\"{base}index.html\">return to the home page</a>.</p></div>\n</main>"
        );
        self.page(Page {
            output: "404.html",
            root: Some(base),
            title: "Page not found",
            description: "This page does not exist.",
            section: Section::Other,
            class: "page-plain",
            body,
        })
    }
}

struct Page<'a> {
    output: &'a str,
    /// An explicit prefix for site-root links; relative by default.
    root: Option<&'a str>,
    title: &'a str,
    description: &'a str,
    section: Section,
    class: &'a str,
    body: String,
}

fn join_words(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [init @ .., last] => format!("{} and {last}", init.join(", ")),
    }
}

fn language_of(path: &str) -> &'static str {
    match path.rsplit_once('.').map(|(_, ext)| ext) {
        Some("wodget" | "ifc") => "wodget",
        Some("json") => "json",
        Some("rs") => "rust",
        Some("js" | "mjs") => "js",
        _ => "text",
    }
}

fn kind_of(path: &str) -> &'static str {
    match path.rsplit_once('.').map(|(_, ext)| ext) {
        Some("wodget" | "ifc") => "Wodget source",
        Some("json") => "JSON",
        Some("rs") => "Rust",
        Some("js" | "mjs") => "JavaScript",
        Some("md") => "Markdown",
        Some("txt") => "Text",
        _ => "File",
    }
}

fn root_of(output: &str) -> String {
    "../".repeat(output.matches('/').count())
}

/// Whether `snippet` appears in `source` as consecutive lines, allowing one
/// consistent extra indentation (excerpts are usually dedented).
fn excerpt_of(source: &str, snippet: &str) -> bool {
    let indent = |line: &str| line.len() - line.trim_start().len();
    let wanted: Vec<&str> = snippet.trim_end().lines().collect();
    let lines: Vec<&str> = source.lines().collect();
    let Some(first) = wanted.first().filter(|line| !line.trim().is_empty()) else {
        return false;
    };
    'start: for start in 0..lines.len() {
        let candidate = lines[start];
        if candidate.trim() != first.trim() || indent(candidate) < indent(first) {
            continue;
        }
        let offset = indent(candidate) - indent(first);
        for (index, want) in wanted.iter().enumerate() {
            let Some(line) = lines.get(start + index) else {
                continue 'start;
            };
            let same = if want.trim().is_empty() {
                line.trim().is_empty()
            } else {
                indent(line) == indent(want) + offset && line.trim() == want.trim()
            };
            if !same {
                continue 'start;
            }
        }
        return true;
    }
    false
}

/// A relative URL from one site file to another.
fn relative(from: &str, to: &str) -> String {
    let from_dir: Vec<&str> = repo::parent(from)
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    let to_parts: Vec<&str> = to.split('/').collect();
    let to_dir = &to_parts[..to_parts.len() - 1];
    let common = from_dir
        .iter()
        .zip(to_dir)
        .take_while(|(a, b)| a == b)
        .count();
    let mut out = "../".repeat(from_dir.len() - common);
    out.push_str(&to_parts[common..].join("/"));
    encode_path(&out)
}

/// Percent-encode a path for use in an `href`.
fn encode_path(path: &str) -> String {
    let mut out = String::new();
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn decode_path(path: &str) -> String {
    let bytes = path.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(hex) = path.get(i + 1..i + 3)
            && let Ok(value) = u8::from_str_radix(hex, 16)
        {
            out.push(value);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn json_string(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn manifest(options: &Options, files: &BTreeMap<String, Vec<u8>>) -> String {
    let list: Vec<String> = files
        .keys()
        .map(|k| format!("    {}", json_string(k)))
        .collect();
    let demos: Vec<String> = DEMOS
        .iter()
        .map(|d| format!("    {}", json_string(&format!("play/{}/", d.name))))
        .chain(
            GALLERY_DEMOS
                .iter()
                .map(|d| format!("    {}", json_string(&format!("play/{}/", d.name)))),
        )
        .collect();
    format!(
        "{{\n  \"generator\": \"wodget-site\",\n  \"version\": {},\n  \"base\": {},\n  \"repository\": {},\n  \"revision\": {},\n  \"demos\": [\n{}\n  ],\n  \"files\": [\n{}\n  ]\n}}\n",
        json_string(VERSION),
        json_string(&options.base),
        options
            .repository
            .as_deref()
            .map_or_else(|| "null".to_owned(), json_string),
        json_string(&options.revision),
        demos.join(",\n"),
        list.join(",\n")
    )
}

/// Values of one attribute across the tags of generated HTML. Text content is
/// always escaped, so a raw `<` begins a tag and code such as `href="x"`
/// inside a highlighted listing is never mistaken for markup.
fn attribute_values(html: &str, name: &str) -> Vec<String> {
    let needle = format!(" {name}=\"");
    let mut values = Vec::new();
    let mut rest = html;
    while let Some(open) = rest.find('<') {
        rest = &rest[open + 1..];
        let end = rest.find('>').unwrap_or(rest.len());
        let mut tag = &rest[..end];
        while let Some(start) = tag.find(&needle) {
            tag = &tag[start + needle.len()..];
            let close = tag.find('"').unwrap_or(tag.len());
            values.push(tag[..close].replace("&amp;", "&"));
            tag = &tag[close..];
        }
        rest = &rest[end..];
    }
    values
}

fn attribute_urls(html: &str) -> Vec<String> {
    let mut urls = attribute_values(html, "href");
    urls.extend(attribute_values(html, "src"));
    urls
}

/// Element ids of a page, and any id that appears more than once.
fn element_ids(html: &str) -> (BTreeSet<String>, Vec<String>) {
    let mut ids = BTreeSet::new();
    let mut duplicates = Vec::new();
    for id in attribute_values(html, "id") {
        if !ids.insert(id.clone()) {
            duplicates.push(id);
        }
    }
    (ids, duplicates)
}

/// Check every same-site link and fragment in the generated HTML.
fn check_links(files: &BTreeMap<String, Vec<u8>>, base: &str) -> Result<(), String> {
    // The driver writes these after assembly with the compiler's own output.
    let mut demo_prefixes: Vec<String> =
        DEMOS.iter().map(|d| format!("play/{}/", d.name)).collect();
    for demo in GALLERY_DEMOS {
        demo_prefixes.push(format!("play/{}/", demo.name));
    }
    demo_prefixes.push("play/components/".into());
    demo_prefixes.push("play/flow/".into());
    let mut ids: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    let mut problems = Vec::new();
    for (path, bytes) in files {
        if path.ends_with(".html") {
            let (set, duplicates) = element_ids(&String::from_utf8_lossy(bytes));
            for id in duplicates {
                problems.push(format!("{path}: element id `{id}` is used more than once"));
            }
            ids.insert(path, set);
        }
    }
    for (page, bytes) in files {
        if !page.ends_with(".html") {
            continue;
        }
        let html = String::from_utf8_lossy(bytes);
        for url in attribute_urls(&html) {
            if url.starts_with("https://")
                || url.starts_with("http://")
                || url.starts_with("mailto:")
            {
                continue;
            }
            if url.is_empty() {
                problems.push(format!("{page}: empty link"));
                continue;
            }
            let (path, fragment) = match url.split_once('#') {
                Some((path, fragment)) => (path, Some(fragment)),
                None => (url.as_str(), None),
            };
            // A query (the playground's `?example=KEY`) is read by the page
            // at that path, which must exist.
            let path = path.split_once('?').map_or(path, |(path, _)| path);
            let target = if path.is_empty() {
                page.clone()
            } else if let Some(absolute) = path.strip_prefix(base) {
                if absolute.is_empty() {
                    "index.html".to_owned()
                } else {
                    decode_path(absolute)
                }
            } else if path.starts_with('/') {
                problems.push(format!("{page}: `{url}` is outside the site base {base}"));
                continue;
            } else {
                match repo::normalize(repo::parent(page), &decode_path(path)) {
                    Ok(target) => target,
                    Err(_) => {
                        problems.push(format!("{page}: `{url}` leaves the site"));
                        continue;
                    }
                }
            };
            if demo_prefixes.iter().any(|p| target.starts_with(p.as_str())) {
                continue;
            }
            // App routes are extensionless (`/playground`) and directory routes
            // omit their index (`/docs`); hosts serve them from the matching
            // `.html` or `/index.html` file, as the preview server does.
            let target = if !files.contains_key(&target)
                && !repo::file_name(&target).contains('.')
                && files.contains_key(&format!("{target}.html"))
            {
                format!("{target}.html")
            } else if !files.contains_key(&target)
                && !repo::file_name(&target).contains('.')
                && files.contains_key(&format!("{target}/index.html"))
            {
                format!("{target}/index.html")
            } else {
                target
            };
            if !files.contains_key(&target) {
                problems.push(format!("{page}: `{url}` points to missing {target}"));
                continue;
            }
            if let Some(fragment) = fragment
                && !ids
                    .get(target.as_str())
                    .is_some_and(|set| set.contains(fragment))
            {
                problems.push(format!("{page}: `{url}` names a missing fragment"));
            }
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(format!("broken site links:\n  {}", problems.join("\n  ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn excerpts_match_consecutive_lines_at_one_indentation() {
        let source = "module {\n  component A {\n    action go() {\n      set x = 1;\n    }\n\n    view {}\n  }\n}\n";
        assert!(excerpt_of(source, "action go() {\n  set x = 1;\n}"));
        assert!(excerpt_of(source, "    action go() {\n      set x = 1;"));
        assert!(excerpt_of(source, "}\n\nview {}"));
        assert!(!excerpt_of(source, "action go() {\nset x = 1;"));
        assert!(!excerpt_of(source, "action go() {\n  set x = 2;\n}"));
        assert!(!excerpt_of(source, ""));
        assert!(excerpt_of(source, source));
    }

    #[test]
    fn relative_urls_between_site_files() {
        assert_eq!(relative("docs/setup.html", "docs/index.html"), "index.html");
        assert_eq!(
            relative("docs/setup.html", "examples/hello-world/app.wodget.html"),
            "../examples/hello-world/app.wodget.html"
        );
        assert_eq!(
            relative("examples/a/b/c.html", "examples/a/index.html"),
            "../index.html"
        );
        assert_eq!(relative("index.html", "docs/index.html"), "docs/index.html");
        assert_eq!(
            relative("examples/x y.html", "examples/x y.html"),
            "x%20y.html"
        );
    }

    #[test]
    fn navigation_line_is_removed_only_when_it_is_only_links() {
        let source = "# Title\n\n[Setup](setup.md) · Next: [Tour](tour.md)\n\nBody.\n";
        assert_eq!(strip_navigation_line(source), "# Title\n\n\nBody.\n");
        let prose = "# Title\n\nRead [setup](setup.md) first.\n";
        assert_eq!(strip_navigation_line(prose), prose);
    }

    #[test]
    fn link_check_finds_missing_files_and_fragments() {
        let mut files = BTreeMap::new();
        files.insert(
            "index.html".to_owned(),
            b"<a href=\"docs/a.html#x\">a</a><a href=\"/site/docs/a.html\">b</a><a href=\"play/hello-world/index.html\">c</a>".to_vec(),
        );
        files.insert("docs/a.html".to_owned(), b"<h2 id=\"x\">X</h2>".to_vec());
        assert!(check_links(&files, "/site/").is_ok());
        files.insert(
            "docs/b.html".to_owned(),
            b"<a href=\"a.html#y\">a</a><a href=\"missing.html\">m</a><a href=\"../../up.html\">u</a>".to_vec(),
        );
        let error = check_links(&files, "/site/").unwrap_err();
        assert!(error.contains("missing fragment"), "{error}");
        assert!(error.contains("missing docs/missing.html"), "{error}");
        assert!(error.contains("leaves the site"), "{error}");
    }

    #[test]
    fn link_check_ignores_escaped_code_and_finds_duplicate_ids() {
        let mut files = BTreeMap::new();
        files.insert(
            "a.html".to_owned(),
            b"<pre><code>&lt;link href=\"./app.css\" id=\"x\"&gt;</code></pre><p id=\"y\">y</p>"
                .to_vec(),
        );
        assert!(check_links(&files, "/").is_ok());
        files.insert(
            "b.html".to_owned(),
            b"<h2 id=\"z\">a</h2><p id=\"z\">b</p>".to_vec(),
        );
        assert!(
            check_links(&files, "/")
                .unwrap_err()
                .contains("`z` is used more than once")
        );
    }

    #[test]
    fn options_are_validated() {
        let ok = Options {
            repository: Some("https://github.com/example/wodget".into()),
            revision: "main".into(),
            base: "/".into(),
        };
        assert!(validate_options(&ok).is_ok());
        for (repository, base) in [
            (Some("http://insecure.example"), "/"),
            (Some("https://example.com/repo/"), "/"),
            (None, "docs/"),
            (None, "/a/../b/"),
        ] {
            let options = Options {
                repository: repository.map(str::to_owned),
                revision: "main".into(),
                base: base.into(),
            };
            assert!(validate_options(&options).is_err(), "{repository:?} {base}");
        }
    }

    #[test]
    fn manifest_is_valid_json_shape() {
        let options = Options {
            repository: None,
            revision: "main".into(),
            base: "/".into(),
        };
        let mut files = BTreeMap::new();
        files.insert("a \"b\".html".to_owned(), Vec::new());
        let text = manifest(&options, &files);
        assert!(text.contains("\"repository\": null"));
        assert!(text.contains("\"a \\\"b\\\".html\""));
    }

    #[test]
    fn portable_wir_paths_accept_only_canonical_root_wir_files() {
        for (raw, expected) in [
            ("./app.wir", "app.wir"),
            ("app.wir", "app.wir"),
            ("./actor-0.wir", "actor-0.wir"),
            ("actor-12.wir", "actor-12.wir"),
        ] {
            assert_eq!(portable_wir_path(raw).unwrap(), expected);
        }
        for bad in [
            "",
            "../app.wir",
            "/actor-0.wir",
            "sub/actor-0.wir",
            "actor-00.wir",
            "actor-01.wir",
            "actor--1.wir",
            "evil.wir",
            "actor-0.wasm",
        ] {
            assert!(portable_wir_path(bad).is_err(), "should reject `{bad}`");
        }
    }

    #[test]
    fn app_runtime_layout_resolves_mixed_per_actor_and_rejects_app_wir() {
        let mixed_manifest = serde_json::json!({
            "actor_isolation": "per_actor",
            "actor_count": 2,
            "runtime_profile": "full",
            "runtime": {
                "actor_wasm": "./actor_wasm_runtime.wasm",
                "broker_wasm": "./fetch_broker_wasm.wasm",
                "actor_modules": [
                    {
                        "actor_idx": 0,
                        "actor_name": "a",
                        "wasm": "./actor_wasm_runtime_core.wasm",
                        "sha256": "a6309517d47167bf62b89677048f057cab5cd12e2c822fa9f2df8688261cce4c",
                        "needs_wir": true,
                        "wir": "./actor-0.wir"
                    },
                    {
                        "actor_idx": 1,
                        "actor_name": "b",
                        "wasm": "./actor_wasm_runtime.wasm",
                        "sha256": "0610857cc6ab2eea4cc0bcca077980fe27a995f8304771ba885f5a41b395e4e0",
                        "needs_wir": true,
                        "wir": "./actor-1.wir"
                    }
                ]
            }
        });
        let bundle = AppBundle {
            files: BTreeMap::from([(
                "manifest.json".to_owned(),
                mixed_manifest.to_string().into_bytes(),
            )]),
            runtime_profile: "full".into(),
            prerendered: BTreeMap::new(),
        };
        let layout = AppRuntimeLayout::from_bundle(&bundle).unwrap();
        assert!(layout.is_per_actor);
        assert_eq!(layout.wir_files, vec!["actor-0.wir", "actor-1.wir"]);
        assert_eq!(
            layout.actor_wasm_files,
            vec!["actor_wasm_runtime_core.wasm", "actor_wasm_runtime.wasm"]
        );

        let invalid = serde_json::json!({
            "actor_isolation": "per_actor",
            "actor_count": 1,
            "runtime": {
                "wir": "./app.wir",
                "actor_modules": [
                    {
                        "actor_idx": 0,
                        "actor_name": "a",
                        "wasm": "./actor_wasm_runtime_core.wasm",
                        "sha256": "a6309517d47167bf62b89677048f057cab5cd12e2c822fa9f2df8688261cce4c",
                        "needs_wir": true,
                        "wir": "./actor-0.wir"
                    }
                ]
            }
        });
        let bad_bundle = AppBundle {
            files: BTreeMap::from([("manifest.json".to_owned(), invalid.to_string().into_bytes())]),
            runtime_profile: "core".into(),
            prerendered: BTreeMap::new(),
        };
        assert!(AppRuntimeLayout::from_bundle(&bad_bundle).is_err());
    }

    #[test]
    fn host_script_passes_verifiable_runtime_bytes_across_modes_and_subpath_bases() {
        let repo = Repo::new(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .expect("site/ has a parent"),
        );
        let catalog = Catalog::read(&repo).unwrap();
        let make_builder = |base: &str| Options {
            repository: None,
            revision: "main".into(),
            base: base.into(),
        };

        let cases = [
            (
                "per_actor",
                serde_json::json!({
                    "actor_isolation": "per_actor",
                    "actor_count": 1,
                    "runtime_profile": "core",
                    "runtime": {
                        "actor_wasm": "./actor_wasm_runtime_core.wasm",
                        "broker_wasm": "./fetch_broker_wasm.wasm",
                        "actor_modules": [{
                            "actor_idx": 0,
                            "actor_name": "site",
                            "wasm": "./actor_wasm_runtime_core.wasm",
                            "sha256": "a6309517d47167bf62b89677048f057cab5cd12e2c822fa9f2df8688261cce4c",
                            "needs_wir": true,
                            "wir": "./actor-0.wir"
                        }]
                    }
                }),
            ),
            (
                "shared",
                serde_json::json!({
                    "actor_isolation": "shared",
                    "actor_count": 1,
                    "runtime_profile": "core",
                    "runtime": {
                        "actor_wasm": "./actor_wasm_runtime_core.wasm",
                        "broker_wasm": "./fetch_broker_wasm.wasm",
                        "wir": "./app.wir"
                    }
                }),
            ),
            (
                "not_applicable",
                serde_json::json!({
                    "actor_isolation": "not_applicable",
                    "actor_count": 0,
                    "runtime_profile": "core",
                    "runtime": {
                        "actor_wasm": "./actor_wasm_runtime_core.wasm",
                        "broker_wasm": "./fetch_broker_wasm.wasm"
                    }
                }),
            ),
        ];

        for base in ["/", "/wodget/"] {
            let opts = make_builder(base);
            let builder = Builder {
                repo: &repo,
                options: &opts,
                catalog: &catalog,
                routes: BTreeMap::new(),
                queue: Vec::new(),
                backlinks: BTreeMap::new(),
                anchors: BTreeMap::new(),
                unlinked: BTreeSet::new(),
            };
            for (label, manifest_json) in &cases {
                let bundle = AppBundle {
                    files: BTreeMap::from([(
                        "manifest.json".to_owned(),
                        manifest_json.to_string().into_bytes(),
                    )]),
                    runtime_profile: "core".into(),
                    prerendered: BTreeMap::new(),
                };
                let script = builder.app_host_script(&bundle).unwrap();
                assert!(
                    !script.contains("compileWasmUrl"),
                    "{label} ({base}) host.js must never precompile opaque WebAssembly.Module"
                );
                assert!(
                    !script.contains("WebAssembly.compile"),
                    "{label} ({base}) host.js must pass verifiable Uint8Array bytes, not WebAssembly.Module"
                );
                assert!(
                    script.contains(&format!(
                        "fetchBytes('{base}runtime/fetch_broker_wasm.wasm')"
                    )),
                    "{label} ({base}) host.js must fetch verifiable broker bytes preserving base path"
                );
                assert!(
                    script.contains(&format!("new URL('{base}app/', location.href).href")),
                    "{label} ({base}) host.js must preserve non-root assetBase"
                );
            }
        }
    }
}
