//! Read-only DOM observations and replay orchestration for the staged host.
//! Bind arguments are decoded by the generated command codec.

pub(super) const DOM: &str = include_str!("assets/staged_hydration/dom.mjs");

pub(super) const RECOVERY: &str = include_str!("assets/staged_hydration/recovery.mjs");

pub(super) const FLOW: &str = include_str!("assets/staged_hydration/flow.mjs");
