//! Modular, feature-gated ES module DOM shell (`dom-shell.mjs`) emitter for
//! Wodget's first-class WebAssembly target.
//!
//! Computes exact [`DomShellFeatures`] from a checked Wodget program and its
//! derived broker configuration so each compiled application ships ONLY the
//! adapter chunks it actually uses (keeping the core patcher + broker bridge
//! tiny and crisp), while [`emit_all`] / [`emit`] remain available whenever the
//! full adapter surface is requested.
//!
//! Contains ZERO `app.js`, ZERO `ses.js`, ZERO `eval`/`Function`/`innerHTML`.

#[cfg(all(test, feature = "minify-js"))]
mod audit;
mod canvas;
mod canvas_board;
mod caps;
mod core;
mod documents;
mod drag;
mod events;
mod force_graph;
mod history;
#[doc(hidden)]
pub mod host;
mod hydrate;
mod legacy;
mod lifecycle;
mod loader;
#[cfg(feature = "minify-js")]
mod precomputed;
mod registration;
mod services;
mod staged;
mod staged_hydration;
mod stream_swap;
mod tile_map;
mod timers;

pub(crate) use stream_swap::staged_swap;
pub use stream_swap::{
    emit_stream_swap_mjs, emit_stream_swap_mjs_unminified, emit_stream_swap_mjs_with_options,
};

use crate::{
    backends::{wasm::manifest::DerivedBroker, web::navigation},
    check::Checked,
    ir,
};
use serde::{Deserialize, Serialize};
#[cfg(feature = "minify-js")]
use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
};

/// Exact adapter feature set required by a compiled Wodget WASM application.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DomShellFeatures {
    pub has_drag: bool,
    pub has_canvas: bool,
    #[serde(default)]
    pub has_canvas_board: bool,
    #[serde(default)]
    pub has_force_graph: bool,
    #[serde(default)]
    pub has_tile_map: bool,
    #[serde(default, alias = "has_documents")]
    pub has_document_editor: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub has_document_preview: bool,
    pub has_history: bool,
    pub has_timers_shortcuts: bool,
    pub has_clipboard_print: bool,
    pub has_preferences_session: bool,
    pub has_wasm_caps: bool,
    pub has_js_caps: bool,
    #[serde(default)]
    pub has_hydration: bool,
    #[serde(default)]
    pub has_per_actor_isolation: bool,
}

impl DomShellFeatures {
    /// Returns a feature set with every optional adapter enabled.
    pub const fn all() -> Self {
        Self {
            has_drag: true,
            has_canvas: true,
            has_canvas_board: true,
            has_force_graph: true,
            has_tile_map: true,
            has_document_editor: true,
            has_document_preview: true,
            has_history: true,
            has_timers_shortcuts: true,
            has_clipboard_print: true,
            has_preferences_session: true,
            has_wasm_caps: true,
            has_js_caps: true,
            has_hydration: true,
            has_per_actor_isolation: true,
        }
    }

    /// Compact deterministic bitmask across all 15 feature flags.
    pub const fn bitmask(self) -> u16 {
        (if self.has_drag { 1 << 0 } else { 0 })
            | (if self.has_canvas { 1 << 1 } else { 0 })
            | (if self.has_force_graph { 1 << 2 } else { 0 })
            | (if self.has_tile_map { 1 << 3 } else { 0 })
            | (if self.has_document_editor { 1 << 4 } else { 0 })
            | (if self.has_history { 1 << 5 } else { 0 })
            | (if self.has_timers_shortcuts { 1 << 6 } else { 0 })
            | (if self.has_clipboard_print { 1 << 7 } else { 0 })
            | (if self.has_preferences_session {
                1 << 8
            } else {
                0
            })
            | (if self.has_wasm_caps { 1 << 9 } else { 0 })
            | (if self.has_js_caps { 1 << 10 } else { 0 })
            | (if self.has_hydration { 1 << 11 } else { 0 })
            | (if self.has_per_actor_isolation {
                1 << 12
            } else {
                0
            })
            | (if self.has_canvas_board { 1 << 13 } else { 0 })
            | (if self.has_document_preview {
                1 << 14
            } else {
                0
            })
    }

    /// Reconstructs [`DomShellFeatures`] from a 15-bit mask produced by [`Self::bitmask`].
    pub const fn from_bitmask(mask: u16) -> Self {
        Self {
            has_drag: (mask & (1 << 0)) != 0,
            has_canvas: (mask & (1 << 1)) != 0,
            has_canvas_board: (mask & (1 << 13)) != 0,
            has_force_graph: (mask & (1 << 2)) != 0,
            has_tile_map: (mask & (1 << 3)) != 0,
            has_document_editor: (mask & (1 << 4)) != 0,
            has_document_preview: (mask & (1 << 14)) != 0,
            has_history: (mask & (1 << 5)) != 0,
            has_timers_shortcuts: (mask & (1 << 6)) != 0,
            has_clipboard_print: (mask & (1 << 7)) != 0,
            has_preferences_session: (mask & (1 << 8)) != 0,
            has_wasm_caps: (mask & (1 << 9)) != 0,
            has_js_caps: (mask & (1 << 10)) != 0,
            has_hydration: (mask & (1 << 11)) != 0,
            has_per_actor_isolation: (mask & (1 << 12)) != 0,
        }
    }

    /// Returns `"core"` because one single unified `actor_wasm_runtime.wasm`
    /// serves all actors (built-in `doc_engine` is retired).
    pub const fn runtime_profile(self) -> &'static str {
        "core"
    }

    /// Clears the six lazy-loaded rich host-view and drag adapter feature flags
    /// so immediate `dom-shell.mjs` stays byte-identical (0 extra bytes) whether or not an
    /// application declares rich adapters in `manifest.dom_shell_features`.
    pub const fn without_lazy_adapters(mut self) -> Self {
        self.has_drag = false;
        self.has_canvas = false;
        self.has_canvas_board = false;
        self.has_force_graph = false;
        self.has_tile_map = false;
        self.has_document_editor = false;
        self
    }

    #[cfg(all(feature = "wasm-validate", feature = "minify-js"))]
    /// WHST needs only two loader shapes. All rich adapter combinations
    /// share a cache entry. A shell without adapters excludes the loader.
    fn staged_cache_key(self) -> u16 {
        let core = self.without_lazy_adapters();
        core.bitmask() | u16::from(core != self)
    }

    /// Computes the exact minimal [`DomShellFeatures`] required by `checked`
    /// and its derived broker configuration.
    pub fn from_checked(checked: &Checked<'_>, derived: &DerivedBroker) -> Self {
        let mut features = Self::default();

        for host_op in derived.host_ops.values() {
            match host_op.adapter.as_str() {
                "document_editor" => features.has_document_editor = true,
                "document_preview" => features.has_document_preview = true,
                "canvas_points" => features.has_canvas = true,
                "canvas_board" => features.has_canvas_board = true,
                "force_graph" => features.has_force_graph = true,
                "tile_map" => features.has_tile_map = true,
                "history_watch" | "history_push" | "history_replace" | "navigation_guard" => {
                    features.has_history = true;
                }
                "timer_once" | "timer_countdown" | "relative_clock" | "shortcut" | "visibility" => {
                    features.has_timers_shortcuts = true;
                }
                "clipboard_write" | "print_page" | "external_open" => {
                    features.has_clipboard_print = true;
                }
                "preference_read" | "preference_write" | "session_info" | "session_end" => {
                    features.has_preferences_session = true;
                }
                _ => {}
            }
        }

        if !navigation::plans(checked).is_empty() {
            features.has_history = true;
        }

        for actor in &checked.ir.actors {
            if !actor.interactions.is_empty() {
                features.has_drag = true;
            }
            scan_nodes(&actor.view, &mut features);
            for surface in &actor.surfaces {
                scan_nodes(&surface.view, &mut features);
            }
        }

        for cap in derived
            .capabilities
            .declared
            .iter()
            .chain(&derived.capabilities.approved)
        {
            match cap.trust.as_str() {
                "confined_wasm" => features.has_wasm_caps = true,
                "trusted_host" => features.has_js_caps = true,
                "direct_broker" => {
                    // Direct brokered routes support both runtime-injected WASM
                    // and JS capabilities as well as default direct fetch.
                    features.has_wasm_caps = true;
                    features.has_js_caps = true;
                }
                _ => {}
            }
        }

        features
    }
}

fn scan_nodes(nodes: &[ir::Node], features: &mut DomShellFeatures) {
    for node in nodes {
        match node {
            ir::Node::Element {
                attributes,
                dynamic,
                children,
                ..
            } => {
                for key in attributes.keys().chain(dynamic.keys()) {
                    if key.starts_with("drag:") || key.starts_with("data-drag-") {
                        features.has_drag = true;
                    } else if key == "data-route-op"
                        || key == "data-route-arg"
                        || key.starts_with("route:")
                    {
                        features.has_history = true;
                    } else if key == "data-external-op" || key.starts_with("external:") {
                        features.has_clipboard_print = true;
                    }
                }
                scan_nodes(children, features);
            }
            ir::Node::If { yes, no, .. } => {
                scan_nodes(yes, features);
                scan_nodes(no, features);
            }
            ir::Node::Each { children, .. }
            | ir::Node::Fragment { children, .. }
            | ir::Node::Scope { children, .. } => {
                scan_nodes(children, features);
            }
            ir::Node::Slot { fallback, .. } => {
                scan_nodes(fallback, features);
            }
            ir::Node::Text { .. } | ir::Node::Host { .. } => {}
        }
    }
}

/// Whether Oxc JavaScript minification support was compiled into this binary
/// via the `minify-js` Cargo feature.
pub const JS_MINIFICATION_AVAILABLE: bool = cfg!(feature = "minify-js");

/// Minifies emitted JavaScript (`dom-shell.mjs` or `stream-swap.mjs`) using
/// Oxc's spec-compliant parser, compressor, mangler, and minified codegen.
///
/// When the `minify-js` crate feature is disabled (for example in the browser
/// `wodget-wasm` compiler), returns `source` unchanged.
#[cfg(feature = "minify-js")]
pub(crate) fn minify_js(source: &str, is_module: bool) -> String {
    minify_source(source, is_module, false)
}

#[cfg(feature = "minify-js")]
fn minifier_options(staged: bool) -> oxc_minifier::MinifierOptions {
    let mut options = oxc_minifier::MinifierOptions::default();
    // Only the module exports are public. Preserve immediate cache identities.
    if let Some(mangle) = &mut options.mangle {
        mangle.top_level = staged;
    }
    options
}

#[cfg(feature = "minify-js")]
fn minify_source(source: &str, is_module: bool, staged: bool) -> String {
    use oxc_allocator::Allocator;
    use oxc_codegen::{Codegen, CodegenOptions};
    use oxc_minifier::Minifier;
    use oxc_parser::Parser;
    use oxc_span::SourceType;

    let allocator = Allocator::default();
    let source_type = if is_module {
        SourceType::mjs()
    } else {
        SourceType::default().with_script(true)
    };
    let parsed = Parser::new(&allocator, source, source_type).parse();
    debug_assert!(
        parsed.errors.is_empty(),
        "emitted JS failed Oxc parse before minification: {:?}",
        parsed.errors
    );
    if !parsed.errors.is_empty() {
        return source.to_owned();
    }
    let mut program = parsed.program;
    let ret = Minifier::new(minifier_options(staged)).build(&allocator, &mut program);
    Codegen::new()
        .with_options(CodegenOptions::minify())
        .with_scoping(ret.scoping)
        .build(&program)
        .code
}

/// Emits the deterministic ES module source for `dom-shell.mjs` containing
/// ONLY the adapter chunks enabled in `features`, minified by default when
/// the `minify-js` crate feature is active.
pub fn emit_for(features: DomShellFeatures) -> String {
    emit_for_with_options(features, true)
}

/// Standalone lazy-loaded ES adapter module emitted into a compiled WASM bundle
/// alongside `dom-shell.mjs` when declared by `manifest.dom_shell_features`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmittedAdapterModule {
    /// Closed adapter key recorded in `manifest.runtime.adapters` (e.g. `"tile_map"`, `"drag"`).
    pub key: &'static str,
    /// Corresponding boolean field name in `manifest.dom_shell_features`.
    pub feature: &'static str,
    /// Portable bundle-relative path (e.g. `"adapters/tile-map.mjs"`).
    pub path: &'static str,
    /// Deterministic ES module JavaScript source (minified when `minify` is enabled).
    pub source: String,
}

struct LazyAdapterSpec {
    key: &'static str,
    feature: &'static str,
    path: &'static str,
    raw_source: &'static str,
    staged_source: &'static str,
    enabled: fn(DomShellFeatures) -> bool,
}

const LAZY_ADAPTER_SPECS: &[LazyAdapterSpec] = &[
    LazyAdapterSpec {
        key: "document_editor",
        feature: "has_document_editor",
        path: "adapters/documents.mjs",
        raw_source: documents::ADAPTER_MODULE_JS,
        staged_source: documents::STAGED_ADAPTER_MODULE_JS,
        enabled: |f| f.has_document_editor,
    },
    LazyAdapterSpec {
        key: "canvas_points",
        feature: "has_canvas",
        path: "adapters/canvas.mjs",
        raw_source: canvas::ADAPTER_MODULE_JS,
        staged_source: canvas::STAGED_ADAPTER_MODULE_JS,
        enabled: |f| f.has_canvas,
    },
    LazyAdapterSpec {
        key: "canvas_board",
        feature: "has_canvas_board",
        path: "adapters/canvas-board.mjs",
        raw_source: canvas_board::ADAPTER_MODULE_JS,
        staged_source: canvas_board::STAGED_ADAPTER_MODULE_JS,
        enabled: |f| f.has_canvas_board,
    },
    LazyAdapterSpec {
        key: "force_graph",
        feature: "has_force_graph",
        path: "adapters/force-graph.mjs",
        raw_source: force_graph::ADAPTER_MODULE_JS,
        staged_source: force_graph::STAGED_ADAPTER_MODULE_JS,
        enabled: |f| f.has_force_graph,
    },
    LazyAdapterSpec {
        key: "tile_map",
        feature: "has_tile_map",
        path: "adapters/tile-map.mjs",
        raw_source: tile_map::ADAPTER_MODULE_JS,
        staged_source: tile_map::STAGED_ADAPTER_MODULE_JS,
        enabled: |f| f.has_tile_map,
    },
    LazyAdapterSpec {
        key: "drag",
        feature: "has_drag",
        path: "adapters/drag.mjs",
        raw_source: drag::ADAPTER_MODULE_JS,
        staged_source: drag::STAGED_ADAPTER_MODULE_JS,
        enabled: |f| f.has_drag,
    },
];

/// Emits one standalone lazy adapter ES module by closed adapter key.
pub fn emit_adapter_module_by_key(key: &str, minify: bool) -> Option<String> {
    let spec = LAZY_ADAPTER_SPECS.iter().find(|s| s.key == key)?;
    #[cfg(feature = "minify-js")]
    if minify {
        static CACHE: OnceLock<Mutex<HashMap<&'static str, String>>> = OnceLock::new();
        let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        if let Ok(guard) = cache.lock()
            && let Some(cached) = guard.get(spec.key)
        {
            return Some(cached.clone());
        }
        let minified = minify_js(spec.raw_source, true);
        if let Ok(mut guard) = cache.lock() {
            guard.insert(spec.key, minified.clone());
        }
        return Some(minified);
    }
    #[cfg(not(feature = "minify-js"))]
    let _ = minify;
    Some(spec.raw_source.to_owned())
}

/// Emits standalone lazy ES adapter modules for ONLY the rich host-view / drag
/// features declared in `features`. Returns an empty vector when none are used.
pub fn emit_adapter_modules(features: DomShellFeatures, minify: bool) -> Vec<EmittedAdapterModule> {
    adapter_modules(features, minify, false)
}

pub(super) fn adapter_modules(
    features: DomShellFeatures,
    minify: bool,
    staged: bool,
) -> Vec<EmittedAdapterModule> {
    let mut out = Vec::new();
    for spec in LAZY_ADAPTER_SPECS {
        if (spec.enabled)(features) {
            let source = if staged {
                #[cfg(feature = "minify-js")]
                if minify {
                    minify_js(spec.staged_source, true)
                } else {
                    spec.staged_source.to_owned()
                }
                #[cfg(not(feature = "minify-js"))]
                spec.staged_source.to_owned()
            } else {
                emit_adapter_module_by_key(spec.key, minify).expect("known adapter")
            };
            out.push(EmittedAdapterModule {
                key: spec.key,
                feature: spec.feature,
                path: spec.path,
                source,
            });
        }
    }
    out
}

/// Emits the deterministic ES module source for `dom-shell.mjs` containing
/// ONLY the adapter chunks enabled in `features`, optionally minified.
pub fn emit_for_with_options(features: DomShellFeatures, minify: bool) -> String {
    let core_features = features.without_lazy_adapters();
    #[cfg(feature = "minify-js")]
    if minify {
        static CACHE: OnceLock<Mutex<HashMap<DomShellFeatures, String>>> = OnceLock::new();
        let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        if let Ok(guard) = cache.lock()
            && let Some(cached) = guard.get(&core_features)
        {
            return cached.clone();
        }
        let raw = emit_for_unminified(core_features);
        let mask = core_features.bitmask();
        if let Some(entry) = precomputed::PRECOMPUTED_SHELL_VARIANTS
            .iter()
            .find(|v| v.bitmask == mask)
            && crate::artifacts::digest(raw.as_bytes()) == entry.raw_sha256
        {
            let hit = entry.minified.to_owned();
            if let Ok(mut guard) = cache.lock() {
                guard.insert(core_features, hit.clone());
            }
            return hit;
        }
        let minified = minify_js(&raw, true);
        if let Ok(mut guard) = cache.lock() {
            guard.insert(core_features, minified.clone());
        }
        return minified;
    }
    #[cfg(not(feature = "minify-js"))]
    let _ = minify;
    emit_for_unminified(core_features)
}

/// Emits the readable, unminified ES module source for `dom-shell.mjs`
/// containing ONLY the adapter chunks enabled in `features`.
///
/// Default isolated per-actor builds (`has_per_actor_isolation == true`) emit
/// exclusively through [`emit_isolated_for_unminified`]; explicit
/// `--no-per-actor-isolation` and 0-actor `not_applicable` builds route to the
/// isolated legacy emitter in [`legacy::emit_legacy_for_unminified`].
pub fn emit_for_unminified(features: DomShellFeatures) -> String {
    let features = features.without_lazy_adapters();
    if !features.has_per_actor_isolation {
        return legacy::emit_legacy_for_unminified(features);
    }
    emit_isolated_for_unminified(features)
}

pub(super) fn push_network_effect_dispatch(out: &mut String, features: DomShellFeatures) {
    let direct = match (features.has_wasm_caps, features.has_js_caps) {
        (false, false) => {
            out.push_str(include_str!("dom_shell/assets/dispatch/deny.mjs"));
            return;
        }
        (true, false) => include_str!("dom_shell/assets/dispatch/direct_wasm.mjs"),
        (false, true) => include_str!("dom_shell/assets/dispatch/direct_js.mjs"),
        (true, true) => concat!(
            include_str!("dom_shell/assets/dispatch/direct_wasm.mjs"),
            include_str!("dom_shell/assets/dispatch/then_js.mjs")
        ),
    };
    use std::fmt::Write;
    write!(
        out,
        include_str!("dom_shell/assets/dispatch/network.mjs"),
        wasm = if features.has_wasm_caps {
            include_str!("dom_shell/assets/dispatch/wasm.mjs")
        } else {
            include_str!("dom_shell/assets/dispatch/deny_wasm.mjs")
        },
        js = if features.has_js_caps {
            include_str!("dom_shell/assets/dispatch/js.mjs")
        } else {
            include_str!("dom_shell/assets/dispatch/deny_js.mjs")
        },
        direct = direct,
        settle = if features.has_hydration {
            include_str!("dom_shell/assets/dispatch/settle.mjs")
        } else {
            ""
        },
    )
    .unwrap();
}

/// Emits the audited default isolated per-actor ES module kernel (`dom-shell.mjs`)
/// with ZERO legacy shared-VM branches.
fn emit_isolated_for_unminified(features: DomShellFeatures) -> String {
    emit_isolated_variant(features, false)
}

/// Experimental in-process CSR emitter for the candidate ABI. Select the
/// protocol before constructing a bundle. No fallback on failed activation.
#[doc(hidden)]
pub fn emit_staged_csr(features: DomShellFeatures) -> Option<String> {
    if !features.has_per_actor_isolation || features.has_hydration {
        return None;
    }
    Some(emit_isolated_variant(features, true))
}

#[cfg(feature = "wasm-validate")]
#[derive(Clone)]
pub(super) struct StagedShell {
    pub source: String,
    pub sha256: String,
}

#[cfg(feature = "wasm-validate")]
impl StagedShell {
    fn new(source: String) -> Self {
        Self {
            sha256: crate::artifacts::digest(source.as_bytes()),
            source,
        }
    }
}

/// Keep WHST variants out of the shipped immediate artifact cache. Cache
/// only normalized, isolated masks and never hold a lock across minification.
#[cfg(feature = "wasm-validate")]
pub(super) fn staged_shell(features: DomShellFeatures, minify: bool) -> StagedShell {
    assert!(features.has_per_actor_isolation);
    #[cfg(feature = "minify-js")]
    if minify {
        let key = features.staged_cache_key();
        static CACHE: OnceLock<Mutex<HashMap<u16, StagedShell>>> = OnceLock::new();
        let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        if let Ok(guard) = cache.lock()
            && let Some(hit) = guard.get(&key)
        {
            return hit.clone();
        }
        let js = StagedShell::new(minify_source(
            &emit_isolated_variant(features, true),
            true,
            true,
        ));
        if let Ok(mut guard) = cache.lock() {
            guard.insert(key, js.clone());
        }
        return js;
    }
    #[cfg(not(feature = "minify-js"))]
    let _ = minify;
    StagedShell::new(emit_isolated_variant(features, true))
}

/// Optional functions used by shared browser code must resolve inside
/// the module even when a feature is absent. Otherwise a same-named page
/// global can change the branch taken by a typeof check.
fn bind_absent_host_features(out: &mut String, features: DomShellFeatures) {
    out.push_str(include_str!("dom_shell/assets/absent/relay.mjs"));
    if !features.has_hydration {
        out.push_str(include_str!("dom_shell/assets/absent/hydration.mjs"));
        out.push_str(include_str!("dom_shell/assets/absent/bind.mjs"));
    }
    if !features.has_history {
        out.push_str(include_str!("dom_shell/assets/absent/history.mjs"));
    }
    if !features.has_clipboard_print {
        out.push_str(include_str!("dom_shell/assets/absent/external.mjs"));
    }
    if !features.has_wasm_caps {
        out.push_str(include_str!("dom_shell/assets/absent/wasm.mjs"));
    }
    if !features.has_js_caps {
        out.push_str(include_str!("dom_shell/assets/absent/js.mjs"));
    }
    if !features.has_wasm_caps && !features.has_js_caps {
        out.push_str(include_str!("dom_shell/assets/absent/routes.mjs"));
        out.push_str(include_str!("dom_shell/assets/absent/transport.mjs"));
    }
}

fn emit_isolated_variant(features: DomShellFeatures, staged: bool) -> String {
    debug_assert!(features.has_per_actor_isolation);
    let mut out = String::with_capacity(32 * 1024);

    // 1. Top-level helpers
    let lazy = !staged || features != features.without_lazy_adapters();
    let has_network_caps = features.has_wasm_caps || features.has_js_caps;
    let network = !staged || has_network_caps;
    out.push_str(core::runtime_helpers(network, staged));
    if !staged {
        out.push_str(core::UNPINNED_WASM);
    }
    out.push_str(if staged {
        core::staged_validation()
    } else {
        core::MODULE_VALIDATION
    });
    if lazy {
        out.push_str(core::LAZY_GLOBALS);
    }
    out.push_str(&events::writers());
    out.push_str(core::TOP_LEVEL_PER_ACTOR_HELPERS);
    if !staged {
        out.push_str(core::SHARED_PROGRAM_CALL);
    }
    out.push_str(if staged {
        core::STAGED_SLICE_VALIDATION
    } else {
        core::SLICE_VALIDATION
    });
    if staged {
        out.push_str(&host::codec());
        if features.has_hydration {
            out.push_str(host::HYDRATION);
        }
        if has_network_caps {
            out.push_str(host::NETWORK);
        }
        out.push_str(include_str!("dom_shell/assets/loader/staged_abi.mjs"));
        bind_absent_host_features(&mut out, features);
    } else {
        out.push_str(include_str!("dom_shell/assets/loader/immediate_abi.mjs"));
    }
    if staged {
        out.push_str(core::NAMED_SLOTS);
    }
    if features.has_hydration {
        out.push_str(if staged {
            stream_swap::STAGED_JOURNAL
        } else {
            stream_swap::SHARED_PREHYDRATE_JOURNAL_JS
        });
        out.push_str(if staged {
            hydrate::STAGED_HYDRATE
        } else {
            hydrate::TOP_LEVEL_HYDRATE
        });
    }
    if features.has_clipboard_print {
        if !staged {
            out.push_str(services::TOP_LEVEL_EXTERNAL_URL);
        }
        out.push_str(services::TOP_LEVEL_SERVICE_REPLIES);
    }
    // Always emit sha256Hex because manifest.runtime.actor_modules verification
    // runs unconditionally in mount() regardless of capability adapter features.
    out.push_str(caps::TOP_LEVEL_SHA256);
    if features.has_wasm_caps {
        out.push_str(caps::TOP_LEVEL_WASM_CAPS);
    }
    if features.has_js_caps {
        out.push_str(if staged {
            caps::STAGED_JS_DATA
        } else {
            caps::TOP_LEVEL_JS_CAPS
        });
    }

    let module = out;
    let mut setup = String::new();
    if staged && features.has_hydration {
        setup.push_str(include_str!(
            "dom_shell/assets/staged_hydration/install.mjs"
        ));
    }
    setup.push_str(if staged {
        loader::STAGED_CONFIG
    } else {
        loader::CONFIG
    });
    if !lazy {
        setup.push_str(core::NO_LAZY_CONFIG);
    }
    setup.push_str(if staged {
        loader::STAGED_ISOLATION
    } else {
        loader::IMMEDIATE_ISOLATION
    });
    if !staged {
        setup.push_str(loader::IMMEDIATE_VALIDATE_ISOLATION);
    }
    setup.push_str(loader::OVERRIDES);
    if !staged {
        setup.push_str(loader::IMMEDIATE_PLAN);
    }
    setup.push_str(loader::STATE);
    setup.push_str(if staged {
        loader::PINNED
    } else {
        loader::IMMEDIATE_LOAD
    });
    setup.push_str(loader::INSTANTIATE);
    setup.push_str(if staged {
        loader::VALIDATE_PINNED
    } else {
        loader::IMMEDIATE_VALIDATE
    });
    setup.push_str(core::MOUNT_OPEN_STATS_PER_ACTOR_FIELDS);
    setup.push_str(if staged {
        core::STAGED_STATS_SETUP
    } else {
        core::MOUNT_OPEN_STATS_SUFFIX
    });
    let mut out = String::new();
    if staged {
        out.push_str(staged::SESSION);
    } else {
        out.push_str(core::IMMEDIATE_DOM);
        out.push_str(core::IMMEDIATE_ACTOR_STATE);
    }
    out.push_str(if staged {
        staged::RELAYS
    } else {
        core::IMMEDIATE_RELAY_STATE
    });
    out.push_str(core::MOUNT_PER_ACTOR_STATE_AND_HELPERS);
    out.push_str(if staged {
        staged::EFFECTS
    } else {
        core::IMMEDIATE_EFFECTS
    });
    out.push_str(if staged {
        core::STAGED_RETIRE
    } else {
        core::MOUNT_RETIRE
    });
    if !staged {
        out.push_str(core::IMMEDIATE_FRAME_CALLS);
    }
    out.push_str(if network {
        core::MOUNT_BROKER_NETWORK
    } else {
        core::LOCAL_ONLY
    });
    let client_only = staged && !features.has_hydration;
    out.push_str(if client_only {
        core::CSR_BROKER_HELPERS
    } else if staged {
        core::STAGED_BROKER_HELPERS
    } else {
        core::MOUNT_BROKER_HELPERS
    });
    out.push_str(if network && staged {
        registration::TABLES
    } else if network {
        registration::NETWORK
    } else {
        registration::LOCAL
    });
    out.push_str(if staged && network {
        registration::NETWORK_HOST
    } else if staged {
        registration::STAGED
    } else {
        registration::COMMON
    });
    out.push_str(core::MOUNT_BROKER_INIT_RELAYS);
    if features.has_hydration || !staged {
        out.push_str(if staged {
            events::STAGED_HYDRATION_EVENTS
        } else {
            events::HYDRATION_EVENTS
        });
    }
    out.push_str(if client_only {
        core::CSR_LISTENERS
    } else {
        core::MOUNT_LISTENERS
    });
    if !staged {
        out.push_str(core::IMMEDIATE_DELIVERY);
    }
    out.push_str(core::MOUNT_JSON_EVENTS);

    // 3. Optional feature helpers inside mount()
    if features.has_history {
        out.push_str(if staged {
            history::STAGED_HISTORY
        } else {
            history::MOUNT_HISTORY_HELPERS
        });
        if !staged {
            out.push_str(history::MOUNT_HISTORY_PER_ACTOR_HELPERS);
        }
    } else if features.has_clipboard_print {
        out.push_str(history::ALLOW_NAV_STUB);
    }

    out.push_str(if staged {
        core::STAGED_DOM_HELPERS
    } else {
        core::MOUNT_DOM_HELPERS
    });

    if features.has_clipboard_print {
        out.push_str(if staged {
            services::STAGED_ACTIVATION
        } else {
            services::MOUNT_CLIPBOARD_PRINT_HELPERS
        });
    }

    // 4. Host views (`OP_SYNC_HOST` — rich views load lazily from manifest.runtime.adapters)
    out.push_str(if lazy {
        if staged {
            core::staged_lazy()
        } else {
            core::MOUNT_LAZY
        }
    } else {
        core::NO_LAZY
    });
    out.push_str(core::MOUNT_HOST_VIEW_OPEN);
    if features.has_document_preview {
        out.push_str(&crate::web::document_preview::emit(false));
    }
    if features.has_timers_shortcuts {
        out.push_str(if staged {
            timers::STAGED_TIMED
        } else {
            timers::HOST_VIEW_TIMERS_SHORTCUTS
        });
    }
    if features.has_history {
        out.push_str(history::HOST_VIEW_NAVIGATION_GUARD);
    }

    // 5. Event encoder & frame patcher
    out.push_str(if staged {
        events::STAGED_CAPTURE
    } else {
        events::CAPTURE
    });
    out.push_str(core::MOUNT_POPOVERS);
    if staged {
        out.push_str(staged::APPLY);
    } else {
        out.push_str(core::MOUNT_DISPATCH_AND_RELAYS_PER_ACTOR);
        out.push_str(core::MOUNT_APPLY_FRAME_OPEN_HEAD);
        if features.has_hydration {
            out.push_str(core::MOUNT_APPLY_FRAME_HYDRATE_MISMATCH);
        }
        out.push_str(core::MOUNT_APPLY_FRAME_OPEN);
        if features.has_clipboard_print {
            out.push_str(include_str!("dom_shell/assets/attributes/set_external.mjs"));
        }
        out.push_str(core::MOUNT_APPLY_SET_ATTR_ELSE);
        if features.has_hydration {
            // Only attach data-wodget-cid while bounded CSR fallback recovery (or per-actor
            // hydration fallback mount before replayEdits) is active.
            out.push_str(include_str!("dom_shell/assets/attributes/set_hydrated.mjs"));
        } else {
            out.push_str(include_str!("dom_shell/assets/attributes/set.mjs"));
        }
        out.push_str(include_str!("dom_shell/assets/attributes/drag.mjs"));
        if features.has_history {
            out.push_str(include_str!("dom_shell/assets/attributes/route.mjs"));
        }
        if features.has_clipboard_print {
            out.push_str(include_str!("dom_shell/assets/attributes/external.mjs"));
        }
        out.push_str(core::MOUNT_APPLY_REMOVE_ATTR_PREFIX);
        if features.has_clipboard_print {
            out.push_str(include_str!("dom_shell/assets/attributes/remove_href.mjs"));
        }
        out.push_str(core::MOUNT_APPLY_BEFORE_BIND_OPS);
        if features.has_hydration {
            out.push_str(hydrate::APPLY_BIND_OPS);
        }
        out.push_str(core::MOUNT_APPLY_AFTER_BIND_OPS_PREFIX);
        out.push_str(core::MOUNT_APPLY_EFFECTS_PER_ACTOR);
        out.push_str(core::MOUNT_APPLY_TELEMETRY_AND_DISPATCH);
        if features.has_hydration {
            out.push_str(include_str!(
                "dom_shell/assets/hydrate/advance_recovery.mjs"
            ));
        }
        out.push_str(core::MOUNT_APPLY_RETURN_AND_WIRE);
    }
    if network {
        out.push_str(core::MOUNT_WIRE);
    }

    // 6. Capabilities & direct brokered fetch
    if has_network_caps {
        if staged {
            out.push_str(staged::NETWORK);
        }
        out.push_str(include_str!("dom_shell/assets/caps/bindings.mjs"));
        if !staged {
            out.push_str(caps::IMMEDIATE_STREAM);
        }
        out.push_str(caps::MOUNT_NETWORK_UTILS);
        if !staged {
            out.push_str(caps::IMMEDIATE_EVALUATOR);
        }
        out.push_str(caps::MOUNT_DIRECT_BROKER_FETCH);
        if !staged {
            out.push_str(caps::IMMEDIATE_FAILURE);
            out.push_str(caps::IMMEDIATE_RESPONSE);
            out.push_str(caps::MOUNT_STREAM_START);
            out.push_str(caps::IMMEDIATE_CONFIRM);
        }
        out.push_str(caps::MOUNT_RESPONSE_FORMATS);
        if staged {
            out.push_str(&caps::staged_http());
            out.push_str(caps::STAGED_RESPONSE);
        } else {
            out.push_str(caps::IMMEDIATE_HTTP);
            out.push_str(caps::IMMEDIATE_COMPLETE);
            out.push_str(caps::MOUNT_RESPONSE);
        }
    }
    if features.has_wasm_caps {
        out.push_str(if staged {
            caps::STAGED_WASM_CAPS
        } else {
            caps::MOUNT_WASM_CAPS
        });
    }
    if features.has_js_caps {
        out.push_str(if staged {
            caps::STAGED_JS_CAPS
        } else {
            caps::MOUNT_JS_CAPS
        });
    }

    // 7. Built-in host operations
    {
        out.push_str(core::MOUNT_HOST_OP_OPEN);
        if features.has_history {
            out.push_str(history::HOST_OP_HISTORY);
        }
        if features.has_preferences_session {
            out.push_str(if staged {
                services::STAGED_PREFERENCES
            } else {
                services::HOST_OP_PREFERENCES_SESSION
            });
        }
        if features.has_clipboard_print {
            out.push_str(services::HOST_OP_CLIPBOARD_PRINT);
        }
    }

    if !staged {
        // 8. Effect dispatcher
        out.push_str(core::MOUNT_RUN_EFFECT_OPEN);
        if features.has_history {
            out.push_str(include_str!("dom_shell/assets/history/remove_watcher.mjs"));
        }
        out.push_str(core::MOUNT_RUN_EFFECT_MID);
        out.push_str(core::MOUNT_RUN_EFFECT_RELAY_DISPATCH);
        out.push_str(core::MOUNT_RUN_EFFECT_HOST_OP);
        push_network_effect_dispatch(&mut out, features);
        out.push_str(core::MOUNT_RUN_EFFECT_CLOSE);
    }

    let handlers = out;
    let mut boot = String::new();
    // 9. Broker security probes, initial mount, and unmount
    boot.push_str(core::AMBIENT_PROBE);
    if network {
        boot.push_str(core::MOUNT_PROBES);
    }
    if features.has_wasm_caps {
        if features.has_hydration {
            boot.push_str(include_str!("dom_shell/assets/caps/preload_hydrated.mjs"));
        } else {
            boot.push_str(include_str!("dom_shell/assets/caps/preload.mjs"));
        }
    }
    boot.push_str(if staged {
        loader::BIND_PINNED
    } else {
        core::IMMEDIATE_BIND
    });
    boot.push_str(if staged {
        core::STAGED_BOOT
    } else {
        core::MOUNT_BOOT_HELPERS_PER_ACTOR
    });
    if features.has_hydration {
        boot.push_str(if staged {
            hydrate::STAGED_OPEN
        } else {
            hydrate::MOUNT_HYDRATE_OPEN
        });
        boot.push_str(if staged {
            staged_hydration::DOM
        } else {
            hydrate::IMMEDIATE_ADOPT
        });
        boot.push_str(if staged {
            hydrate::STAGED_REPLAY
        } else {
            hydrate::MOUNT_REPLAY
        });
        boot.push_str(if staged {
            hydrate::STAGED_RECOVERY
        } else {
            hydrate::RECOVERY
        });
        if staged {
            boot.push_str(staged_hydration::RECOVERY);
            boot.push_str(staged_hydration::FLOW);
        } else {
            boot.push_str(hydrate::IMMEDIATE_REPLAY);
            boot.push_str(hydrate::MOUNT_HYDRATE_PER_ACTOR);
        }
        boot.push_str(hydrate::FALLBACK);
        boot.push_str(hydrate::MOUNT_HYDRATE_TAIL);
    } else {
        boot.push_str(include_str!("dom_shell/assets/lifecycle/fresh.mjs"));
    }
    lifecycle::mount(
        module,
        features,
        &setup,
        &handlers,
        &boot,
        &lifecycle::isolated_cleanup(staged),
        if staged {
            lifecycle::STAGED_STATS
        } else {
            lifecycle::ISOLATED_STATS
        },
    )
}

/// Emits the full ES module source for `dom-shell.mjs` with every adapter enabled.
pub fn emit_all() -> String {
    emit_for(DomShellFeatures::all())
}

/// Emits the readable, unminified ES module source for `dom-shell.mjs` with every adapter enabled.
pub fn emit_all_unminified() -> String {
    emit_for_unminified(DomShellFeatures::all())
}

/// Backwards-compatible alias for [`emit_all`].
pub fn emit() -> String {
    emit_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "minify-js")]
    #[test]
    #[ignore = "write reproducible local measurements to target/6c-audit"]
    fn export_shell_audit() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/6c-audit");
        std::fs::create_dir_all(&dir).unwrap();
        audit::union();
        for mask in [0, 0x800, 0x1000, 0x1800, 0x17e0, 0x1fe0] {
            let features = DomShellFeatures::from_bitmask(mask);
            for staged in [false, true] {
                if staged && !features.has_per_actor_isolation {
                    continue;
                }
                let label = if staged { "candidate" } else { "reference" };
                let raw = if staged {
                    emit_isolated_variant(features, true)
                } else {
                    emit_for_unminified(features)
                };
                let min = minify_source(&raw, true, staged);
                assert!(!min.is_empty() && min.len() < raw.len());
                let name = format!("{label}-{mask:04x}");
                let (lines, generated) = audit::count(&raw);
                if staged {
                    audit::review_functions(mask, &raw);
                }
                if mask == 0x1000 && staged {
                    audit::attribution(&raw, &min);
                }
                println!(
                    "{name} raw={} min={} nonblank={lines} generated={} sha256={}",
                    raw.len(),
                    min.len(),
                    generated,
                    crate::artifacts::digest(min.as_bytes())
                );
                std::fs::write(dir.join(format!("{name}.mjs")), min).unwrap();
                std::fs::write(dir.join(format!("{name}.raw")), raw).unwrap();
            }
        }
    }

    #[test]
    fn compiler_adapters_require_explicit_broker_replay_classification() {
        use crate::providers::host::HostAdapter;
        use wodget_dom_vocab::host::{HostReplay, host_replay};
        for adapter in HostAdapter::ALL {
            let expected = match adapter {
                HostAdapter::HistoryWatch => HostReplay::History,
                HostAdapter::SessionInfo => HostReplay::Session,
                _ => HostReplay::Never,
            };
            assert_eq!(host_replay(adapter.name()), Some(expected), "{adapter:?}");
        }
        assert_eq!(host_replay("unknown"), None);
    }

    // Verify each individual selectable section, so a branch cannot be
    // opened in one feature and accidentally closed inside another.
    #[cfg(feature = "minify-js")]
    #[test]
    fn staged_sections_are_independently_parseable() {
        let staged_cleanup = lifecycle::isolated_cleanup(true);
        let immediate_cleanup = lifecycle::isolated_cleanup(false);
        let staged_cleanup = staged_cleanup.as_str();
        let immediate_cleanup = immediate_cleanup.as_str();
        let staged_http = caps::staged_http();
        let staged_http = staged_http.as_str();
        macro_rules! check {
            ($($source:path),+ $(,)?) => {
                for (name,js) in [$( (stringify!($source),$source) ),+] {
                    let allocator=oxc_allocator::Allocator::default();
                    let parsed=oxc_parser::Parser::new(&allocator,js,oxc_span::SourceType::mjs()).parse();
                    assert!(parsed.errors.is_empty(),"{name}: {:?}",parsed.errors);
                }
            };
        }
        let full_core = core::top_level_core(true);
        let local_core = core::top_level_core(false);
        check!(
            loader::CONFIG,
            loader::STAGED_CONFIG,
            hydrate::STAGED_HYDRATE,
            core::STAGED_BROKER_HELPERS,
            core::CSR_BROKER_HELPERS,
            core::CSR_LISTENERS,
            host::HYDRATION,
            host::NETWORK,
            registration::STAGED,
            full_core,
            local_core,
            core::TOP_LEVEL_PER_ACTOR_HELPERS,
            stream_swap::STAGED_JOURNAL,
            hydrate::TOP_LEVEL_HYDRATE,
            services::TOP_LEVEL_EXTERNAL_URL,
            services::TOP_LEVEL_SERVICE_REPLIES,
            caps::TOP_LEVEL_SHA256,
            caps::TOP_LEVEL_WASM_CAPS,
            caps::STAGED_JS_DATA,
            caps::TOP_LEVEL_JS_CAPS,
            loader::STAGED_ISOLATION,
            loader::IMMEDIATE_ISOLATION,
            loader::IMMEDIATE_VALIDATE_ISOLATION,
            loader::OVERRIDES,
            loader::IMMEDIATE_PLAN,
            loader::STATE,
            loader::PINNED,
            loader::IMMEDIATE_LOAD,
            loader::INSTANTIATE,
            loader::VALIDATE_PINNED,
            loader::IMMEDIATE_VALIDATE,
            loader::BIND_PINNED,
            core::UNPINNED_WASM,
            core::MODULE_VALIDATION,
            core::SHARED_PROGRAM_CALL,
            core::SLICE_VALIDATION,
            core::STAGED_SLICE_VALIDATION,
            core::IMMEDIATE_BIND,
            core::MOUNT_OPEN_STATS_PER_ACTOR_FIELDS,
            core::MOUNT_OPEN_STATS_SUFFIX,
            core::STAGED_STATS_SETUP,
            staged::SESSION,
            staged::RELAYS,
            core::MOUNT_PER_ACTOR_STATE_AND_HELPERS,
            staged::EFFECTS,
            core::MOUNT_RETIRE,
            core::STAGED_RETIRE,
            core::MOUNT_BROKER_NETWORK,
            core::LOCAL_ONLY,
            core::AMBIENT_PROBE,
            core::MOUNT_BROKER_HELPERS,
            registration::TABLES,
            registration::NETWORK_HOST,
            registration::NETWORK,
            registration::LOCAL,
            registration::COMMON,
            core::MOUNT_BROKER_INIT_RELAYS,
            events::HYDRATION_EVENTS,
            core::MOUNT_LISTENERS,
            core::MOUNT_JSON_EVENTS,
            history::MOUNT_HISTORY_HELPERS,
            history::ALLOW_NAV_STUB,
            core::MOUNT_DOM_HELPERS,
            core::STAGED_DOM_HELPERS,
            core::NAMED_SLOTS,
            services::MOUNT_CLIPBOARD_PRINT_HELPERS,
            core::LAZY_GLOBALS,
            core::MOUNT_LAZY,
            core::NO_LAZY_CONFIG,
            core::NO_LAZY,
            core::MOUNT_HOST_VIEW_OPEN,
            timers::HOST_VIEW_TIMERS_SHORTCUTS,
            history::HOST_VIEW_NAVIGATION_GUARD,
            events::STAGED_CAPTURE,
            events::CAPTURE,
            core::MOUNT_POPOVERS,
            staged::APPLY,
            core::MOUNT_WIRE,
            staged::NETWORK,
            caps::MOUNT_NETWORK_UTILS,
            caps::MOUNT_DIRECT_BROKER_FETCH,
            caps::IMMEDIATE_FAILURE,
            caps::MOUNT_STREAM_START,
            caps::MOUNT_RESPONSE_FORMATS,
            caps::IMMEDIATE_HTTP,
            staged_http,
            caps::MOUNT_RESPONSE,
            caps::STAGED_RESPONSE,
            caps::MOUNT_WASM_CAPS,
            caps::STAGED_WASM_CAPS,
            caps::MOUNT_JS_CAPS,
            caps::STAGED_JS_CAPS,
            core::MOUNT_HOST_OP_OPEN,
            history::HOST_OP_HISTORY,
            services::HOST_OP_PREFERENCES_SESSION,
            services::HOST_OP_CLIPBOARD_PRINT,
            core::MOUNT_PROBES,
            core::STAGED_BOOT,
            core::MOUNT_BOOT_HELPERS_PER_ACTOR,
            hydrate::MOUNT_HYDRATE_OPEN,
            hydrate::STAGED_OPEN,
            staged_hydration::DOM,
            hydrate::MOUNT_REPLAY,
            hydrate::STAGED_REPLAY,
            hydrate::RECOVERY,
            hydrate::STAGED_RECOVERY,
            staged_hydration::RECOVERY,
            staged_hydration::FLOW,
            hydrate::FALLBACK,
            hydrate::MOUNT_HYDRATE_TAIL,
            staged_cleanup,
            immediate_cleanup,
            lifecycle::STAGED_STATS,
            lifecycle::ISOLATED_STATS
        );
    }

    #[cfg(all(feature = "wasm-validate", feature = "minify-js"))]
    #[test]
    fn staged_cache_is_independent_of_immediate_and_lazy_variants() {
        for mask in precomputed::PRECOMPUTED_SHELL_VARIANTS
            .iter()
            .map(|v| v.bitmask)
            .filter(|mask| mask & 0x1000 != 0)
            .chain([0x10a0, 0x1ba0])
        {
            let features = DomShellFeatures::from_bitmask(mask);
            let source = emit_isolated_variant(features, true);
            let expected = minify_source(&source, true, true);
            assert!(expected.len() < source.len());
            let raw = staged_shell(features, false);
            let min = staged_shell(features, true);
            assert_eq!(raw.sha256, crate::artifacts::digest(source.as_bytes()));
            assert_eq!(min.sha256, crate::artifacts::digest(expected.as_bytes()));
            let network = features.has_wasm_caps || features.has_js_caps;
            for methods in [
                include_str!("dom_shell/assets/core/request_writers.mjs"),
                include_str!("dom_shell/assets/core/response_readers.mjs"),
            ] {
                assert_eq!(source.contains(methods), network, "mask {mask:04x}");
            }
            assert_eq!(source.contains(registration::TABLES), network);
            assert_eq!(source.contains(registration::LOCAL), !network);
            assert_eq!(
                source.contains(include_str!("dom_shell/assets/core/local_observation.mjs")),
                !network
            );
            assert_eq!(
                source.contains(include_str!("dom_shell/assets/staged/request_budget.mjs")),
                network
            );
            assert!(raw.source == source);
            assert!(min.source == expected);
            let plain = features.without_lazy_adapters();
            let drag = DomShellFeatures {
                has_drag: true,
                ..plain
            };
            let canvas = DomShellFeatures {
                has_canvas: true,
                ..plain
            };
            let loader = staged_shell(drag, true);
            assert!(loader.source == staged_shell(canvas, true).source);
            assert!(loader.source != staged_shell(plain, true).source);
            assert!(
                !staged_shell(plain, false)
                    .source
                    .contains("function loadSriModuleScript(")
            );
            assert!(
                staged_shell(canvas, false)
                    .source
                    .contains("function loadSriModuleScript(")
            );
            assert!(emit_for(features) != expected);
        }
    }

    #[test]
    fn staged_csr_is_opt_in_and_uses_only_projected_commands() {
        let isolated = DomShellFeatures {
            has_per_actor_isolation: true,
            ..Default::default()
        };
        let src = emit_staged_csr(isolated).unwrap();
        for mask in 0..1 << 15 {
            if mask & 0x1800 != 0x1000 {
                assert!(emit_staged_csr(DomShellFeatures::from_bitmask(mask)).is_none());
            }
        }
        for old in [
            "usesSharedWir",
            "loadWasmModule(",
            "actor_load_program_for_actor",
            "actor_set_isolated_actor",
            "explicitPerActor",
            "nodeParent",
            "nodeChildren",
            "actorNodeChildrenMap",
            "new BR(bytes)",
            "broker_validate_wfrm(",
            "localToShellEffect",
            "allocShellEffectId",
            "shellEffectMeta",
            "drainRelayQueue(",
            "relayTxBuckets",
            "storeRelaySeqOffset",
            "pendingNonRelayById",
        ] {
            assert!(
                !src.contains(old),
                "old isolated path leaked into staged CSR: {old}"
            );
        }
        for js in [&src, &minify_source(&src, true, true)] {
            let allocator = oxc_allocator::Allocator::default();
            let parsed =
                oxc_parser::Parser::new(&allocator, js, oxc_span::SourceType::mjs()).parse();
            assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
        }
    }

    #[test]
    fn validation_and_retirement_assets_parse_independently() {
        macro_rules! core_assets {
            ($($name:literal),+ $(,)?) => {
                [$(($name, include_str!(concat!("dom_shell/assets/core/", $name, ".mjs")))),+]
            };
        }
        for (name, js) in core_assets!(
            "module_validation",
            "immediate_exports",
            "staged_exports",
            "module_validation_end",
            "immediate_isolation_check",
            "staged_isolation_check",
            "validation_finish",
            "broker_retire",
            "mount_retire",
            "immediate_fault_reset",
            "retire_views",
        ) {
            let allocator = oxc_allocator::Allocator::default();
            let parsed =
                oxc_parser::Parser::new(&allocator, js, oxc_span::SourceType::mjs()).parse();
            assert!(parsed.errors.is_empty(), "{name}: {:?}", parsed.errors);
            assert!(!parsed.program.body.is_empty(), "{name}");
        }
        assert!(!core::staged_validation().contains("__BROKER_FUNCTIONS__"));
    }

    #[test]
    fn emitted_dom_shell_parses_cleanly_as_es_module_across_feature_combinations() {
        let cases = [
            DomShellFeatures::default(),
            DomShellFeatures::all(),
            DomShellFeatures {
                has_wasm_caps: true,
                ..DomShellFeatures::default()
            },
            DomShellFeatures {
                has_js_caps: true,
                ..DomShellFeatures::default()
            },
            DomShellFeatures {
                has_tile_map: true,
                ..DomShellFeatures::default()
            },
            DomShellFeatures {
                has_clipboard_print: true,
                ..DomShellFeatures::default()
            },
            DomShellFeatures {
                has_tile_map: true,
                ..DomShellFeatures::default()
            },
            DomShellFeatures {
                has_clipboard_print: true,
                has_history: true,
                has_drag: true,
                ..DomShellFeatures::default()
            },
            DomShellFeatures {
                has_hydration: true,
                ..DomShellFeatures::default()
            },
            DomShellFeatures {
                has_hydration: true,
                has_history: true,
                has_wasm_caps: true,
                ..DomShellFeatures::default()
            },
        ];
        for features in cases {
            let src = emit_for_unminified(features);
            let min_src = emit_for(features);
            let allocator = oxc_allocator::Allocator::default();
            let parsed =
                oxc_parser::Parser::new(&allocator, &src, oxc_span::SourceType::mjs()).parse();
            assert!(
                parsed.errors.is_empty(),
                "unminified dom-shell.mjs failed ES module parse for {features:?}: {:?}",
                parsed.errors
            );
            let min_allocator = oxc_allocator::Allocator::default();
            let min_parsed =
                oxc_parser::Parser::new(&min_allocator, &min_src, oxc_span::SourceType::mjs())
                    .parse();
            assert!(
                min_parsed.errors.is_empty(),
                "minified dom-shell.mjs failed ES module parse for {features:?}: {:?}",
                min_parsed.errors
            );
            assert!(
                min_src.contains("export async function mount("),
                "minified dom-shell.mjs must preserve exported mount() signature for {features:?}"
            );
            #[cfg(feature = "minify-js")]
            {
                assert!(
                    min_src.len() < src.len(),
                    "minified dom-shell.mjs ({}) should be smaller than unminified ({}) for {features:?}",
                    min_src.len(),
                    src.len()
                );
                assert_eq!(
                    min_src,
                    emit_for(features),
                    "minified dom-shell.mjs must be deterministic"
                );
            }
            if features.has_hydration {
                assert!(
                    min_src.contains("HydrationMismatchError"),
                    "minified hydration dom-shell.mjs must preserve HydrationMismatchError"
                );
                assert!(src.contains("op === 14"), "missing OP_BIND_ROOT");
                assert!(src.contains("op === 15"), "missing OP_BIND_NODE");
                assert!(
                    src.contains("expectedChildren"),
                    "missing strict expectedChildren bind validation"
                );
                assert!(
                    src.contains("child.namespaceURI === SVG_NS"),
                    "missing SVG namespace bind check"
                );
                assert!(
                    src.contains("child.nodeValue !== tagOrText"),
                    "missing strict BIND_TEXT content verification"
                );
                assert!(
                    !src.contains("child._imgApplied = child.getAttribute('src')"),
                    "must not pre-populate _imgApplied with URL during BIND_NODE"
                );
                assert!(
                    src.contains("HydrationMismatchError"),
                    "missing HydrationMismatchError"
                );
                assert!(
                    src.contains("actor_hydrate_prepare"),
                    "missing actor_hydrate_prepare"
                );
                assert!(src.contains("actor_hydrate"), "missing actor_hydrate");
                let disp_idx = if features.has_per_actor_isolation {
                    src.find("dispatchEffects(batch, null)")
                        .expect("dispatchEffects(batch, null)")
                } else {
                    src.find("dispatchEffects(deferredEffects, null)")
                        .expect("dispatchEffects(deferredEffects)")
                };
                let restore_idx = if features.has_per_actor_isolation {
                    src.find("preHydrateJournal.replayEdits(rootEl, getAllListeners(), savedFocus)")
                        .expect("preHydrateJournal.replayEdits per-actor")
                } else {
                    src.find("preHydrateJournal.replayEdits(rootEl, listeners, savedFocus)")
                        .expect("preHydrateJournal.replayEdits")
                };
                assert!(
                    disp_idx < restore_idx,
                    "deferred/hydrate effects must be dispatched before replaying pre-hydration edits"
                );
                assert!(
                    src.contains("ensurePreHydrateJournal"),
                    "hydration dom-shell.mjs must include shared pre-hydration edit journal"
                );
                assert!(
                    src.contains("data-wodget-cid"),
                    "hydration dom-shell.mjs must key pre-hydration edits strictly by data-wodget-cid"
                );
            } else {
                assert!(
                    !src.contains("HydrationMismatchError"),
                    "CSR dom-shell.mjs must tree-shake hydration code"
                );
            }
            assert!(
                src.contains("actor_capabilities_flags"),
                "dom-shell.mjs must probe actor_capabilities_flags (Precaution P1)"
            );
            assert!(
                src.contains("WebAssembly.compileStreaming"),
                "dom-shell.mjs must use WebAssembly.compileStreaming with fallback"
            );
            assert!(
                src.contains("data-wodget-manifest"),
                "dom-shell.mjs must check inline manifest script"
            );
            assert!(
                src.contains("fetcher === snapshottedFetch && typeof document !== 'undefined'"),
                "loadConfig must skip inline manifest lookup when custom fetcher is supplied"
            );
            assert!(
                src.contains(
                    "querySelectorAll('script[type=\"application/json\"][data-wodget-manifest]')"
                ),
                "loadConfig must iterate all inline manifest scripts"
            );
        }
    }

    #[test]
    fn emitted_stream_swap_parses_cleanly_as_es_module_and_is_csp_safe() {
        let src = emit_stream_swap_mjs_unminified();
        let min_src = emit_stream_swap_mjs();
        for (label, code) in [("unminified", src.as_str()), ("minified", min_src.as_str())] {
            for source_type in [
                oxc_span::SourceType::default().with_script(true),
                oxc_span::SourceType::mjs(),
            ] {
                let allocator = oxc_allocator::Allocator::default();
                let parsed = oxc_parser::Parser::new(&allocator, code, source_type).parse();
                assert!(
                    parsed.errors.is_empty(),
                    "{label} stream-swap.mjs failed parse ({source_type:?}): {:?}",
                    parsed.errors
                );
            }
        }
        #[cfg(feature = "minify-js")]
        assert!(
            min_src.len() < src.len(),
            "minified stream-swap.mjs ({}) should be smaller than unminified ({})",
            min_src.len(),
            src.len()
        );
        assert!(min_src.contains("__WODGET_PREHYDRATE_JOURNAL__"));
        assert!(min_src.contains("__WODGET_FLUSH_SWAPS__"));
        assert!(min_src.contains("__WODGET_STOP_STREAM_SWAP__"));
        assert!(src.contains("function flushPendingSwaps("));
        assert!(src.contains("__WODGET_PREHYDRATE_JOURNAL__"));
        assert!(src.contains("__WODGET_FLUSH_SWAPS__"));
        assert!(src.contains("__WODGET_STOP_STREAM_SWAP__"));
        assert!(src.contains("data-wodget-swap"));
        assert!(src.contains("data-wodget-swap-end"));
        assert!(src.contains("data-wodget-prefix"));
        assert!(src.contains("data-wodget-dom-prefix"));
        assert!(src.contains("wodgetHydrated"));
        assert!(src.contains("removeEventListener('DOMContentLoaded'"));
        assert!(src.contains("data-wodget-slot"));
        assert!(src.contains("replaceChildren"));
        assert!(
            !src.contains("node.tagName === 'TEMPLATE'"),
            "MutationObserver must wait for closing meta[data-wodget-swap-end] sentinel, never raw <template> open tag"
        );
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
            let code_only: String = src
                .lines()
                .filter(|line| !line.trim_start().starts_with("//"))
                .collect::<Vec<_>>()
                .join("\n");
            assert!(
                !code_only.contains(forbidden),
                "stream-swap.mjs must not contain `{forbidden}`"
            );
        }
    }

    #[test]
    fn option_b_per_actor_isolation_shell_parses_and_enforces_relays_p9_and_isolated_recovery() {
        let matrix = [
            DomShellFeatures {
                has_per_actor_isolation: true,
                ..DomShellFeatures::default()
            },
            DomShellFeatures::all(),
            DomShellFeatures {
                has_hydration: true,
                has_per_actor_isolation: true,
                ..DomShellFeatures::default()
            },
            DomShellFeatures {
                has_hydration: true,
                has_history: true,
                has_drag: true,
                has_document_editor: true,
                has_wasm_caps: true,
                has_js_caps: true,
                has_per_actor_isolation: true,
                ..DomShellFeatures::default()
            },
            DomShellFeatures {
                has_clipboard_print: true,
                has_preferences_session: true,
                has_timers_shortcuts: true,
                has_canvas: true,
                has_force_graph: true,
                has_tile_map: true,
                has_per_actor_isolation: true,
                ..DomShellFeatures::default()
            },
        ];

        for features in matrix {
            let src = emit_for_unminified(features);
            let min_src = emit_for(features);

            for (label, code) in [("unminified", src.as_str()), ("minified", min_src.as_str())] {
                let allocator = oxc_allocator::Allocator::default();
                let parsed =
                    oxc_parser::Parser::new(&allocator, code, oxc_span::SourceType::mjs()).parse();
                assert!(
                    parsed.errors.is_empty(),
                    "{label} Option B dom-shell.mjs failed ES module parse for {features:?}: {:?}",
                    parsed.errors
                );
            }

            // 1. Option B multi-instance detection, module sharing, disjoint memories, and stats.
            for required in [
                "const isPerActor = true;",
                "const compiledModuleByUrl = new Map();",
                "const actorSlots = [];",
                "loadVerifiedWasmModule(",
                "loadVerifiedBinaryResource(",
                "actor_set_isolated_actor",
                "actor_load_program_for_actor",
                "perActorIsolation: true",
                "actorInstanceCount: actorSlots.length",
                "default per-actor dom-shell rejects",
                "relayStoreWrites: 0",
                "relayInvalidations: 0",
                "isolatedActorFaults: 0",
                // 2. Broker relay session init (AI-06 fail-closed) and actor retirement.
                "function initBrokerRelays()",
                "broker_init_relays",
                "AI_06_RELAY_INIT_FAILED",
                "broker_retire_actor",
                "broker_begin_relay_drain",
                "broker_route_store_write",
                "broker_route_invalidation",
                // 3. Per-actor P7 partitioning, physical actor stamping, and bounded FIFO relay pump.
                "function actorNodesMap(actorIdx)",
                "function applyFrameForActor(",
                "function drainRelayQueue()",
                "function isolateActorFault(",
                "actor_deliver_store_update_batch",
                "actor_deliver_store_update",
                "actor_deliver_invalidation",
                "if (recipientIdx === writerIdx) continue;",
                "liveStoreSnapshots.set(",
                "slot.wirBytes = null;",
                "} else if (ek === 4) {",
                "} else if (ek === 5) {",
                // 4. Phase 4.5 actor_isolation contract validation and hostEnv.actorWir support.
                "ACTOR_ISOLATION_MISMATCH",
                "config.actor_isolation",
                "hostEnv.actorWir",
                "hostEnv.wir cannot replace per-actor WIR slices",
            ] {
                assert!(
                    src.contains(required),
                    "Option B dom-shell.mjs missing `{required}` for {features:?}"
                );
            }

            // Minified output retains required WASM/broker ABI export names.
            for abi_symbol in [
                "broker_init_relays",
                "broker_retire_actor",
                "broker_begin_relay_drain",
                "broker_route_store_write",
                "broker_route_invalidation",
                "actor_set_isolated_actor",
                "actor_load_program_for_actor",
                "actor_deliver_store_update_batch",
                "actor_deliver_store_update",
                "actor_deliver_invalidation",
            ] {
                assert!(
                    min_src.contains(abi_symbol),
                    "minified Option B dom-shell.mjs missing ABI symbol `{abi_symbol}` for {features:?}"
                );
            }

            // 4. Phase B: per-actor hydration, P9 replay suppression, and isolated mismatch fallback.
            if features.has_hydration {
                for required_hydrate in [
                    "async function hydrateSsrPerActor()",
                    "function collectActorReplayBlock(actorIdx, domPrefix, preIndexedScripts = null)",
                    "function resetActorSlot(slot)",
                    "function resetActorDomSlots(actorIdx)",
                    "function indexReplayScripts(domPrefix, isPerActorMode, actorCount = 0)",
                    "CANONICAL_ACTOR_TAG_RE",
                    "store_updates",
                    "store_revisions",
                    "kind === 'store_update'",
                    "Suppress/discard outbound EFFECT_RELAY_STORE",
                    "Suppress/discard outbound EFFECT_RELAY_INVALIDATE",
                    "applyFrameForActor(r, hydrateRes.out, null, true, true, true)",
                    "ingestFallbackEffects(applyFrameForActor(r, mountRes.out, null, true, true))",
                    "for (const snap of orderedSnaps)",
                    "isStoreApprovedForActor(r, snap.store)",
                    "releaseShellEffect(ef.id);",
                ] {
                    assert!(
                        src.contains(required_hydrate),
                        "Option B hydration dom-shell.mjs missing `{required_hydrate}` for {features:?}"
                    );
                }
            } else {
                assert!(
                    !src.contains("hydrateSsrPerActor"),
                    "CSR-only dom-shell.mjs must tree-shake Option B hydration code"
                );
            }
        }
    }

    #[test]
    fn legacy_dom_shell_tree_shakes_option_b_and_isolated_shell_includes_batch_and_cleanup() {
        let legacy_csr = emit_for_unminified(DomShellFeatures::default());
        let legacy_ssr = emit_for_unminified(DomShellFeatures {
            has_hydration: true,
            has_history: true,
            has_per_actor_isolation: false,
            ..DomShellFeatures::default()
        });
        for (label, src) in [("legacy_csr", &legacy_csr), ("legacy_ssr", &legacy_ssr)] {
            let allocator = oxc_allocator::Allocator::default();
            let parsed =
                oxc_parser::Parser::new(&allocator, src, oxc_span::SourceType::mjs()).parse();
            assert!(
                parsed.errors.is_empty(),
                "{label} failed ES module parse: {:?}",
                parsed.errors
            );
            for omitted in [
                "drainRelayQueue",
                "enqueueRelayIntent",
                "initBrokerRelays",
                "findStoreWriteSlots",
                "hydrateSsrPerActor",
                "collectActorReplayBlock",
                "resetActorSlot",
                "resetActorDomSlots",
                "deliverStoreUpdateToSlot",
                "broker_init_relays",
                "broker_begin_relay_drain",
                "broker_route_store_write_batch",
                "actor_deliver_store_update_batch",
                "hydration_snapshot_sync",
                "relay_tx_denied",
            ] {
                assert!(
                    !src.contains(omitted),
                    "{label} dom-shell.mjs must tree-shake Option B symbol `{omitted}`"
                );
            }
        }

        let isolated_ssr = emit_for_unminified(DomShellFeatures {
            has_hydration: true,
            has_history: true,
            has_per_actor_isolation: true,
            ..DomShellFeatures::default()
        });
        assert!(isolated_ssr.contains("broker_begin_relay_drain"));
        assert!(isolated_ssr.contains("actor_deliver_store_update_batch"));
        let hyd_start = isolated_ssr
            .find("async function hydrateSsrPerActor()")
            .expect("hydrateSsrPerActor present");
        let hyd_end = isolated_ssr[hyd_start..]
            .find("const hydrateSsr = hydrateSsrPerActor;")
            .expect("hydrateSsr alias follows hydrateSsrPerActor");
        let hyd_body = &isolated_ssr[hyd_start..hyd_start + hyd_end];
        assert!(
            hyd_body.contains("releaseShellEffect(ef.id)"),
            "hydrateSsrPerActor must release completed/cancelled hydration effect metadata"
        );
        assert!(
            hyd_body.contains("slot.wirBytes = null;"),
            "hydrateSsrPerActor must release actor .wir byte buffers after hydration"
        );
        for legacy_only in [
            "async function hydrateSsr()",
            "async function resetActorInstance()",
            "function collectReplayEntries(",
            "function deliverReplayEntry(",
            "brokerResetActorDom(SHARED_MULTI_ACTOR_SENTINEL)",
        ] {
            assert!(
                !isolated_ssr.contains(legacy_only),
                "isolated per-actor dom-shell.mjs must NOT emit legacy shared-VM symbol `{legacy_only}`"
            );
        }
    }

    #[test]
    fn wave2_atomic_relay_tx_unified_replay_and_fail_closed_snapshot_sync() {
        let matrix = [
            DomShellFeatures {
                has_per_actor_isolation: true,
                ..DomShellFeatures::default()
            },
            DomShellFeatures {
                has_hydration: true,
                has_per_actor_isolation: true,
                ..DomShellFeatures::default()
            },
            DomShellFeatures {
                has_hydration: true,
                has_history: true,
                has_drag: true,
                has_wasm_caps: true,
                has_js_caps: true,
                has_per_actor_isolation: true,
                ..DomShellFeatures::default()
            },
            DomShellFeatures::all(),
        ];

        for features in matrix {
            let src = emit_for_unminified(features);
            let min_src = emit_for(features);

            for (label, code) in [("unminified", src.as_str()), ("minified", min_src.as_str())] {
                let allocator = oxc_allocator::Allocator::default();
                let parsed =
                    oxc_parser::Parser::new(&allocator, code, oxc_span::SourceType::mjs()).parse();
                assert!(
                    parsed.errors.is_empty(),
                    "{label} Wave 2 dom-shell.mjs failed ES module parse for {features:?}: {:?}",
                    parsed.errors
                );
            }

            // A1 + A4: explicit txId decoding (ek === 6 & ek === 4), (actor, txId) grouping,
            // atomic broker_route_store_write_batch admission, and writer isolation on denial.
            for required in [
                "} else if (ek === 6) {",
                "const rawActor = r.u32(), txId = r.u32(), capability = r.str(), store = r.str(), field = r.str(), valueJson = r.str();",
                "effects.push({ k: 4, actor: ownerActor, txId: 0, capability, store, field, valueJson });",
                "effects.push({ k: 4, actor: ownerActor, txId, capability, store, field, valueJson });",
                "const txKey = `${ef.actor}:${txId}`;",
                "const existing = relayTxBuckets.get(txKey);",
                "tail.kind === 'store_tx' && tail.txId === 0 && tail.actor === ef.actor",
                "typeof brokerEx.broker_route_store_write_batch === 'function'",
                "callWasm(brokerEx, 'broker', 'broker_route_store_write_batch', bw.out())",
                "isolateActorFault(writerIdx, 'relay_tx_denied'",
                "pendingNonRelayEffects",
                "function flushDeferredNonRelays()",
            ] {
                assert!(
                    src.contains(required),
                    "Wave 2 dom-shell.mjs missing `{required}` for {features:?}"
                );
            }

            for min_symbol in ["broker_route_store_write_batch", "relay_tx_denied"] {
                assert!(
                    min_src.contains(min_symbol),
                    "minified Wave 2 dom-shell.mjs missing `{min_symbol}` for {features:?}"
                );
            }

            // Verify inside drainRelayQueue that denial/writer isolation happens BEFORE
            // liveStoreSnapshots mutation and recipient delivery (zero partial prefix).
            let drain_start = src
                .find("function drainRelayQueue()")
                .expect("drainRelayQueue present");
            let drain_end = src[drain_start..]
                .find("function applyFrameForActor(")
                .expect("applyFrameForActor follows drainRelayQueue");
            let drain_body = &src[drain_start..drain_start + drain_end];
            let batch_call_idx = drain_body
                .find("callWasm(brokerEx, 'broker', 'broker_route_store_write_batch', bw.out())")
                .expect("broker_route_store_write_batch call in drainRelayQueue");
            let deny_iso_idx = drain_body
                .rfind("isolateActorFault(writerIdx, 'relay_tx_denied'")
                .expect("writer isolation on tx denial in drainRelayQueue");
            let snap_set_idx = drain_body
                .find("liveStoreSnapshots.set(")
                .expect("liveStoreSnapshots.set in drainRelayQueue");
            let deliver_batch_idx = drain_body
                .find("actor_deliver_store_update_batch")
                .expect("actor_deliver_store_update_batch in drainRelayQueue");
            assert!(
                batch_call_idx < deny_iso_idx
                    && deny_iso_idx < snap_set_idx
                    && snap_set_idx < deliver_batch_idx,
                "drainRelayQueue must admit/reject atomically before mutating liveStoreSnapshots or delivering to recipients"
            );

            if features.has_hydration {
                // A2: decodeHydrateEffects skips ek === 6, unified MAX_ACTOR_REPLAY_STEPS across
                // storeUpdates + entries, and relay_batch / tx_id atomic grouping.
                // A3: fail-closed hydration_snapshot_sync before advancing offset or dispatching.
                let hyd_start = src
                    .find("async function resetActorSlot(slot)")
                    .expect("isolated recovery helpers present");
                let hyd_end = src[hyd_start..]
                    .find("const hydrateSsr = hydrateSsrPerActor;")
                    .expect("hydrateSsr alias follows hydrateSsrPerActor");
                let hyd_section = &src[hyd_start..hyd_start + hyd_end];

                for required_hyd in [
                    "function decodeHydrateEffects(bytes, ownerIdx = null)",
                    "} else if (ek === 6) {",
                    "r.u32(); r.u32(); r.str(); r.str(); r.str(); r.str();",
                    "const MAX_ACTOR_REPLAY_STEPS = 1024;",
                    "function storeUpdateBatchKey(item)",
                    "typeof item.relay_batch === 'number' && Number.isInteger(item.relay_batch) && item.relay_batch > 0",
                    "if (!slot || slot.faulted) continue;",
                    "if (++replaySteps > MAX_ACTOR_REPLAY_STEPS)",
                    "releasePendingEffects(activeEffects, otherDeferred);",
                    "releasePendingEffects(fbActive, fbOther);",
                    "isolateActorFault(r, 'hydration_snapshot_sync', snapSyncErr);",
                ] {
                    assert!(
                        hyd_section.contains(required_hyd),
                        "Wave 2 hydration section missing `{required_hyd}` for {features:?}"
                    );
                }

                assert!(
                    min_src.contains("hydration_snapshot_sync"),
                    "minified Wave 2 hydration dom-shell.mjs must preserve hydration_snapshot_sync for {features:?}"
                );

                // Unified replaySteps must be initialized BEFORE block.storeUpdates loop
                // and charged in both block.storeUpdates and block.entries loops.
                let replay_init_idx = hyd_section
                    .find("let replaySteps = 0;")
                    .expect("let replaySteps = 0 present");
                let store_updates_loop_idx = hyd_section
                    .find("for (let si = 0; si < block.storeUpdates.length; )")
                    .expect("storeUpdates loop present");
                let entries_loop_idx = hyd_section
                    .find("for (let ei = 0; ei < block.entries.length; )")
                    .expect("entries loop present");
                assert!(
                    replay_init_idx < store_updates_loop_idx
                        && store_updates_loop_idx < entries_loop_idx,
                    "unified replaySteps counter must precede both block.storeUpdates and block.entries loops"
                );
                let store_updates_slice = &hyd_section[store_updates_loop_idx..entries_loop_idx];
                assert!(
                    store_updates_slice.contains("chargeReplayStep();"),
                    "block.storeUpdates loop must charge unified replaySteps"
                );
                assert!(
                    hyd_section[entries_loop_idx..].contains("chargeReplayStep();"),
                    "block.entries loop must charge unified replaySteps"
                );

                // Fail-closed snapshot sync isolation MUST precede offset advancement and deferred fallback batching
                // (Deliverable 5: HydrationGate defers fallback effects until confirmReplay succeeds).
                let sync_iso_idx = hyd_section
                    .find("isolateActorFault(r, 'hydration_snapshot_sync', snapSyncErr);")
                    .expect("hydration_snapshot_sync isolation present");
                let offset_idx = hyd_section
                    .find("slot.storeRelaySeqOffset = seedSeq;")
                    .expect("slot.storeRelaySeqOffset assignment present");
                let fb_defer_idx = hyd_section
                    .find("hydratedDeferredBatches.push([...fbActive.values(), ...fbOther]);")
                    .expect("fallback deferred batch push present");
                assert!(
                    sync_iso_idx < offset_idx && offset_idx < fb_defer_idx,
                    "hydration_snapshot_sync fail-closed isolation must precede storeRelaySeqOffset advance and deferred fallback batching"
                );
            }
        }
    }

    #[test]
    fn phase45_remediation_findings_1_2_4_7_guards_and_minification_parity() {
        let matrix = [
            DomShellFeatures::default(),
            DomShellFeatures {
                has_per_actor_isolation: true,
                ..DomShellFeatures::default()
            },
            DomShellFeatures {
                has_hydration: true,
                ..DomShellFeatures::default()
            },
            DomShellFeatures {
                has_hydration: true,
                has_per_actor_isolation: true,
                ..DomShellFeatures::default()
            },
            DomShellFeatures {
                has_document_editor: true,
                has_per_actor_isolation: true,
                ..DomShellFeatures::default()
            },
            DomShellFeatures::all(),
        ];

        for features in matrix {
            let src = emit_for_unminified(features);
            let min_src = emit_for(features);

            for (label, code) in [("unminified", src.as_str()), ("minified", min_src.as_str())] {
                let allocator = oxc_allocator::Allocator::default();
                let parsed =
                    oxc_parser::Parser::new(&allocator, code, oxc_span::SourceType::mjs()).parse();
                assert!(
                    parsed.errors.is_empty(),
                    "{label} Phase 4.5 remediation dom-shell.mjs failed ES module parse for {features:?}: {:?}",
                    parsed.errors
                );
            }

            // Finding 4 (universal across legacy + per-actor shells):
            // - Broker pin resolved from manifest independently of hostEnv.brokerWasm relocation
            // - Broker & actor byte-size + SHA-256 verification before compile
            // - Opaque WebAssembly.Module rejected on pinned broker & actor paths
            // - Runtime export, ABI version === 1, and capability flag validation before activation
            for required in [
                "const CAP_NEEDS_WIR = 1;",
                "const CAP_HYDRATE = 4;",
                "const CAP_ISOLATED_BIND = 16;",
                "function validateBrokerInstanceExports(",
                "function validateActorInstanceExports(",
                "RUNTIME_INCOMPATIBLE",
                "BROKER_MODULE_DIGEST_MISMATCH",
                "precompiled WebAssembly.Module override for brokerWasm cannot be sha256-verified",
                "const brokerManifestRef = runtimeRefs.broker_wasm || './fetch_broker_wasm.wasm';",
                "const brokerPin = resolveRuntimePin(brokerManifestRef, 'broker', declaredIsolation != null);",
                "loadVerifiedWasmModule(brokerSrc, baseFetch, brokerPin.sha256, brokerPin.sha256, brokerPin.bytes, 'broker')",
                "actor_capabilities_flags",
                "relaySlotLookups: 0",
                "relayQueueOps: 0",
            ] {
                assert!(
                    src.contains(required),
                    "dom-shell.mjs missing Finding 4/7 guard `{required}` for {features:?}"
                );
            }
            for retired in ["CAP_DOC_ENGINE", "DOC_ENGINE_ADAPTERS", "actor_doc_call"] {
                assert!(
                    !src.contains(retired),
                    "dom-shell.mjs must not emit retired `{retired}` for {features:?}"
                );
            }

            for min_symbol in [
                "BROKER_MODULE_DIGEST_MISMATCH",
                "ACTOR_MODULE_DIGEST_MISMATCH",
                "RUNTIME_INCOMPATIBLE",
                "actor_abi_version",
                "actor_capabilities_flags",
                "broker_abi_version",
            ] {
                assert!(
                    min_src.contains(min_symbol),
                    "minified dom-shell.mjs missing `{min_symbol}` for {features:?}"
                );
            }

            if features.has_per_actor_isolation {
                // Finding 1: Post-override conflicting WIR/WASM URL pin rejection, digest-keyed
                // cache identity, size + sha256 verification on URLs and inline bytes, and
                // actor_bind_isolated_actor verification before mount.
                for required_f1 in [
                    "const wirUrlExpectedPin = new Map();",
                    "conflicting expected sha256/size for WIR slice URL",
                    "const resolvedWasmUrlPins = new Map();",
                    "conflicting expected sha256/size for WASM module URL",
                    "modWirKey = `url:${modWirSrc}#sha256:${modWirSha}`;",
                    "modWirKey = `url:${defaultWirUrl}#sha256:${modWirSha}`;",
                    "modWirKey = `inline:${inlineObjId(overrideWir)}#sha256:${modWirSha}`;",
                    "wasmKey = `url:${wasmSrc}#sha256:${spec.modRef.sha256}`;",
                    "wasmKey = `bytes:${inlineObjId(overrideWasm)}#sha256:${spec.modRef.sha256}`;",
                    "actor_bind_isolated_actor",
                    "ACTOR_SLICE_BINDING_MISMATCH",
                    "slot.ex.actor_bind_isolated_actor(slot.idx >>> 0, nameBytes.length >>> 0)",
                    "function validateIsolatedBrokerExports(ex)",
                    "function validateIsolatedActorExports(ex, label, flags)",
                    "broker_init_relays",
                    "broker_begin_relay_drain",
                    "broker_route_store_write_batch",
                    "broker_retire_actor",
                ] {
                    assert!(
                        src.contains(required_f1),
                        "per-actor dom-shell.mjs missing Finding 1 guard `{required_f1}` for {features:?}"
                    );
                }

                for min_f1 in ["actor_bind_isolated_actor", "ACTOR_SLICE_BINDING_MISMATCH"] {
                    assert!(
                        min_src.contains(min_f1),
                        "minified per-actor dom-shell.mjs missing `{min_f1}` for {features:?}"
                    );
                }

                // Finding 7: O(1) indexed grant maps, head-indexed relay queue + tx buckets,
                // zero relayQueue.shift(), zero linear full-queue scans, and deterministic counters.
                for required_f7 in [
                    "const declaredWriteSlotMap = new Map();",
                    "const approvedWriteSlotMap = new Map();",
                    "const relayTxBuckets = new Map();",
                    "let relayQueueHead = 0;",
                    "let pendingNonRelayHead = 0;",
                    "function resetRelayQueue()",
                    "stats.relaySlotLookups += 1;",
                    "stats.relayQueueOps += 1;",
                    "const decl = declaredWriteSlotMap.get(key);",
                    "const approvedSlot = approvedWriteSlotMap.get(key);",
                    "relayTxBuckets.delete(entry.txKey);",
                ] {
                    assert!(
                        src.contains(required_f7),
                        "per-actor dom-shell.mjs missing Finding 7 guard `{required_f7}` for {features:?}"
                    );
                }
                assert!(
                    !src.contains("relayQueue.shift()"),
                    "Finding 7: dom-shell.mjs must never call relayQueue.shift() for {features:?}"
                );
                assert!(
                    !src.contains("pendingNonRelayEffects.shift()"),
                    "Finding 7: dom-shell.mjs must never call pendingNonRelayEffects.shift() for {features:?}"
                );
                assert!(
                    !src.contains("for (let i = 0; i < relayQueue.length; i++)"),
                    "Finding 7: enqueueRelayIntent must not linearly scan relayQueue for {features:?}"
                );

                // Finding 2: Hydration storeUpdateBatchKey must NEVER coalesce on bare tx_id.
                if features.has_hydration {
                    let batch_key_start = src
                        .find("function storeUpdateBatchKey(item)")
                        .expect("storeUpdateBatchKey present");
                    let batch_key_end = src[batch_key_start..]
                        .find("async function hydrateSsrPerActor()")
                        .expect("hydrateSsrPerActor follows storeUpdateBatchKey");
                    let batch_key_fn = &src[batch_key_start..batch_key_start + batch_key_end];
                    assert!(
                        batch_key_fn
                            .contains("Number.isInteger(item.relay_batch) && item.relay_batch > 0"),
                        "Finding 2: storeUpdateBatchKey must group only positive integer relay_batch"
                    );
                    assert!(
                        batch_key_fn.contains("return `b:${item.relay_batch}`;"),
                        "Finding 2: storeUpdateBatchKey must return b:<relay_batch>"
                    );
                    assert!(
                        !batch_key_fn.contains("tx_id"),
                        "Finding 2: storeUpdateBatchKey must NEVER coalesce on writer-local tx_id"
                    );

                    // Finding 1 (hydration): all actor slices must load/bind before the hydration loop.
                    let hyd_start = batch_key_start + batch_key_end;
                    let hyd_end = src[hyd_start..]
                        .find("const hydrateSsr = hydrateSsrPerActor;")
                        .expect("hydrateSsr alias follows hydrateSsrPerActor");
                    let hyd_body = &src[hyd_start..hyd_start + hyd_end];
                    let prebind_idx = hyd_body
                        .find("loadActorSlotProgram(slot);")
                        .expect("pre-hydration loadActorSlotProgram present");
                    let hydrating_idx = hyd_body
                        .find("slot.hydrating = true;")
                        .expect("slot.hydrating = true present");
                    assert!(
                        prebind_idx < hydrating_idx,
                        "Finding 1: hydrateSsrPerActor must load and bind all actor slices BEFORE any actor hydrates or mounts"
                    );
                }
            }
        }
    }

    #[test]
    fn phase45_r2_p2_required_capabilities_and_isolated_store_update_admission() {
        let matrix = [
            DomShellFeatures::default(),
            DomShellFeatures {
                has_hydration: true,
                ..DomShellFeatures::default()
            },
            DomShellFeatures {
                has_per_actor_isolation: true,
                ..DomShellFeatures::default()
            },
            DomShellFeatures {
                has_hydration: true,
                has_per_actor_isolation: true,
                ..DomShellFeatures::default()
            },
            DomShellFeatures {
                has_document_editor: true,
                has_per_actor_isolation: true,
                ..DomShellFeatures::default()
            },
            DomShellFeatures::all(),
        ];

        for features in matrix {
            let src = emit_for_unminified(features);
            let min_src = emit_for(features);

            for (label, code) in [("unminified", src.as_str()), ("minified", min_src.as_str())] {
                let allocator = oxc_allocator::Allocator::default();
                let parsed =
                    oxc_parser::Parser::new(&allocator, code, oxc_span::SourceType::mjs()).parse();
                assert!(
                    parsed.errors.is_empty(),
                    "{label} Phase 4.5 R2 P2 dom-shell.mjs failed ES module parse for {features:?}: {:?}",
                    parsed.errors
                );
            }

            // Explicit required_capabilities validation & bitmask/export enforcement across all shells.
            for required in [
                "function parseRequiredCapabilities(raw, label)",
                "!Number.isSafeInteger(raw) || raw < 0 || raw > 0xffffffff",
                "((flags & requiredCaps) >>> 0) !== requiredCaps",
                "(requiredCaps & CAP_NEEDS_WIR) !== 0",
                "(requiredCaps & CAP_HYDRATE) !== 0",
                "(requiredCaps & CAP_ISOLATED_BIND) !== 0",
                "typeof ex.actor_hydrate !== 'function'",
                "typeof ex.actor_hydrate_prepare !== 'function'",
                "requiredCapabilities:",
            ] {
                assert!(
                    src.contains(required),
                    "dom-shell.mjs missing P2 capability check `{required}` for {features:?}"
                );
            }

            for min_symbol in [
                "required_capabilities",
                "RUNTIME_INCOMPATIBLE",
                "actor_capabilities_flags",
                "actor_load_program",
                "actor_hydrate",
                "actor_hydrate_prepare",
            ] {
                assert!(
                    min_src.contains(min_symbol),
                    "minified dom-shell.mjs missing `{min_symbol}` for {features:?}"
                );
            }

            if features.has_per_actor_isolation {
                // Verify validateIsolatedActorExports enforces actor_deliver_store_update alongside
                // actor_bind_isolated_actor, actor_deliver_store_update_batch, and actor_deliver_invalidation.
                let iso_start = src
                    .find("function validateIsolatedActorExports(ex, label, flags)")
                    .expect("validateIsolatedActorExports present");
                let iso_end = src[iso_start..]
                    .find("\n}\n")
                    .expect("validateIsolatedActorExports closing brace");
                let iso_fn = &src[iso_start..iso_start + iso_end];
                for iso_check in [
                    "(flags & CAP_ISOLATED_BIND) === 0",
                    "typeof ex.actor_bind_isolated_actor !== 'function'",
                    "typeof ex.actor_deliver_store_update !== 'function'",
                    "typeof ex.actor_deliver_store_update_batch !== 'function'",
                    "typeof ex.actor_deliver_invalidation !== 'function'",
                ] {
                    assert!(
                        iso_fn.contains(iso_check),
                        "validateIsolatedActorExports missing `{iso_check}` for {features:?}"
                    );
                }

                for per_actor_req in [
                    "const modRequiredCaps = parseRequiredCapabilities(modRef.required_capabilities, modRef.actor_name);",
                    "requiredCapabilities: slot.requiredCapabilities,",
                    "requireIsolated: explicitPerActor,",
                    "validateIsolated: validateIsolatedActorExports,",
                ] {
                    assert!(
                        src.contains(per_actor_req),
                        "per-actor dom-shell.mjs missing `{per_actor_req}` for {features:?}"
                    );
                }

                for min_iso_symbol in [
                    "actor_bind_isolated_actor",
                    "actor_deliver_store_update",
                    "actor_deliver_store_update_batch",
                    "actor_deliver_invalidation",
                ] {
                    assert!(
                        min_src.contains(min_iso_symbol),
                        "minified per-actor dom-shell.mjs missing `{min_iso_symbol}` for {features:?}"
                    );
                }
            } else {
                // Legacy shared shells must consume config.required_capabilities / primaryActorModRef.required_capabilities,
                // fail closed on CAP_ISOLATED_BIND, and keep Option B isolated helpers tree-shaken.
                for legacy_req in [
                    "primaryActorModRef.required_capabilities",
                    "requiredCapabilities: explicitRequiredCaps,",
                    "dom-shell lacks isolated runtime support",
                ] {
                    assert!(
                        src.contains(legacy_req),
                        "legacy shared dom-shell.mjs missing `{legacy_req}` for {features:?}"
                    );
                }
                for tree_shaken in [
                    "validateIsolatedActorExports",
                    "actor_bind_isolated_actor",
                    "actor_deliver_store_update",
                    "actor_deliver_store_update_batch",
                    "actor_deliver_invalidation",
                ] {
                    assert!(
                        !src.contains(tree_shaken),
                        "legacy shared dom-shell.mjs must tree-shake `{tree_shaken}` for {features:?}"
                    );
                    assert!(
                        !min_src.contains(tree_shaken),
                        "minified legacy shared dom-shell.mjs must tree-shake `{tree_shaken}` for {features:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn phase45_f1_f2_f5_and_o1_cancel_parse_and_minify_across_all_feature_combos() {
        let matrix = [
            DomShellFeatures::default(),
            DomShellFeatures {
                has_per_actor_isolation: true,
                ..DomShellFeatures::default()
            },
            DomShellFeatures {
                has_hydration: true,
                ..DomShellFeatures::default()
            },
            DomShellFeatures {
                has_hydration: true,
                has_per_actor_isolation: true,
                ..DomShellFeatures::default()
            },
            DomShellFeatures {
                has_hydration: true,
                has_history: true,
                has_drag: true,
                has_document_editor: true,
                has_clipboard_print: true,
                has_wasm_caps: true,
                has_js_caps: true,
                has_per_actor_isolation: false,
                ..DomShellFeatures::default()
            },
            DomShellFeatures::all(),
        ];

        for features in matrix {
            let src = emit_for_unminified(features);
            let min_src = emit_for(features);
            for (label, code) in [("unminified", src.as_str()), ("minified", min_src.as_str())] {
                let allocator = oxc_allocator::Allocator::default();
                let parsed =
                    oxc_parser::Parser::new(&allocator, code, oxc_span::SourceType::mjs()).parse();
                assert!(
                    parsed.errors.is_empty(),
                    "{label} dom-shell.mjs failed ES module parse for {features:?}: {:?}",
                    parsed.errors
                );
            }
            assert!(
                src.contains("SSR confirmReplay must be a function")
                    && min_src.contains("SSR confirmReplay must be a function"),
                "all shells must validate confirmReplay type at mount entry for {features:?}"
            );
            if !features.has_hydration {
                assert!(
                    src.contains(
                        "if (confirmReplay) throw new Error('SSR hydration unavailable');"
                    ) && min_src.contains("SSR hydration unavailable"),
                    "non-SSR shell must fail closed on confirmReplay for {features:?}"
                );
            } else {
                assert!(
                    src.contains("function validateStrictReplayEffectEntry(")
                        && src.contains("let strictHydrationHold = false;"),
                    "SSR shell must include F2/F5 strict guards for {features:?}"
                );
            }
            if features.has_per_actor_isolation {
                assert!(
                    src.contains("const pendingNonRelayById = new Map();")
                        && !src.contains(
                            "for (let i = pendingNonRelayEffects.length - 1; i >= pendingNonRelayHead; i--)"
                        ),
                    "per-actor shell must use O(1) pendingNonRelayById cancel lookup for {features:?}"
                );
            }
        }
    }

    #[cfg(feature = "minify-js")]
    #[test]
    fn precomputed_minified_shell_variants_match_oxc_byte_for_byte() {
        assert!(
            !precomputed::PRECOMPUTED_SHELL_VARIANTS.is_empty(),
            "PRECOMPUTED_SHELL_VARIANTS must contain frequent minified shell variants"
        );
        let mut seen = std::collections::BTreeSet::new();
        for entry in precomputed::PRECOMPUTED_SHELL_VARIANTS {
            assert!(
                seen.insert(entry.bitmask),
                "duplicate precomputed bitmask 0x{:04x}",
                entry.bitmask
            );
            let features = DomShellFeatures::from_bitmask(entry.bitmask);
            assert_eq!(features.bitmask(), entry.bitmask);
            let raw = emit_for_unminified(features);
            let actual_sha = crate::artifacts::digest(raw.as_bytes());
            assert_eq!(
                entry.raw_sha256, actual_sha,
                "precomputed shell raw_sha256 out of sync for bitmask 0x{:04x} ({features:?}); run `cargo test --lib regenerate_precomputed_shell_variants -- --ignored`",
                entry.bitmask
            );
            let live_min = minify_js(&raw, true);
            assert_eq!(
                entry.minified, live_min,
                "precomputed minified shell differs from live Oxc minifier for bitmask 0x{:04x}",
                entry.bitmask
            );
            assert_eq!(emit_for(features), live_min);
        }
    }

    #[cfg(feature = "minify-js")]
    #[test]
    fn wasm_lifecycle_teardown_and_allocation_diagnostics_present_in_all_shells() {
        for per_actor in [false, true] {
            for has_hydration in [false, true] {
                let features = DomShellFeatures {
                    has_per_actor_isolation: per_actor,
                    has_hydration,
                    has_wasm_caps: true,
                    ..DomShellFeatures::default()
                };
                let raw = emit_for_unminified(features);
                let min = emit_for(features);
                for marker in [
                    "function ambientFetchDisabled()",
                    "function isWasmMemoryAllocationError(err)",
                    "function makeWasmAllocationError(",
                    "function createDetachedAppHandle(live)",
                    "function clearMountReferences()",
                    "WASM_MEMORY_ALLOCATION_FAILED",
                    "globalThis.__WODGET_WASM__ === handle",
                    "preloadedWasmCaps.clear()",
                ] {
                    assert!(
                        raw.contains(marker),
                        "unminified shell (per_actor={per_actor}, has_hydration={has_hydration}) missing marker: {marker}"
                    );
                }
                assert!(
                    min.contains("WASM_MEMORY_ALLOCATION_FAILED"),
                    "minified shell (per_actor={per_actor}, has_hydration={has_hydration}) missing WASM_MEMORY_ALLOCATION_FAILED"
                );
                assert!(
                    !raw.contains(
                        "globalThis.fetch = () => Promise.reject(new Error('WASM_BROKER_DENIED: ambient fetch disabled'))"
                    ),
                    "mount() must not assign an inline closure to globalThis.fetch"
                );
                assert!(
                    !raw.contains("partialActorExports") && !raw.contains("partialBrokerEx"),
                    "partial initialization must use single-owner slot/alias disposal without redundant bookkeeping"
                );
                if per_actor && has_hydration {
                    assert!(
                        raw.contains("if (slot.idx === 0 || actorEx === slot.ex)"),
                        "resetActorSlot must clear primary actorEx/aMem aliases before awaiting replacement"
                    );
                }
            }
        }
    }

    #[test]
    #[ignore = "generator utility: updates src/backends/wasm/dom_shell/precomputed.rs"]
    fn regenerate_precomputed_shell_variants() {
        use std::collections::BTreeSet;
        use std::path::Path;

        let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut masks: BTreeSet<u16> = BTreeSet::new();

        // Most frequent exact CSR/SSR combos (both per-actor and shared).
        for per_actor in [false, true] {
            for hydration in [false, true] {
                masks.insert(
                    DomShellFeatures {
                        has_per_actor_isolation: per_actor,
                        has_hydration: hydration,
                        ..DomShellFeatures::default()
                    }
                    .bitmask(),
                );
            }
            // Note: lazy rich host-view / drag adapters live in standalone `adapters/*.mjs`
            // ES modules, so their bits are cleared before precomputing `dom-shell.mjs` masks.
        }

        // Exact CSR feature sets of all 6 representative apps (both per-actor and shared).
        let examples: [(&str, &str, bool, Option<crate::web::profile::Profile>); 6] = [
            (
                "examples/crm/app.wodget",
                "examples/crm/policy.json",
                false,
                None,
            ),
            (
                "examples/crm-board/app.wodget",
                "examples/crm-board/policy.json",
                false,
                None,
            ),
            (
                "examples/map.wodget",
                "examples/map-policy.json",
                false,
                None,
            ),
            (
                "examples/plan-review/app.wodget",
                "examples/plan-review/policy.json",
                true,
                Some(crate::web::profile::Profile::Uix1),
            ),
            (
                "examples/ui-controls/app.wodget",
                "examples/ui-controls/policy.json",
                true,
                Some(crate::web::profile::Profile::Uix1),
            ),
            (
                "site/app/app.wodget",
                "site/app/policy.json",
                true,
                Some(crate::web::profile::Profile::Uix1),
            ),
        ];
        for (src_rel, pol_rel, use_repo_root, prof) in examples {
            let src_path = repo.join(src_rel);
            let pol_path = repo.join(pol_rel);
            if !src_path.exists() || !pol_path.exists() {
                continue;
            }
            let pol_text = std::fs::read_to_string(&pol_path).expect("read example policy");
            let policy = crate::check::Policy::from_json(&pol_text).expect("parse example policy");
            let root_opt = if use_repo_root {
                Some(repo)
            } else {
                src_path.parent()
            };
            let linked = crate::source_files::load(&src_path, root_opt).expect("load example");
            let profile = prof.unwrap_or(crate::web::profile::Profile::Legacy);
            for per_actor in [false, true] {
                let bundle = crate::backends::wasm::compile_wasm_linked(
                    &linked,
                    &policy,
                    profile,
                    None,
                    &crate::backends::wasm::WasmEmitOptions {
                        per_actor_isolation: per_actor,
                        ..crate::backends::wasm::WasmEmitOptions::default()
                    },
                )
                .expect("compile example");
                masks.insert(
                    bundle
                        .manifest
                        .dom_shell_features
                        .without_lazy_adapters()
                        .bitmask(),
                );
            }
        }
        // wodget-site exact feature set (history + clipboard_print + wasm_caps + js_caps)
        for per_actor in [false, true] {
            masks.insert(
                DomShellFeatures {
                    has_history: true,
                    has_clipboard_print: true,
                    has_wasm_caps: true,
                    has_js_caps: true,
                    has_per_actor_isolation: per_actor,
                    ..DomShellFeatures::default()
                }
                .bitmask(),
            );
        }

        let mut out = String::from(
            "//! Precomputed Oxc-minified `dom-shell.mjs` variants for the most frequent\n\
             //! exact [`super::DomShellFeatures`] feature masks.\n\
             //!\n\
             //! Each entry stores `(bitmask, raw_source_sha256_hex, minified_js)`. At\n\
             //! emission time `dom_shell::emit_for_with_options` verifies that the SHA-256\n\
             //! of `emit_for_unminified(features)` matches `raw_source_sha256_hex` before\n\
             //! returning the precomputed string, falling back automatically to live\n\
             //! `minify_js` on any mismatch or uncached mask. Byte-for-byte parity with\n\
             //! live Oxc minification is enforced unconditionally by\n\
             //! `dom_shell::tests::precomputed_minified_shell_variants_match_oxc_byte_for_byte`.\n\n\
             pub(super) struct PrecomputedShellVariant {\n\
             \x20   pub bitmask: u16,\n\
             \x20   pub raw_sha256: &'static str,\n\
             \x20   pub minified: &'static str,\n\
             }\n\n\
             pub(super) static PRECOMPUTED_SHELL_VARIANTS: &[PrecomputedShellVariant] = &[\n",
        );
        let cache = repo.join("src/backends/wasm/dom_shell/assets/precomputed");
        std::fs::create_dir_all(&cache).expect("create shell cache");
        for mask in &masks {
            let features = DomShellFeatures::from_bitmask(*mask);
            let raw = emit_for_unminified(features);
            let sha = crate::artifacts::digest(raw.as_bytes());
            let min = minify_js(&raw, true);
            std::fs::write(cache.join(format!("{mask:04x}.mjs")), min).expect("write cached shell");
            out.push_str(&format!(
                "    PrecomputedShellVariant {{\n\
                 \x20       bitmask: 0x{mask:04x},\n\
                 \x20       raw_sha256: {sha:?},\n\
                 \x20       minified: include_str!(\"assets/precomputed/{mask:04x}.mjs\"),\n\
                 \x20   }},\n"
            ));
        }
        out.push_str("];\n");
        let target = repo.join("src/backends/wasm/dom_shell/precomputed.rs");
        std::fs::write(&target, &out).expect("write precomputed.rs");
        eprintln!(
            "Wrote {} precomputed minified shell variants ({} bytes) to {}",
            masks.len(),
            out.len(),
            target.display()
        );
    }

    #[test]
    fn lazy_adapter_modules_parse_cleanly_and_add_zero_kernel_bytes() {
        let base_features = DomShellFeatures {
            has_per_actor_isolation: true,
            ..DomShellFeatures::default()
        };
        let rich_features = DomShellFeatures {
            has_drag: true,
            has_canvas: true,
            has_canvas_board: true,
            has_force_graph: true,
            has_tile_map: true,
            has_document_editor: true,
            ..base_features
        };
        assert_eq!(
            emit_for_unminified(base_features),
            emit_for_unminified(rich_features),
            "rich host-view and drag flags must add 0 bytes to unminified dom-shell.mjs"
        );
        assert_eq!(
            emit_for(base_features),
            emit_for(rich_features),
            "rich host-view and drag flags must add 0 bytes to minified dom-shell.mjs"
        );
        assert!(
            emit_adapter_modules(base_features, true).is_empty(),
            "minimal app must emit 0 lazy adapter modules"
        );

        let raw_adapters = emit_adapter_modules(rich_features, false);
        let min_adapters = emit_adapter_modules(rich_features, true);
        assert_eq!(raw_adapters.len(), 6);
        assert_eq!(min_adapters.len(), 6);

        for (raw, min) in raw_adapters.iter().zip(min_adapters.iter()) {
            assert_eq!(raw.key, min.key);
            assert_eq!(raw.path, min.path);
            assert!(raw.path.starts_with("adapters/") && raw.path.ends_with(".mjs"));
            for (label, code) in [
                ("unminified", raw.source.as_str()),
                ("minified", min.source.as_str()),
            ] {
                let allocator = oxc_allocator::Allocator::default();
                let parsed =
                    oxc_parser::Parser::new(&allocator, code, oxc_span::SourceType::mjs()).parse();
                assert!(
                    parsed.errors.is_empty(),
                    "{label} adapter `{}` failed ES module parse: {:?}",
                    raw.key,
                    parsed.errors
                );
            }
            if raw.key == "drag" {
                assert!(raw.source.contains("export function createDragAdapter("));
                assert!(min.source.contains("export function createDragAdapter("));
            } else {
                assert!(raw.source.contains("export function mountAdapter("));
                assert!(min.source.contains("export function mountAdapter("));
            }
            let code_only: String = raw
                .source
                .lines()
                .filter(|line| !line.trim_start().starts_with("//"))
                .collect::<Vec<_>>()
                .join("\n");
            for forbidden in [
                "eval(",
                "new Function",
                "innerHTML",
                "outerHTML",
                "document.write",
                "insertAdjacentHTML",
            ] {
                assert!(
                    !code_only.contains(forbidden),
                    "adapter `{}` must not contain `{forbidden}`",
                    raw.key
                );
            }
        }
    }
}
