//! Whole startup functions. A shell without network drivers rejects grants
//! before this code runs. It still performs every broker admission with
//! empty transport and replay tables. Both paths register host ops alike.

pub(super) const LOCAL: &str = include_str!("assets/registration/local.mjs");

pub(super) const NETWORK: &str = include_str!("assets/registration/network.mjs");

pub(super) const TABLES: &str = include_str!("assets/registration/tables.mjs");
pub(super) const NETWORK_HOST: &str = concat!(
    include_str!("assets/registration/staged_host.mjs"),
    include_str!("assets/registration/install.mjs"),
);

pub(super) const COMMON: &str = concat!(
    include_str!("assets/registration/common.mjs"),
    include_str!("assets/registration/immediate_host.mjs"),
    include_str!("assets/registration/install.mjs"),
);
pub(super) const STAGED: &str = concat!(
    include_str!("assets/registration/common.mjs"),
    include_str!("assets/registration/staged_host.mjs"),
    include_str!("assets/registration/install.mjs"),
);
