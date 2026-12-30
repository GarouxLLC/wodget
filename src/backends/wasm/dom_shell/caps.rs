//! Injected WASM capability (`has_wasm_caps`), injected JS capability (`has_js_caps`),
//! and direct brokered fetch chunks.

pub(super) const TOP_LEVEL_SHA256: &str = include_str!("assets/caps/top_level_sha256.mjs");

pub(super) const TOP_LEVEL_WASM_CAPS: &str = include_str!("assets/caps/top_level_wasm_caps.mjs");

pub(super) const TOP_LEVEL_JS_CAPS: &str = include_str!("assets/caps/top_level_js_caps.mjs");

pub(super) const MOUNT_WASM_CAPS: &str = include_str!("assets/caps/mount_wasm_caps.mjs");

pub(super) const MOUNT_JS_CAPS: &str = concat!(
    include_str!("assets/caps/check_data.mjs"),
    include_str!("assets/caps/mount_js_caps.mjs"),
);
pub(super) const STAGED_JS_CAPS: &str = concat!(
    include_str!("assets/caps/check_data.mjs"),
    include_str!("assets/staged/trusted.mjs"),
);

pub(super) const MOUNT_NETWORK_UTILS: &str = include_str!("assets/caps/mount_network_utils.mjs");

pub(super) const IMMEDIATE_EVALUATOR: &str = include_str!("assets/caps/immediate_evaluator.mjs");

pub(super) const MOUNT_DIRECT_BROKER_FETCH: &str =
    include_str!("assets/caps/mount_direct_broker_fetch.mjs");

pub(super) const IMMEDIATE_RESPONSE: &str = include_str!("assets/caps/immediate_response.mjs");

pub(super) const MOUNT_STREAM_START: &str = include_str!("assets/caps/mount_stream_start.mjs");

pub(super) const IMMEDIATE_CONFIRM: &str = include_str!("assets/caps/immediate_confirm.mjs");

pub(super) const MOUNT_RESPONSE_FORMATS: &str =
    include_str!("assets/caps/mount_response_formats.mjs");
pub(super) const IMMEDIATE_COMPLETE: &str = include_str!("assets/caps/immediate_complete.mjs");
pub(super) const MOUNT_RESPONSE: &str = include_str!("assets/caps/mount_response.mjs");

pub(super) const IMMEDIATE_STREAM: &str = include_str!("assets/caps/immediate_stream.mjs");
