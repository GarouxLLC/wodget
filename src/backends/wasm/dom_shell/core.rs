//! Core ultra-thin DOM patcher, broker bridge, native controls, and boot harness
//! always included in `dom-shell.mjs`.

/// The local host still writes grants and reads broker observations. Only
/// network drivers and the immediate interpreter need the full codec.
pub(super) fn top_level_core(network: bool) -> &'static str {
    runtime_helpers(network, false)
}

pub(super) fn runtime_helpers(network: bool, staged: bool) -> &'static str {
    use std::sync::OnceLock;
    static LOCAL: OnceLock<String> = OnceLock::new();
    static FULL: OnceLock<String> = OnceLock::new();
    static STAGED_LOCAL: OnceLock<String> = OnceLock::new();
    static STAGED_FULL: OnceLock<String> = OnceLock::new();
    let source = match (network, staged) {
        (true, true) => &STAGED_FULL,
        (false, true) => &STAGED_LOCAL,
        (true, false) => &FULL,
        (false, false) => &LOCAL,
    };
    source.get_or_init(|| {
        let codec = format!(
            include_str!("assets/core/binary.mjs"),
            request_writers = if network {
                include_str!("assets/core/request_writers.mjs")
            } else {
                ""
            },
            response_readers = if network {
                include_str!("assets/core/response_readers.mjs")
            } else {
                include_str!("assets/core/local_observation.mjs")
            },
        );
        [
            include_str!("assets/core/top_level_core.mjs"),
            if staged {
                ""
            } else {
                include_str!("assets/core/immediate_layout_vocab.mjs")
            },
            include_str!("assets/core/origins.mjs"),
            &codec,
            include_str!("assets/core/wasm_resources.mjs"),
            if staged {
                ""
            } else {
                include_str!("assets/core/immediate_range.mjs")
            },
            include_str!("assets/core/resource_urls.mjs"),
        ]
        .concat()
    })
}

pub(super) const UNPINNED_WASM: &str = include_str!("assets/core/unpinned_wasm.mjs");

pub(super) const MODULE_VALIDATION: &str = concat!(
    include_str!("assets/core/module_validation.mjs"),
    include_str!("assets/core/immediate_exports.mjs"),
    include_str!("assets/core/module_validation_end.mjs"),
    include_str!("assets/core/immediate_required.mjs"),
    include_str!("assets/core/immediate_isolation_check.mjs"),
    include_str!("assets/core/validation_finish.mjs"),
);

pub(super) fn staged_validation() -> &'static str {
    use super::super::bundle::{
        BROKER_FUNCTIONS, ISOLATED_BROKER_FUNCTIONS, STAGED_HOST_REGISTRATION,
    };
    static VALIDATION: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        let names: Vec<_> = [
            "broker_abi_version",
            "broker_dom_vocab_abi_version",
            "broker_wfrm_abi_version",
            "broker_transport_abi_version",
            STAGED_HOST_REGISTRATION,
        ]
        .into_iter()
        .chain(BROKER_FUNCTIONS.iter().map(|&(name, _)| name))
        .chain(ISOLATED_BROKER_FUNCTIONS.iter().copied())
        .collect();
        let exports = serde_json::to_string(&names).expect("static broker export names");
        [
            include_str!("assets/core/module_validation.mjs"),
            &include_str!("assets/core/staged_exports.mjs")
                .replace("__BROKER_FUNCTIONS__", &exports),
            include_str!("assets/core/module_validation_end.mjs"),
            &include_str!("assets/core/staged_isolation_check.mjs").replace(
                "__ACTOR_EXPORTS__",
                &serde_json::to_string(
                    &wodget_dom_vocab::host::ACTOR_EXPORTS
                        .iter()
                        .map(|&(name, _)| name)
                        .collect::<Vec<_>>(),
                )
                .expect("static actor exports"),
            ),
            include_str!("assets/core/validation_finish.mjs"),
        ]
        .concat()
    });
    &VALIDATION
}

pub(super) const TOP_LEVEL_PER_ACTOR_HELPERS: &str =
    include_str!("assets/core/top_level_per_actor_helpers.mjs");

pub(super) const SHARED_PROGRAM_CALL: &str = include_str!("assets/core/shared_program_call.mjs");

pub(super) const SLICE_VALIDATION: &str = concat!(
    include_str!("assets/core/slice_validation.mjs"),
    include_str!("assets/core/immediate_relay_validation.mjs"),
    include_str!("assets/core/isolated_actor_validation.mjs"),
);

// Staged broker validation already includes ISOLATED_BROKER_FUNCTIONS.
pub(super) const STAGED_SLICE_VALIDATION: &str = include_str!("assets/core/slice_validation.mjs");

pub(super) const MOUNT_OPEN_STATS_PER_ACTOR_FIELDS: &str =
    include_str!("assets/core/mount_open_stats_per_actor_fields.mjs");

pub(super) const MOUNT_OPEN_STATS_SUFFIX: &str = concat!(
    include_str!("assets/core/mount_open_stats_suffix.mjs"),
    include_str!("assets/core/immediate_telemetry.mjs"),
    include_str!("assets/core/mount_state.mjs"),
);

pub(super) const STAGED_STATS_SETUP: &str = concat!(
    include_str!("assets/core/mount_open_stats_suffix.mjs"),
    include_str!("assets/core/mount_state.mjs"),
);

pub(super) const IMMEDIATE_DOM: &str = include_str!("assets/core/immediate_dom.mjs");

pub(super) const IMMEDIATE_ACTOR_STATE: &str =
    include_str!("assets/core/immediate_actor_state.mjs");

pub(super) const IMMEDIATE_RELAY_STATE: &str =
    include_str!("assets/core/immediate_relay_state.mjs");

pub(super) const MOUNT_PER_ACTOR_STATE_AND_HELPERS: &str =
    include_str!("assets/core/mount_per_actor_state_and_helpers.mjs");

pub(super) const IMMEDIATE_EFFECTS: &str = include_str!("assets/core/immediate_effects.mjs");

pub(super) const MOUNT_RETIRE: &str = concat!(
    include_str!("assets/core/broker_retire.mjs"),
    include_str!("assets/core/immediate_fault_reset.mjs"),
    include_str!("assets/core/retire_views.mjs"),
);
pub(super) const STAGED_RETIRE: &str = concat!(
    include_str!("assets/core/broker_retire.mjs"),
    include_str!("assets/core/mount_retire.mjs"),
    include_str!("assets/core/retire_views.mjs"),
);

pub(super) const IMMEDIATE_FRAME_CALLS: &str =
    include_str!("assets/core/immediate_frame_calls.mjs");

pub(super) const MOUNT_BROKER_NETWORK: &str = include_str!("assets/core/mount_broker_network.mjs");

// These shells have no fetch adapters. Retain ordinary broker registration,
// actor entry, ambient denial and disposal, and reject grants for an absent
// driver before attempting any actor mount.
pub(super) const LOCAL_ONLY: &str = include_str!("assets/core/local_only.mjs");

pub(super) const MOUNT_BROKER_HELPERS: &str = concat!(
    include_str!("assets/core/mount_broker_helpers.mjs"),
    include_str!("assets/core/immediate_gate_state.mjs"),
    include_str!("assets/core/gate_live.mjs"),
    include_str!("assets/core/immediate_reset.mjs"),
    include_str!("assets/registration/immediate_policy.mjs"),
    include_str!("assets/core/admit_host.mjs"),
);
pub(super) const STAGED_BROKER_HELPERS: &str = concat!(
    include_str!("assets/core/mount_broker_helpers.mjs"),
    include_str!("assets/core/gate_live.mjs"),
    include_str!("assets/core/admit_host.mjs"),
);

pub(super) const MOUNT_BROKER_INIT_RELAYS: &str =
    include_str!("assets/core/mount_broker_init_relays.mjs");

pub(super) const CSR_BROKER_HELPERS: &str = concat!(
    include_str!("assets/core/mount_broker_helpers.mjs"),
    include_str!("assets/core/admit_host.mjs"),
);

pub(super) const MOUNT_LISTENERS: &str = concat!(
    include_str!("assets/core/composition.mjs"),
    include_str!("assets/core/stage_listeners.mjs"),
    include_str!("assets/core/mount_listeners.mjs"),
);
pub(super) const CSR_LISTENERS: &str = concat!(
    include_str!("assets/core/composition.mjs"),
    include_str!("assets/core/csr_listeners.mjs"),
    include_str!("assets/core/mount_listeners.mjs"),
);

pub(super) const IMMEDIATE_DELIVERY: &str = include_str!("assets/core/immediate_delivery.mjs");

pub(super) const MOUNT_JSON_EVENTS: &str = include_str!("assets/core/mount_json_events.mjs");

pub(super) const MOUNT_DOM_HELPERS: &str = concat!(
    include_str!("assets/core/mount_dom_helpers.mjs"),
    include_str!("assets/core/immediate_layout.mjs"),
    include_str!("assets/core/immediate_slots.mjs"),
    include_str!("assets/core/declared_surfaces.mjs"),
    include_str!("assets/core/live_surfaces.mjs"),
    include_str!("assets/core/immediate_surface_end.mjs"),
    include_str!("assets/core/control_helpers.mjs"),
    include_str!("assets/core/immediate_style.mjs"),
    include_str!("assets/core/images.mjs"),
    include_str!("assets/core/immediate_controls.mjs"),
);
pub(super) const STAGED_DOM_HELPERS: &str = concat!(
    include_str!("assets/core/mount_dom_helpers.mjs"),
    include_str!("assets/staged/layout.mjs"),
    include_str!("assets/staged/slots.mjs"),
    include_str!("assets/core/live_surfaces.mjs"),
    include_str!("assets/staged/surface_end.mjs"),
    include_str!("assets/core/control_helpers.mjs"),
    include_str!("assets/staged/style.mjs"),
    include_str!("assets/core/images.mjs"),
    include_str!("assets/staged/controls.mjs"),
);
pub(super) const NAMED_SLOTS: &str = include_str!("assets/staged/named_slots.mjs");

pub(super) const LAZY_GLOBALS: &str = include_str!("assets/core/lazy_globals.mjs");

pub(super) const MOUNT_LAZY: &str = concat!(
    include_str!("assets/core/mount_lazy.mjs"),
    include_str!("assets/core/mount_lazy_keys_immediate.mjs"),
    include_str!("assets/core/lazy_pending.mjs"),
    include_str!("assets/core/lazy_loader_immediate.mjs"),
    include_str!("assets/core/mount_lazy_drag_before.mjs"),
    include_str!("assets/core/mount_lazy_drag_immediate.mjs"),
    include_str!("assets/core/mount_lazy_view_before.mjs"),
    include_str!("assets/core/mount_lazy_view_immediate.mjs"),
    include_str!("assets/core/mount_lazy_tail.mjs"),
);
pub(super) const STAGED_MOUNT_LAZY: &str = concat!(
    include_str!("assets/core/mount_lazy.mjs"),
    include_str!("assets/core/mount_lazy_keys_staged.mjs"),
    include_str!("assets/core/lazy_pending.mjs"),
    include_str!("assets/core/lazy_loader_staged.mjs"),
    include_str!("assets/core/mount_lazy_drag_before.mjs"),
    include_str!("assets/core/mount_lazy_drag_staged.mjs"),
    include_str!("assets/core/mount_lazy_view_before.mjs"),
    include_str!("assets/core/mount_lazy_view_staged.mjs"),
    include_str!("assets/core/mount_lazy_tail.mjs"),
);

pub(super) fn staged_lazy() -> &'static str {
    static LAZY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    LAZY.get_or_init(|| {
        let keys: std::collections::BTreeMap<_, _> = super::LAZY_ADAPTER_SPECS
            .iter()
            .map(|s| (s.key, s.feature))
            .collect();
        let mut source = format!(
            include_str!("assets/staged/lazy_features.mjs"),
            features = serde_json::to_string(&keys).expect("static features")
        );
        source.push_str(STAGED_MOUNT_LAZY);
        source
    })
}

// No lazy loader, pending promises or drag session for a static mask.
// A mismatched manifest fails during setup. A late undeclared request
// must still fail visibly instead of falling through to an empty view.
pub(super) const NO_LAZY: &str = include_str!("assets/core/no_lazy.mjs");

pub(super) const NO_LAZY_CONFIG: &str = include_str!("assets/core/no_lazy_config.mjs");

pub(super) const MOUNT_HOST_VIEW_OPEN: &str = concat!(
    include_str!("../../web/move_child.mjs"),
    include_str!("assets/core/mount_host_view_open.mjs")
);

pub(super) const MOUNT_POPOVERS: &str = include_str!("assets/core/mount_popovers.mjs");

pub(super) const MOUNT_DISPATCH_AND_RELAYS_PER_ACTOR: &str =
    include_str!("assets/core/mount_dispatch_and_relays_per_actor.mjs");

pub(super) const MOUNT_APPLY_FRAME_OPEN_HEAD: &str =
    include_str!("assets/core/mount_apply_frame_open_head.mjs");

pub(super) const MOUNT_APPLY_FRAME_HYDRATE_MISMATCH: &str =
    include_str!("assets/core/mount_apply_frame_hydrate_mismatch.mjs");

pub(super) const MOUNT_APPLY_FRAME_OPEN: &str =
    include_str!("assets/core/mount_apply_frame_open.mjs");

pub(super) const MOUNT_APPLY_SET_ATTR_ELSE: &str =
    include_str!("assets/core/mount_apply_set_attr_else.mjs");

pub(super) const MOUNT_APPLY_REMOVE_ATTR_PREFIX: &str =
    include_str!("assets/core/mount_apply_remove_attr_prefix.mjs");

pub(super) const MOUNT_APPLY_BEFORE_BIND_OPS: &str =
    include_str!("assets/core/mount_apply_before_bind_ops.mjs");

pub(super) const MOUNT_APPLY_AFTER_BIND_OPS_PREFIX: &str =
    include_str!("assets/core/mount_apply_after_bind_ops_prefix.mjs");

pub(super) const MOUNT_APPLY_EFFECTS_PER_ACTOR: &str =
    include_str!("assets/core/mount_apply_effects_per_actor.mjs");

pub(super) const MOUNT_APPLY_TELEMETRY_AND_DISPATCH: &str =
    include_str!("assets/core/mount_apply_telemetry_and_dispatch.mjs");

pub(super) const MOUNT_APPLY_RETURN_AND_WIRE: &str =
    include_str!("assets/core/mount_apply_return_and_wire.mjs");

pub(super) const MOUNT_WIRE: &str = include_str!("assets/core/mount_wire.mjs");

pub(super) const MOUNT_HOST_OP_OPEN: &str = include_str!("assets/core/mount_host_op_open.mjs");

pub(super) const MOUNT_RUN_EFFECT_OPEN: &str =
    include_str!("assets/core/mount_run_effect_open.mjs");

pub(super) const MOUNT_RUN_EFFECT_MID: &str = include_str!("assets/core/mount_run_effect_mid.mjs");

pub(super) const MOUNT_RUN_EFFECT_RELAY_DISPATCH: &str =
    include_str!("assets/core/mount_run_effect_relay_dispatch.mjs");

pub(super) const MOUNT_RUN_EFFECT_HOST_OP: &str =
    include_str!("assets/core/mount_run_effect_host_op.mjs");

pub(super) const MOUNT_RUN_EFFECT_CLOSE: &str =
    include_str!("assets/core/mount_run_effect_close.mjs");

pub(super) const AMBIENT_PROBE: &str = include_str!("assets/core/ambient_probe.mjs");

pub(super) const MOUNT_PROBES: &str = include_str!("assets/core/mount_probes.mjs");

pub(super) const IMMEDIATE_BIND: &str = include_str!("assets/core/immediate_bind.mjs");

pub(super) const MOUNT_BOOT_HELPERS_PER_ACTOR: &str = concat!(
    include_str!("assets/core/mount_boot_helpers_per_actor.mjs"),
    include_str!("assets/core/immediate_prefix.mjs"),
    include_str!("assets/core/mount_layout.mjs"),
);
pub(super) const STAGED_BOOT: &str = concat!(
    include_str!("assets/core/mount_boot_helpers_per_actor.mjs"),
    include_str!("assets/staged/prefix.mjs"),
    include_str!("assets/core/mount_layout.mjs"),
);
