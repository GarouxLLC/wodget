//! Isolated staged CSR execution. The shared loader and actual browser
//! primitives remain in core.rs until the previous emitter is retired.

pub(super) const SESSION: &str = include_str!("assets/staged/session.mjs");

pub(super) const NETWORK: &str = include_str!("assets/staged/network.mjs");

pub(super) const EFFECTS: &str = include_str!("assets/staged/effects.mjs");

pub(super) const RELAYS: &str = include_str!("assets/staged/relays.mjs");

pub(super) const APPLY: &str = include_str!("assets/staged/apply.mjs");
