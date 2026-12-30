//! History, route URL formatting, and navigation-guard adapters (`has_history`).

pub(super) const MOUNT_HISTORY_HELPERS: &str = concat!(
    include_str!("assets/history/mount_history_helpers.mjs"),
    include_str!("assets/history/browser.mjs"),
);
pub(super) const STAGED_HISTORY: &str = concat!(
    include_str!("assets/staged/routes.mjs"),
    include_str!("assets/history/browser.mjs"),
);

pub(super) const MOUNT_HISTORY_PER_ACTOR_HELPERS: &str =
    include_str!("assets/history/mount_history_per_actor_helpers.mjs");

pub(super) const ALLOW_NAV_STUB: &str = include_str!("assets/history/allow_nav_stub.mjs");

pub(super) const HOST_VIEW_NAVIGATION_GUARD: &str =
    include_str!("assets/history/host_view_navigation_guard.mjs");

pub(super) const HOST_OP_HISTORY: &str = include_str!("assets/history/host_op_history.mjs");
