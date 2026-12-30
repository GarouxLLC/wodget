//! In-place SSR hydration opcodes (`OP_BIND_ROOT = 14`, `OP_BIND_NODE = 15`),
//! canonical DOM reconciliation for HTML5 implicit `<tbody>`, boundary replay
//! keyed by deterministic `effect_id` in server completion order, shared
//! pre-hydration edit journal replay, and mismatch fallback (`has_hydration`).

pub(super) const TOP_LEVEL_HYDRATE: &str = include_str!("assets/hydrate/top_level_hydrate.mjs");

pub(super) const APPLY_BIND_OPS: &str = include_str!("assets/hydrate/apply_bind_ops.mjs");

pub(super) const MOUNT_HYDRATE_OPEN: &str = include_str!("assets/hydrate/mount_hydrate_open.mjs");

pub(super) const IMMEDIATE_ADOPT: &str = include_str!("assets/hydrate/immediate_adopt.mjs");

pub(super) const MOUNT_REPLAY: &str = include_str!("assets/hydrate/mount_replay.mjs");

pub(super) const RECOVERY: &str = include_str!("assets/hydrate/recovery.mjs");

pub(super) const IMMEDIATE_REPLAY: &str = include_str!("assets/hydrate/immediate_replay.mjs");

pub(super) const MOUNT_HYDRATE_PER_ACTOR: &str =
    include_str!("assets/hydrate/mount_hydrate_per_actor.mjs");

pub(super) const FALLBACK: &str = include_str!("assets/hydrate/fallback.mjs");

#[cfg(test)]
#[path = "receipt_tests.rs"]
mod receipt_tests;

pub(super) const MOUNT_HYDRATE_TAIL: &str = include_str!("assets/hydrate/mount_hydrate_tail.mjs");
