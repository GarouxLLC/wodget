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

mod canvas;
mod caps;
mod core;
mod documents;
mod drag;
mod force_graph;
mod history;
mod services;
mod tile_map;
mod timers;

use crate::{
    backends::{wasm::manifest::DerivedBroker, web::navigation},
    check::Checked,
    ir,
};
use serde::{Deserialize, Serialize};

/// Exact adapter feature set required by a compiled Wodget WASM application.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DomShellFeatures {
    pub has_drag: bool,
    pub has_canvas: bool,
    #[serde(default)]
    pub has_force_graph: bool,
    #[serde(default)]
    pub has_tile_map: bool,
    pub has_documents: bool,
    pub has_history: bool,
    pub has_timers_shortcuts: bool,
    pub has_clipboard_print: bool,
    pub has_preferences_session: bool,
    pub has_wasm_caps: bool,
    pub has_js_caps: bool,
}

impl DomShellFeatures {
    /// Returns a feature set with every optional adapter enabled.
    pub const fn all() -> Self {
        Self {
            has_drag: true,
            has_canvas: true,
            has_force_graph: true,
            has_tile_map: true,
            has_documents: true,
            has_history: true,
            has_timers_shortcuts: true,
            has_clipboard_print: true,
            has_preferences_session: true,
            has_wasm_caps: true,
            has_js_caps: true,
        }
    }

    /// Returns `true` when the app requires the full `actor_wasm_runtime.wasm`
    /// with the in-WASM document engine (`doc-engine` feature).
    pub const fn needs_doc_engine(self) -> bool {
        self.has_documents
    }

    /// Returns `"full"` when the app requires the document engine, or `"core"`
    /// when it can run on the slim `actor_wasm_runtime_core.wasm`.
    pub const fn runtime_profile(self) -> &'static str {
        if self.has_documents { "full" } else { "core" }
    }

    /// Computes the exact minimal [`DomShellFeatures`] required by `checked`
    /// and its derived broker configuration.
    pub fn from_checked(checked: &Checked<'_>, derived: &DerivedBroker) -> Self {
        let mut features = Self::default();

        for host_op in derived.host_ops.values() {
            match host_op.adapter.as_str() {
                "document_editor" | "editor_command" | "editor_state" | "document_reader"
                | "document_reader_v2" | "document_parse" | "document_export" => {
                    features.has_documents = true
                }
                "canvas_points" => features.has_canvas = true,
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

/// Emits the deterministic ES module source for `dom-shell.mjs` containing
/// ONLY the adapter chunks enabled in `features`.
pub fn emit_for(features: DomShellFeatures) -> String {
    let mut out = String::with_capacity(32 * 1024);

    // 1. Top-level helpers
    out.push_str(core::TOP_LEVEL_CORE);
    if features.has_clipboard_print || features.has_documents {
        out.push_str(services::TOP_LEVEL_EXTERNAL_URL);
        out.push_str(services::TOP_LEVEL_SERVICE_REPLIES);
    }
    if features.has_wasm_caps || features.has_js_caps {
        out.push_str(caps::TOP_LEVEL_SHA256);
    }
    if features.has_wasm_caps {
        out.push_str(caps::TOP_LEVEL_WASM_CAPS);
    }
    if features.has_js_caps {
        out.push_str(caps::TOP_LEVEL_JS_CAPS);
    }

    // 2. mount() preamble & broker initialization
    out.push_str(core::MOUNT_OPEN);

    // 3. Optional feature helpers inside mount()
    if features.has_documents {
        out.push_str(documents::MOUNT_DOC_HELPERS);
    }
    if features.has_history {
        out.push_str(history::MOUNT_HISTORY_HELPERS);
    } else if features.has_clipboard_print || features.has_documents {
        out.push_str(history::ALLOW_NAV_STUB);
    }

    out.push_str(core::MOUNT_DOM_HELPERS);

    if features.has_clipboard_print {
        out.push_str(services::MOUNT_CLIPBOARD_PRINT_HELPERS);
    }
    if features.has_drag {
        out.push_str(drag::MOUNT_DRAG);
    }

    // 4. Host views (`OP_SYNC_HOST`)
    out.push_str(core::MOUNT_HOST_VIEW_OPEN);
    if features.has_canvas {
        out.push_str(canvas::HOST_VIEW_CANVAS);
    }
    if features.has_force_graph {
        out.push_str(force_graph::HOST_VIEW_FORCE_GRAPH);
    }
    if features.has_tile_map {
        out.push_str(tile_map::HOST_VIEW_TILE_MAP);
    }
    if features.has_timers_shortcuts {
        out.push_str(timers::HOST_VIEW_TIMERS_SHORTCUTS);
    }
    if features.has_history {
        out.push_str(history::HOST_VIEW_NAVIGATION_GUARD);
    }
    if features.has_documents {
        out.push_str(documents::HOST_VIEW_DOCUMENTS);
    }
    out.push_str(core::MOUNT_HOST_VIEW_CLOSE);

    // 5. Event encoder & frame patcher
    out.push_str(core::MOUNT_EVENT_AND_APPLY_PREFIX);
    if features.has_clipboard_print {
        out.push_str(
            "          } else if (k === 'href' && el.hasAttribute('data-external-op')) {\n            el._rawExternalHref = v;\n            syncExternalLink(el);\n",
        );
    }
    out.push_str(core::MOUNT_APPLY_SET_ATTR_ELSE);
    if features.has_drag {
        out.push_str(
            "            if (k === 'data-drag-source' || k === 'data-drag-target') bindDrag(el, id);\n",
        );
    }
    if features.has_history {
        out.push_str(
            "            if (k === 'data-route-op' || k === 'data-route-arg') syncRouteHref(el);\n",
        );
    }
    if features.has_clipboard_print {
        out.push_str("            if (k === 'data-external-op') syncExternalLink(el);\n");
    }
    out.push_str(core::MOUNT_APPLY_REMOVE_ATTR_PREFIX);
    if features.has_clipboard_print {
        out.push_str(
            "          else if (k === 'href') { el._rawExternalHref = null; el.removeAttribute('href'); if (el.hasAttribute('data-external-op')) syncExternalLink(el); }\n          else if (k === 'data-external-op') { el.removeAttribute(k); syncExternalLink(el); }\n",
        );
    }
    out.push_str(core::MOUNT_APPLY_SUFFIX_AND_WIRE);

    // 6. Capabilities & direct brokered fetch
    let has_network_caps = features.has_wasm_caps || features.has_js_caps;
    if has_network_caps {
        out.push_str("\n  const capabilities = hostEnv.capabilities || {};\n");
        out.push_str(caps::MOUNT_DIRECT_BROKER_FETCH);
    }
    if features.has_wasm_caps {
        out.push_str(caps::MOUNT_WASM_CAPS);
    }
    if features.has_js_caps {
        out.push_str(caps::MOUNT_JS_CAPS);
    }

    // 7. Built-in host operations
    out.push_str(core::MOUNT_HOST_OP_OPEN);
    if features.has_history {
        out.push_str(history::HOST_OP_HISTORY);
    }
    if features.has_preferences_session {
        out.push_str(services::HOST_OP_PREFERENCES_SESSION);
    }
    if features.has_clipboard_print {
        out.push_str(services::HOST_OP_CLIPBOARD_PRINT);
    }
    if features.has_documents {
        out.push_str(documents::HOST_OP_DOCUMENTS);
    }
    out.push_str(core::MOUNT_HOST_OP_CLOSE);

    // 8. Effect dispatcher
    out.push_str(core::MOUNT_RUN_EFFECT_OPEN);
    if features.has_history {
        out.push_str("      historyWatchers.delete(ef.id);\n");
    }
    out.push_str(core::MOUNT_RUN_EFFECT_MID);
    if has_network_caps {
        out.push_str(
            r#"
    const bindingName = config.op_to_binding ? config.op_to_binding[ef.op] : undefined;
    const slot = config.op_to_slot ? config.op_to_slot[ef.op] : undefined;
    const route = slot !== undefined ? routes[slot] : null;
    const capSpec = capabilities[ef.op] || (bindingName ? capabilities[bindingName] : null);
    const approvedCaps = Array.isArray(config.capabilities && config.capabilities.approved)
      ? config.capabilities.approved
      : [];
    const approvedCap = approvedCaps.find((c) =>
      (bindingName && c.binding === bindingName)
      || (Array.isArray(c.operations) && c.operations.includes(ef.op))
    ) || null;
    const approvedTrust = approvedCap ? approvedCap.trust : null;

    const ctrl = new AbortController();
    inFlightCtrl.set(ef.id, ctrl);
    try {
      if (approvedTrust === 'confined_wasm') {
"#,
        );
        if features.has_wasm_caps {
            out.push_str(
                r#"        if (capSpec && capSpec.kind === 'wasm') {
          await runWasmCapability(ef, bindingName, capSpec, route, ctrl);
        } else {
          stats.blockedAttacks += 1;
          deliverError(ef.id, 'denied', `approved trust confined_wasm requires wasm capability for ${bindingName || ef.op}`);
        }
"#,
            );
        } else {
            out.push_str(
                r#"        stats.blockedAttacks += 1;
        deliverError(ef.id, 'denied', `approved trust confined_wasm requires wasm capability for ${bindingName || ef.op}`);
"#,
            );
        }
        out.push_str(
            r#"      } else if (approvedTrust === 'confined_adapter') {
        stats.blockedAttacks += 1;
        deliverError(ef.id, 'denied', `confined_adapter is unsupported on WASM target (no JS confinement compartment) for ${bindingName || ef.op}`);
      } else if (approvedTrust === 'trusted_host') {
"#,
        );
        if features.has_js_caps {
            out.push_str(
                r#"        if (capSpec && capSpec.kind === 'js') {
          await runJsCapability(ef, bindingName, capSpec, route, ctrl);
        } else {
          stats.blockedAttacks += 1;
          deliverError(ef.id, 'denied', `approved trust ${approvedTrust} requires js capability for ${bindingName || ef.op}`);
        }
"#,
            );
        } else {
            out.push_str(
                r#"        stats.blockedAttacks += 1;
        deliverError(ef.id, 'denied', `approved trust ${approvedTrust} requires js capability for ${bindingName || ef.op}`);
"#,
            );
        }
        out.push_str(
            "      } else if (approvedTrust === 'direct_broker' || (approvedTrust === null && route)) {\n",
        );
        let mut first_branch = true;
        if features.has_wasm_caps {
            out.push_str(
                "        if (capSpec && capSpec.kind === 'wasm') {\n          await runWasmCapability(ef, bindingName, capSpec, route, ctrl);\n        }",
            );
            first_branch = false;
        }
        if features.has_js_caps {
            if first_branch {
                out.push_str("        if");
            } else {
                out.push_str(" else if");
            }
            out.push_str(
                " (capSpec && capSpec.kind === 'js') {\n          await runJsCapability(ef, bindingName, capSpec, route, ctrl);\n        }",
            );
        }
        out.push_str(
            r#" else if (capSpec) {
          stats.blockedAttacks += 1;
          deliverError(ef.id, 'denied', `unsupported capability kind for ${bindingName || ef.op}`);
        } else if (route) {
          await runDirectBrokerFetch(ef, route, ctrl);
        } else {
          stats.blockedAttacks += 1;
          deliverError(ef.id, 'denied', `undeclared operation ${ef.op}`);
        }
      } else {
        stats.blockedAttacks += 1;
        deliverError(ef.id, 'denied', `undeclared or unapproved operation ${ef.op}`);
      }
    } finally {
      inFlightCtrl.delete(ef.id);
    }
"#,
        );
    } else {
        out.push_str(
            "    stats.blockedAttacks += 1;\n    deliverError(ef.id, 'denied', `undeclared operation ${ef.op}`);\n",
        );
    }
    out.push_str(core::MOUNT_RUN_EFFECT_CLOSE);

    // 9. Broker security probes, popstate hook, initial mount, and unmount
    out.push_str(core::MOUNT_PROBES);
    if features.has_history {
        out.push_str(
            "\n  const onPopState = () => notifyHistoryWatchers();\n  window.addEventListener('popstate', onPopState);\n",
        );
    }
    if features.has_wasm_caps {
        out.push_str("\n  await preloadWasmCapabilities();\n");
    }
    out.push_str(core::MOUNT_BOOT_AND_UNMOUNT_OPEN);
    if features.has_drag {
        out.push_str("    cancelDragSession();\n");
    }
    if features.has_history {
        out.push_str(
            "    window.removeEventListener('popstate', onPopState);\n    historyWatchers.clear();\n    navGuards.clear();\n",
        );
    }
    out.push_str(core::MOUNT_UNMOUNT_CLOSE_AND_AUTO_BOOT);

    out
}

/// Emits the full ES module source for `dom-shell.mjs` with every adapter enabled.
pub fn emit_all() -> String {
    emit_for(DomShellFeatures::all())
}

/// Backwards-compatible alias for [`emit_all`].
pub fn emit() -> String {
    emit_all()
}

#[cfg(test)]
mod tests {
    use super::*;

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
        ];
        for features in cases {
            let src = emit_for(features);
            let allocator = oxc_allocator::Allocator::default();
            let parsed =
                oxc_parser::Parser::new(&allocator, &src, oxc_span::SourceType::mjs()).parse();
            assert!(
                parsed.errors.is_empty(),
                "dom-shell.mjs failed ES module parse for {features:?}: {:?}",
                parsed.errors
            );
        }
    }
}
