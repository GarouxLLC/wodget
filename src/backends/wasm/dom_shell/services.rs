//! Browser service host adapters: clipboard/print/external_open (`has_clipboard_print`)
//! and preferences/session (`has_preferences_session`).

pub(super) const TOP_LEVEL_EXTERNAL_URL: &str =
    include_str!("assets/services/top_level_external_url.mjs");

pub(super) const TOP_LEVEL_SERVICE_REPLIES: &str =
    include_str!("assets/services/top_level_service_replies.mjs");

pub(super) const MOUNT_CLIPBOARD_PRINT_HELPERS: &str = concat!(
    include_str!("assets/services/mount_clipboard_print_helpers.mjs"),
    include_str!("assets/services/external_links.mjs"),
);
pub(super) const STAGED_ACTIVATION: &str = concat!(
    include_str!("assets/staged/activation.mjs"),
    include_str!("assets/services/external_links.mjs"),
);

pub(super) const HOST_OP_CLIPBOARD_PRINT: &str =
    include_str!("assets/services/host_op_clipboard_print.mjs");

pub(super) const HOST_OP_PREFERENCES_SESSION: &str = concat!(
    include_str!("assets/services/host_op_preferences_session.mjs"),
    include_str!("assets/services/session.mjs"),
);
pub(super) const STAGED_PREFERENCES: &str = concat!(
    include_str!("assets/staged/preferences.mjs"),
    include_str!("assets/services/session.mjs"),
);
