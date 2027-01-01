//! Isolated `LEGACY` shared-VM (`--no-per-actor-isolation` / `not_applicable`)
//! DOM shell chunks and emitter path.
//!
//! Separated out of `core.rs` and `hydrate.rs` in Pre-Stage 6B so the audited
//! default per-actor `dom-shell.mjs` kernel covers ONLY isolated per-actor
//! execution while preserving full explicit `--no-per-actor-isolation`
//! compatibility until shared-VM retirement.

use super::{
    DomShellFeatures, caps, core, events, history, hydrate, services, stream_swap, timers,
};

pub(super) const MOUNT_OPEN_ACTORS_LEGACY: &str =
    include_str!("assets/legacy/mount_open_actors_legacy.mjs");

pub(super) const MOUNT_OPEN_STATS_LEGACY_FIELDS: &str =
    include_str!("assets/legacy/mount_open_stats_legacy_fields.mjs");

pub(super) const MOUNT_LEGACY_ACTOR_SHIMS: &str =
    include_str!("assets/legacy/mount_legacy_actor_shims.mjs");

pub(super) const MOUNT_DISPATCH_LEGACY: &str =
    include_str!("assets/legacy/mount_dispatch_legacy.mjs");

pub(super) const MOUNT_APPLY_EFFECTS_LEGACY: &str =
    include_str!("assets/legacy/mount_apply_effects_legacy.mjs");

pub(super) const MOUNT_BOOT_HELPERS_LEGACY: &str =
    include_str!("assets/legacy/mount_boot_helpers_legacy.mjs");

pub(super) const LEGACY_CLEANUP: &str = include_str!("assets/legacy/legacy_cleanup.mjs");

pub(super) const LEGACY_STATS: &str = include_str!("assets/legacy/legacy_stats.mjs");

pub(super) const MOUNT_HYDRATE_LEGACY_DECODE_AND_OPEN: &str =
    include_str!("assets/legacy/mount_hydrate_legacy_decode_and_open.mjs");

pub(super) const MOUNT_HYDRATE_SSR_BODY: &str =
    include_str!("assets/legacy/mount_hydrate_ssr_body.mjs");

pub(super) const MOUNT_HYDRATE_REPLAY_HISTORY_HOOK: &str =
    include_str!("assets/legacy/mount_hydrate_replay_history_hook.mjs");

pub(super) const MOUNT_HYDRATE_MID: &str = include_str!("assets/legacy/mount_hydrate_mid.mjs");

pub(super) const MOUNT_HYDRATE_FALLBACK_HISTORY_CLEANUP: &str =
    include_str!("assets/legacy/mount_hydrate_fallback_history_cleanup.mjs");

pub(super) const MOUNT_HYDRATE_CLOSE: &str = include_str!("assets/legacy/mount_hydrate_close.mjs");

pub(super) const MOUNT_HYDRATE_FALLBACK_MOUNT_LEGACY: &str =
    include_str!("assets/legacy/mount_hydrate_fallback_mount_legacy.mjs");

/// Dedicated opt-out emitter for legacy shared-VM (`--no-per-actor-isolation`)
/// and 0-actor (`not_applicable`) bundles.
pub(super) fn emit_legacy_for_unminified(features: DomShellFeatures) -> String {
    debug_assert!(!features.has_per_actor_isolation);
    let mut out = String::with_capacity(32 * 1024);

    // 1. Top-level helpers
    out.push_str(core::top_level_core(true));
    out.push_str(core::UNPINNED_WASM);
    out.push_str(core::MODULE_VALIDATION);
    out.push_str(core::LAZY_GLOBALS);
    out.push_str(include_str!("assets/loader/immediate_abi.mjs"));
    out.push_str(&events::writers());
    if features.has_hydration {
        out.push_str(stream_swap::SHARED_PREHYDRATE_JOURNAL_JS);
        out.push_str(hydrate::TOP_LEVEL_HYDRATE);
    }
    if features.has_clipboard_print {
        out.push_str(services::TOP_LEVEL_EXTERNAL_URL);
        out.push_str(services::TOP_LEVEL_SERVICE_REPLIES);
    }
    out.push_str(caps::TOP_LEVEL_SHA256);
    if features.has_wasm_caps {
        out.push_str(caps::TOP_LEVEL_WASM_CAPS);
    }
    if features.has_js_caps {
        out.push_str(caps::TOP_LEVEL_JS_CAPS);
    }

    let module = out;
    let mut setup = String::from(super::loader::CONFIG);
    setup.push_str(MOUNT_OPEN_ACTORS_LEGACY);
    setup.push_str(MOUNT_OPEN_STATS_LEGACY_FIELDS);
    setup.push_str(core::MOUNT_OPEN_STATS_SUFFIX);
    let mut out = String::new();
    out.push_str(core::IMMEDIATE_DOM);
    out.push_str(MOUNT_LEGACY_ACTOR_SHIMS);
    out.push_str(core::IMMEDIATE_FRAME_CALLS);
    out.push_str(core::MOUNT_BROKER_NETWORK);
    out.push_str(core::MOUNT_BROKER_HELPERS);
    out.push_str(super::registration::NETWORK);
    out.push_str(super::registration::COMMON);
    out.push_str(super::events::HYDRATION_EVENTS);
    out.push_str(core::MOUNT_LISTENERS);
    out.push_str(core::IMMEDIATE_DELIVERY);
    out.push_str(core::MOUNT_JSON_EVENTS);

    // 3. Optional feature helpers inside mount()
    if features.has_history {
        out.push_str(history::MOUNT_HISTORY_HELPERS);
    } else if features.has_clipboard_print {
        out.push_str(history::ALLOW_NAV_STUB);
    }
    out.push_str(core::MOUNT_DOM_HELPERS);
    if features.has_clipboard_print {
        out.push_str(services::MOUNT_CLIPBOARD_PRINT_HELPERS);
    }

    // 4. Host views (`OP_SYNC_HOST` — rich views load lazily from manifest.runtime.adapters)
    out.push_str(core::MOUNT_LAZY);
    out.push_str(core::MOUNT_HOST_VIEW_OPEN);
    if features.has_document_preview {
        out.push_str(&crate::web::document_preview::emit(false));
    }
    if features.has_timers_shortcuts {
        out.push_str(timers::HOST_VIEW_TIMERS_SHORTCUTS);
    }
    if features.has_history {
        out.push_str(history::HOST_VIEW_NAVIGATION_GUARD);
    }

    // 5. Event encoder & frame patcher
    out.push_str(events::CAPTURE);
    out.push_str(core::MOUNT_POPOVERS);
    out.push_str(MOUNT_DISPATCH_LEGACY);
    out.push_str(core::MOUNT_APPLY_FRAME_OPEN_HEAD);
    if features.has_hydration {
        out.push_str(core::MOUNT_APPLY_FRAME_HYDRATE_MISMATCH);
    }
    out.push_str(core::MOUNT_APPLY_FRAME_OPEN);
    if features.has_clipboard_print {
        out.push_str(include_str!("assets/attributes/set_external.mjs"));
    }
    out.push_str(core::MOUNT_APPLY_SET_ATTR_ELSE);
    if features.has_hydration {
        out.push_str(include_str!("assets/attributes/set_hydrated.mjs"));
    } else {
        out.push_str(include_str!("assets/attributes/set.mjs"));
    }
    out.push_str(include_str!("assets/attributes/drag.mjs"));
    if features.has_history {
        out.push_str(include_str!("assets/attributes/route.mjs"));
    }
    if features.has_clipboard_print {
        out.push_str(include_str!("assets/attributes/external.mjs"));
    }
    out.push_str(core::MOUNT_APPLY_REMOVE_ATTR_PREFIX);
    if features.has_clipboard_print {
        out.push_str(include_str!("assets/attributes/remove_href.mjs"));
    }
    out.push_str(core::MOUNT_APPLY_BEFORE_BIND_OPS);
    if features.has_hydration {
        out.push_str(hydrate::APPLY_BIND_OPS);
    }
    out.push_str(core::MOUNT_APPLY_AFTER_BIND_OPS_PREFIX);
    out.push_str(MOUNT_APPLY_EFFECTS_LEGACY);
    out.push_str(core::MOUNT_APPLY_TELEMETRY_AND_DISPATCH);
    if features.has_hydration {
        out.push_str(include_str!("assets/hydrate/advance_recovery.mjs"));
    }
    out.push_str(core::MOUNT_APPLY_RETURN_AND_WIRE);
    out.push_str(core::MOUNT_WIRE);

    // 6. Capabilities & direct brokered fetch
    let has_network_caps = features.has_wasm_caps || features.has_js_caps;
    if has_network_caps {
        out.push_str(include_str!("assets/caps/bindings.mjs"));
        out.push_str(caps::IMMEDIATE_STREAM);
        out.push_str(caps::MOUNT_NETWORK_UTILS);
        out.push_str(caps::IMMEDIATE_EVALUATOR);
        out.push_str(caps::MOUNT_DIRECT_BROKER_FETCH);
        out.push_str(caps::IMMEDIATE_FAILURE);
        out.push_str(caps::IMMEDIATE_RESPONSE);
        out.push_str(caps::MOUNT_STREAM_START);
        out.push_str(caps::IMMEDIATE_CONFIRM);
        out.push_str(caps::MOUNT_RESPONSE_FORMATS);
        out.push_str(caps::IMMEDIATE_HTTP);
        out.push_str(caps::IMMEDIATE_COMPLETE);
        out.push_str(caps::MOUNT_RESPONSE);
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

    // 8. Effect dispatcher
    out.push_str(core::MOUNT_RUN_EFFECT_OPEN);
    if features.has_history {
        out.push_str(include_str!("assets/history/remove_watcher.mjs"));
    }
    out.push_str(core::MOUNT_RUN_EFFECT_MID);
    out.push_str(core::MOUNT_RUN_EFFECT_HOST_OP);
    super::push_network_effect_dispatch(&mut out, features);
    out.push_str(core::MOUNT_RUN_EFFECT_CLOSE);

    let handlers = out;
    let mut boot = String::new();
    // 9. Broker security probes, initial mount, and unmount
    boot.push_str(core::AMBIENT_PROBE);
    boot.push_str(core::MOUNT_PROBES);
    if features.has_wasm_caps {
        if features.has_hydration {
            boot.push_str(include_str!("assets/caps/preload_hydrated.mjs"));
        } else {
            boot.push_str(include_str!("assets/caps/preload.mjs"));
        }
    }
    boot.push_str(MOUNT_BOOT_HELPERS_LEGACY);
    if features.has_hydration {
        boot.push_str(hydrate::MOUNT_HYDRATE_OPEN);
        boot.push_str(hydrate::IMMEDIATE_ADOPT);
        boot.push_str(hydrate::MOUNT_REPLAY);
        boot.push_str(MOUNT_HYDRATE_LEGACY_DECODE_AND_OPEN);
        boot.push_str(MOUNT_HYDRATE_SSR_BODY);
        if features.has_history {
            boot.push_str(MOUNT_HYDRATE_REPLAY_HISTORY_HOOK);
        }
        boot.push_str(MOUNT_HYDRATE_MID);
        if features.has_history {
            boot.push_str(MOUNT_HYDRATE_FALLBACK_HISTORY_CLEANUP);
        }
        boot.push_str(MOUNT_HYDRATE_CLOSE);
        boot.push_str(MOUNT_HYDRATE_FALLBACK_MOUNT_LEGACY);
        boot.push_str(hydrate::MOUNT_HYDRATE_TAIL);
    } else {
        boot.push_str(include_str!("assets/lifecycle/fresh.mjs"));
    }
    super::lifecycle::mount(
        module,
        features,
        &setup,
        &handlers,
        &boot,
        LEGACY_CLEANUP,
        LEGACY_STATS,
    )
}
