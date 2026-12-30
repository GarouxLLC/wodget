//! Isolated module resolution and startup. Validation finishes before IO.
//! Slot installation is scoped to the current mount.
// Only the pre-WHST loader accepts a manifest predating actor_isolation.
pub(super) const IMMEDIATE_ISOLATION: &str = include_str!("assets/loader/immediate_isolation.mjs");

pub(super) const STAGED_ISOLATION: &str = include_str!("assets/loader/staged_isolation.mjs");

pub(super) const IMMEDIATE_VALIDATE_ISOLATION: &str =
    include_str!("assets/loader/immediate_validate_isolation.mjs");

pub(super) const OVERRIDES: &str = include_str!("assets/loader/overrides.mjs");

pub(super) const IMMEDIATE_PLAN: &str = include_str!("assets/loader/immediate_plan.mjs");

pub(super) const STATE: &str = include_str!("assets/loader/state.mjs");

pub(super) const IMMEDIATE_LOAD: &str = include_str!("assets/loader/immediate_load.mjs");

pub(super) const INSTANTIATE: &str = include_str!("assets/loader/instantiate.mjs");

pub(super) const IMMEDIATE_VALIDATE: &str = include_str!("assets/loader/immediate_validate.mjs");

pub(super) const CONFIG: &str = concat!(
    include_str!("assets/loader/config.mjs"),
    include_str!("assets/loader/immediate_config.mjs"),
    include_str!("assets/loader/validate_config.mjs"),
    include_str!("assets/loader/immediate_wir.mjs"),
);
pub(super) const STAGED_CONFIG: &str = concat!(
    include_str!("assets/loader/config.mjs"),
    include_str!("assets/loader/staged_config.mjs"),
    include_str!("assets/loader/validate_config.mjs"),
);
// WHST has one loader contract. Plan all sources, including overrides, before
// starting any fetch. Only immutable inputs with matching pins can share work.
pub(super) const PINNED: &str = include_str!("assets/loader/pinned.mjs");

pub(super) const VALIDATE_PINNED: &str = include_str!("assets/loader/validate_pinned.mjs");

pub(super) const BIND_PINNED: &str = include_str!("assets/loader/bind_pinned.mjs");
