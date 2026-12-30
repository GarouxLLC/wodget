//! Injected WASM capability (`has_wasm_caps`), injected JS capability (`has_js_caps`),
//! and direct brokered fetch chunks.

pub(super) const TOP_LEVEL_SHA256: &str = include_str!("assets/caps/top_level_sha256.mjs");

pub(super) const TOP_LEVEL_WASM_CAPS: &str = include_str!("assets/caps/top_level_wasm_caps.mjs");

pub(super) const TOP_LEVEL_JS_CAPS: &str = concat!(
    include_str!("assets/caps/top_level_js_caps.mjs"),
    include_str!("assets/caps/immediate_snapshot.mjs"),
    include_str!("assets/caps/check_properties.mjs"),
);
pub(super) const STAGED_JS_DATA: &str = concat!(
    include_str!("assets/caps/top_level_js_caps.mjs"),
    include_str!("assets/staged/snapshot.mjs"),
    include_str!("assets/caps/check_properties.mjs"),
);

pub(super) const MOUNT_WASM_CAPS: &str = concat!(
    include_str!("assets/caps/capability_state.mjs"),
    include_str!("assets/caps/mount_wasm_caps.mjs"),
    include_str!("assets/caps/canonical_request.mjs"),
    include_str!("assets/caps/immediate_resolve.mjs"),
    include_str!("assets/caps/preload_pins.mjs"),
    include_str!("assets/caps/immediate_wasm_call.mjs"),
    include_str!("assets/caps/wasm_start.mjs"),
    include_str!("assets/caps/immediate_wasm_dispatch.mjs"),
);
pub(super) const STAGED_WASM_CAPS: &str = concat!(
    include_str!("assets/caps/capability_state.mjs"),
    include_str!("assets/staged/resolve_pin.mjs"),
    include_str!("assets/caps/canonical_request.mjs"),
    include_str!("assets/caps/preload_pins.mjs"),
    include_str!("assets/caps/wasm_start.mjs"),
    include_str!("assets/staged/confined.mjs"),
    include_str!("assets/staged/confined_stream.mjs"),
);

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
pub(super) const IMMEDIATE_FAILURE: &str = include_str!("assets/caps/immediate_failure.mjs");

pub(super) const IMMEDIATE_RESPONSE: &str = include_str!("assets/caps/immediate_response.mjs");

pub(super) const MOUNT_STREAM_START: &str = include_str!("assets/caps/mount_stream_start.mjs");

pub(super) const IMMEDIATE_CONFIRM: &str = include_str!("assets/caps/immediate_confirm.mjs");

pub(super) const MOUNT_RESPONSE_FORMATS: &str =
    include_str!("assets/caps/mount_response_formats.mjs");
pub(super) const IMMEDIATE_COMPLETE: &str = include_str!("assets/caps/immediate_complete.mjs");
pub(super) const IMMEDIATE_HTTP: &str = include_str!("assets/caps/immediate_http.mjs");
pub(super) const MOUNT_RESPONSE: &str = concat!(
    include_str!("assets/caps/immediate_response_default.mjs"),
    include_str!("assets/caps/mount_response.mjs"),
    include_str!("assets/caps/immediate_response_limits.mjs"),
    include_str!("assets/caps/response_headers.mjs"),
    include_str!("assets/caps/immediate_request_budget.mjs"),
    include_str!("assets/caps/immediate_credential_tokens.mjs"),
    include_str!("assets/caps/credential_origin.mjs"),
    include_str!("assets/caps/immediate_declarations.mjs"),
    include_str!("assets/caps/credential_fixed.mjs"),
    include_str!("assets/caps/credential_mask.mjs"),
    include_str!("assets/caps/credential_errors.mjs"),
    include_str!("assets/caps/credential_wire.mjs"),
    include_str!("assets/caps/credential_mapping.mjs"),
    include_str!("assets/caps/credential_end.mjs"),
    include_str!("assets/caps/immediate_credentials.mjs"),
    include_str!("assets/caps/immediate_readers.mjs"),
    include_str!("assets/caps/direct_request.mjs"),
    include_str!("assets/caps/immediate_direct.mjs"),
);
pub(super) const STAGED_RESPONSE: &str = concat!(
    include_str!("assets/caps/mount_response.mjs"),
    include_str!("assets/caps/response_headers.mjs"),
    include_str!("assets/staged/request_budget.mjs"),
    include_str!("assets/caps/credential_origin.mjs"),
    include_str!("assets/caps/credential_mask.mjs"),
    include_str!("assets/caps/credential_wire.mjs"),
    include_str!("assets/staged/credential_mapping.mjs"),
    include_str!("assets/caps/credential_end.mjs"),
    include_str!("assets/staged/credentials.mjs"),
    include_str!("assets/caps/direct_request.mjs"),
    include_str!("assets/staged/packets.mjs"),
    include_str!("assets/staged/one_shot.mjs"),
    include_str!("assets/staged/direct.mjs"),
);

pub(super) fn staged_http() -> String {
    let entries: Vec<_> = (100..=599)
        .filter_map(|status| {
            wodget_dom_vocab::host::http_refusal(status).map(|code| (status, code))
        })
        .collect();
    format!(
        include_str!("assets/staged/http.mjs"),
        CAP_PACKET = wodget_dom_vocab::host::CAP_PACKET,
        CAP_NEXT = wodget_dom_vocab::host::CAP_NEXT,
        CAP_EOF = wodget_dom_vocab::host::CAP_EOF,
        CAP_ITEM = wodget_dom_vocab::host::CAP_ITEM,
        CAP_END = wodget_dom_vocab::host::CAP_END,
        CAP_UNREAD = wodget_dom_vocab::host::CAP_UNREAD,
        CAP_CARDINALITY = wodget_dom_vocab::host::CAP_CARDINALITY,
        entries = serde_json::to_string(&entries).expect("static HTTP refusal codes")
    )
}

pub(super) const IMMEDIATE_STREAM: &str = include_str!("assets/caps/immediate_stream.mjs");
