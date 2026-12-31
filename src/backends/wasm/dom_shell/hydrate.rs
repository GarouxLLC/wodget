//! In-place SSR hydration opcodes (`OP_BIND_ROOT = 14`, `OP_BIND_NODE = 15`),
//! canonical DOM reconciliation for HTML5 implicit `<tbody>`, boundary replay
//! keyed by deterministic `effect_id` in server completion order, shared
//! pre-hydration edit journal replay, and mismatch fallback (`has_hydration`).

pub(super) const TOP_LEVEL_HYDRATE: &str = concat!(
    include_str!("assets/hydrate/top_level_hydrate.mjs"),
    include_str!("assets/hydrate/immediate_class.mjs"),
    include_str!("assets/hydrate/early_adoption.mjs"),
    include_str!("assets/hydrate/install_journal.mjs"),
);
pub(super) const STAGED_HYDRATE: &str = concat!(
    include_str!("assets/hydrate/top_level_hydrate.mjs"),
    include_str!("assets/hydrate/serialize_subtree.mjs"),
    include_str!("assets/staged_hydration/early_adoption.mjs"),
    include_str!("assets/hydrate/install_journal.mjs"),
);

pub(super) const APPLY_BIND_OPS: &str = include_str!("assets/hydrate/apply_bind_ops.mjs");

pub(super) const MOUNT_HYDRATE_OPEN: &str = concat!(
    include_str!("assets/hydrate/mount_hydrate_open.mjs"),
    include_str!("assets/hydrate/immediate_call.mjs"),
    include_str!("assets/hydrate/immediate_effect_admission.mjs"),
    include_str!("assets/hydrate/immediate_store_admission.mjs"),
    include_str!("assets/hydrate/adoption.mjs"),
    include_str!("assets/hydrate/serialize_subtree.mjs"),
);

pub(super) const STAGED_OPEN: &str = include_str!("assets/hydrate/mount_hydrate_open.mjs");

pub(super) const IMMEDIATE_ADOPT: &str = include_str!("assets/hydrate/immediate_adopt.mjs");

pub(super) const MOUNT_REPLAY: &str = concat!(
    include_str!("assets/hydrate/mount_replay.mjs"),
    include_str!("assets/hydrate/immediate_swap_registration.mjs"),
    include_str!("assets/hydrate/flush_swaps.mjs"),
    include_str!("assets/hydrate/immediate_script_rules.mjs"),
    include_str!("assets/hydrate/clear_scripts.mjs"),
    include_str!("assets/hydrate/immediate_delivery.mjs"),
);

pub(super) const STAGED_REPLAY: &str = concat!(
    include_str!("assets/hydrate/mount_replay.mjs"),
    include_str!("assets/staged_hydration/swap_registration.mjs"),
    include_str!("assets/hydrate/flush_swaps.mjs"),
    include_str!("assets/hydrate/clear_scripts.mjs"),
);

pub(super) const RECOVERY: &str = concat!(
    include_str!("assets/hydrate/reset_slot.mjs"),
    include_str!("assets/hydrate/recovery.mjs"),
    include_str!("assets/hydrate/immediate_store_delivery.mjs"),
    include_str!("assets/hydrate/reset.mjs"),
);
pub(super) const STAGED_RECOVERY: &str = concat!(
    include_str!("assets/hydrate/reset_slot.mjs"),
    include_str!("assets/staged_hydration/scripts.mjs"),
    include_str!("assets/hydrate/reset.mjs"),
);

pub(super) const IMMEDIATE_REPLAY: &str = include_str!("assets/hydrate/immediate_replay.mjs");

pub(super) const MOUNT_HYDRATE_PER_ACTOR: &str =
    include_str!("assets/hydrate/mount_hydrate_per_actor.mjs");

pub(super) const FALLBACK: &str = include_str!("assets/hydrate/fallback.mjs");

#[cfg(test)]
#[path = "receipt_tests.rs"]
mod receipt_tests;

pub(super) const MOUNT_HYDRATE_TAIL: &str = include_str!("assets/hydrate/mount_hydrate_tail.mjs");
