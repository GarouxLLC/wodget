//! Whole startup functions. A shell without network drivers rejects grants
//! before this code runs. It still performs every broker admission with
//! empty transport and replay tables. Both paths register host ops alike.

pub(super) const LOCAL: &str = include_str!("assets/registration/local.mjs");

pub(super) const NETWORK: &str = include_str!("assets/registration/network.mjs");

pub(super) const COMMON: &str = include_str!("assets/registration/common.mjs");
