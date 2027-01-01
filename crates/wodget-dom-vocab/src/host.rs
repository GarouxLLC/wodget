//! Candidate browser command schema shared by the Rust broker and JS emitter.
//! u = u32, b = bool byte, y = byte, s = UTF-8, v = tagged property,
//! r = counted vector of release IDs. Order matches the validated patch operands.

pub const VERSION: u16 = 1;

/// Replay permission is derived from an admitted adapter identity. A new
/// compiler adapter needs an explicit decision here before registration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostReplay {
    Never,
    History,
    Session,
}

pub fn host_replay(adapter: &str) -> Option<HostReplay> {
    Some(match adapter {
        "history_watch" => HostReplay::History,
        "session_info" => HostReplay::Session,
        "document_preview" | "document_editor" | "clipboard_write" | "print_page" | "focus"
        | "scroll_to" | "shortcut" | "visibility" | "session_end" | "relative_clock"
        | "navigation_guard" | "external_open" | "preference_read" | "preference_write"
        | "timer_once" | "timer_countdown" | "history_push" | "history_replace"
        | "canvas_points" | "canvas_board" | "force_graph" | "tile_map" => HostReplay::Never,
        _ => return None,
    })
}
pub const MAGIC: [u8; 4] = *b"WHST";
pub const BIND: u16 = 1;
pub const PREPARE: u16 = 2;
pub const FINISH: u16 = 3;
pub const OBSERVE: u16 = 4;
pub const DISPOSE: u16 = 5;
pub const ADOPT: u16 = 6;
/// Register before initialization, then inspect fragments until DOM binding.
/// Neither request publishes a namespace.
pub const EARLY_SLOTS: u16 = 7;
pub const EARLY_SWAP: u16 = 8;
pub const NETWORK_PLAN: u16 = 9;
pub const FETCH_TABLES: u16 = 11;
pub const CAPABILITY_PLAN: u16 = 12;
pub const ORDERED: u16 = 13;
pub const DESCRIPTOR: u16 = 0x200;

pub const BOUND: u16 = 101;
pub const APPLY: u16 = 102;
pub const INSPECT: u16 = 103;
pub const WORK: u16 = 104;
pub const RETIRE: u16 = 105;
pub const STALE: u16 = 106;
pub const REJECT: u16 = 107;
pub const CLEANUP: u16 = 108;
/// Resource observations start with tag, u32 opaque handle, then a u64
/// ordinal starting at one on release. The event payload follows this prefix.
pub const OBSERVE_TIMER: u8 = 1;
pub const EFFECT_COUNTS: u8 = 2;
pub const HOST_VALUE: u8 = 3;
pub const HOST_FAILURE: u8 = 4;
pub const HOST_LIVE: u8 = 5;
pub const HOST_SEND: u8 = 7;
pub const HOST_REFUSED: u8 = 8;
pub const HOST_COMPLETE: u8 = 9;
pub const MATCH_REPLAY: u8 = 12;
/// Admit the exact actor input for the next planned batch of store updates.
pub const MATCH_STORES: u8 = 21;
/// Synchronous listener observation while applying a ticket, before FINISH.
pub const NESTED_INPUT: u8 = 22;
/// Strict hydration edit snapshot before/after confirmation and after preload.
pub const CHECK_EDITS: u8 = 23;
pub const INDEX_REPLAY: u8 = 24;
pub const READ_REPLAY: u8 = 25;
pub const CONTROL: u8 = 26;
pub const DATA_CREDIT: u8 = 40;
pub const DOM_INPUT: u8 = 41;
pub const DOM_PREFIX: u8 = 42;
pub const CREDENTIAL_ERROR: u8 = 39;
pub const LAYOUT: u8 = 34;
pub const STYLE: u8 = 35;
pub const ASSET: u8 = 36;
pub const FAULT_SCOPE: u8 = 37;
pub const EDIT_ORDER: u8 = 32;
pub const RECOVER_SCOPE: u8 = 33;
pub const ACTOR_PLAN: u16 = 10;
/// Required function observations in ACTOR_PLAN order. Zero is unconditional.
pub const ACTOR_EXPORTS: &[(&str, u32)] = &[
    ("actor_abi_version", 0),
    ("actor_capabilities_flags", 0),
    ("actor_input_ptr", 0),
    ("actor_output_ptr", 0),
    ("actor_output_len", 0),
    ("actor_mount", 0),
    ("actor_dispatch_event", 0),
    ("actor_deliver_response", 0),
    ("actor_deliver_error", 0),
    ("actor_load_program", 1),
    ("actor_hydrate", 4),
    ("actor_hydrate_prepare", 4),
    ("actor_bind_isolated_actor", 16),
    ("actor_deliver_store_update", 16),
    ("actor_deliver_store_update_batch", 16),
    ("actor_deliver_invalidation", 16),
];
pub const VIEW: u8 = 31;
pub const PROVIDER_RESULT: u8 = 28;
pub const PROVIDER_FAILURE: u8 = 29;
pub const REQUEST_EXCEPTION: u8 = 30;
pub const COUNTDOWN: u8 = 7;
pub const ONCE_DELAY: u8 = 8;
pub const CLOCK_INTERVAL: u8 = 9;
pub const SHORTCUT: u8 = 10;
pub const VISIBILITY: u8 = 11;
pub const INTERSECTION: u8 = 12;
pub const SERVICE: u8 = 27;
pub const ROUTE_PARSE: u8 = 1;
pub const ROUTE_FORMAT: u8 = 2;
pub const EXTERNAL_URL: u8 = 3;
pub const PREFERENCE: u8 = 4;
pub const ACTIVATION: u8 = 5;
pub const ACTIVATION_FAILURE: u8 = 6;
pub const CONTROL_FORM: u8 = 1;
pub const CONTROL_DRAFT: u8 = 2;
pub const CONTROL_SELECT: u8 = 3;
pub const CONTROL_RANGE: u8 = 4;
pub const VALIDITY_FLAGS: [&str; 9] = [
    "valueMissing",
    "typeMismatch",
    "tooLong",
    "tooShort",
    "rangeUnderflow",
    "rangeOverflow",
    "stepMismatch",
    "badInput",
    "customError",
];
pub const MAX_EDIT_ROWS: u32 = 256;
pub const MAX_EDIT_BYTES: u32 = 65536;
pub const RELEASE_HELD: u8 = 13;
pub const REPLACE_ACTOR: u8 = 14;
pub const SEED_SNAPSHOT: u8 = 15;
pub const RESTORE_SNAPSHOTS: u8 = 16;
pub const CHECK_SWAP: u8 = 17;
pub const PREPARE_INSPECT: u8 = 1;
pub const PREPARE_REPLAY: u8 = 2;
pub const PLAN_REPLAY: u8 = 3;
/// A relay-produced frame includes the issued cursor before the WFRM.
pub const PREPARE_STORE: u8 = 4;
pub const PREPARE_INVALIDATION: u8 = 5;
/// A timer, host value, failure or EOF grants one bound actor call.
/// Its reply carries the cursor returned by Observe before the WFRM.
pub const PREPARE_EFFECT: u8 = 6;
/// For an empty result, actor error, or trap, carry mode, binding, cursor, outcome.
pub const DELIVERY_RESULT: u8 = 18;
pub const MAX_REPLAY_STEPS: usize = 1024;
pub const STRICT: u8 = 128;
pub const HOST_BODY: u8 = 10;
/// Direct readers send bytes (0) or EOF (1). Confined streams report
/// physical packet length, then request each further slice and report
/// browser EOF and synchronous decoder outcomes separately.
pub const CAP_PACKET: u8 = 2;
pub const CAP_NEXT: u8 = 3;
pub const CAP_EOF: u8 = 4;
pub const CAP_ITEM: u8 = 5;
pub const CAP_END: u8 = 6;
/// Buffered response: dispatch serial, body allowance and native byte length.
pub const BUFFER_PACKET: u8 = 7;
/// Reader stop code for completion before all physical input was consumed.
pub const CAP_UNREAD: u8 = 7;
/// Single-result decoder finished with an item count other than one.
pub const CAP_CARDINALITY: u8 = 8;
/// Evaluate an HTTP observation against the table bound to a live attempt.
pub const HOST_EVALUATE: u8 = 11;
/// Match a later direct or trusted capability completion against that receipt.
pub const HOST_MATCH: u8 = 19;
pub const HOST_STREAM_START: u8 = 20;
/// Neutral tables use their operation kind (0..=2). A Wire v2 table
/// describes only a direct PATCH mutation, with status-only selection.
pub const WIRE_TABLE: u8 = 3;
/// All distinct language statuses, even with a raised compiler row limit.
pub const MAX_WIRE_RESPONSES: usize = 100 + 10;

/// Closed Wire v2 language. A generic HTTP refusal is insufficient.
pub const fn wire_applied(status: u16) -> Option<bool> {
    match status {
        200..=299 => Some(true),
        400 | 401 | 403 | 404 | 409 | 412 | 413 | 415 | 422 | 429 => Some(false),
        _ => None,
    }
}
pub const RESPONSE_VALUE: u8 = 0;
pub const RESPONSE_FAILED: u8 = 1;
pub const RESPONSE_END: u8 = 2;
pub const RESPONSE_MISMATCH: u8 = 3;
pub const RESPONSE_UNKNOWN: u8 = 4;
pub const MAX_EFFECT_ROWS: usize = 65_536;
pub const NEXT_RELAY: u8 = 6;
pub const MAX_DRAIN_ITEMS: usize = 65_536;
pub const MAX_DRAIN_BYTES: usize = 32 * 1024 * 1024;
/// A manifest can name an unavailable driver. Only failure is admissible.
pub const DRIVER_DENIED: u8 = 3;

/// Fallback refusal evidence for HTTP. Neutral rules additionally require
/// the broker's evaluator and wire routes name their own status effects.
/// The compiler projects the same finite map into the staged host.
#[inline]
pub fn http_refusal(status: u16) -> Option<&'static str> {
    match status {
        401 => Some("auth_required"),
        403 => Some("forbidden"),
        404 => Some("not_found"),
        409 => Some("conflict"),
        400 | 405 | 412 | 413 | 415 | 422 | 429 => Some("denied"),
        _ => None,
    }
}

/// Replace a large final string with (byte offset, length) into the
/// host-owned input snapshot. Its lifetime ends at synchronous batch decode.
/// CreateText, SetText, SetAttr and SyncHost have this alternative encoding.
pub const RANGED_COMMANDS: &[u8] = &[2, 3, 4, 13];
pub const TEXT_REF: u16 = 0x100;
pub const MIN_TEXT_REF_BYTES: usize = 1024;

/// A trailing byte after the ordinary or ranged operands on attribute commands.
pub fn attribute(key: &str, value: &str) -> u8 {
    match key {
        "native:range" => 1,
        k if k.starts_with("native:") => 2,
        "style" => 3,
        "src" => 4,
        "indeterminate" => 5 + u8::from(value == "true"),
        "multiple" => 7 + u8::from(matches!(value, "" | "true" | "multiple")),
        "href" => 9,
        "value" => 10,
        "data-drag-source" | "data-drag-target" => 11,
        "data-route-op" | "data-route-arg" => 12,
        "data-external-op" => 13,
        _ => 0,
    }
}

pub const COMMANDS: [&str; 18] = [
    "uus",    // MountRoot
    "usb",    // CreateElement
    "us",     // CreateText
    "us",     // SetText
    "uss",    // SetAttr
    "us",     // RemoveAttr
    "uv",     // SetProp
    "usuy",   // SetEventListener
    "uuu",    // InsertChild
    "ur",     // RemoveNode
    "ubb",    // SyncDialog
    "ub",     // SyncPopover
    "ub",     // FocusNode
    "usus",   // SyncHost
    "uusu",   // BindRoot
    "uuuysu", // BindNode
    "uuss",   // MountSlotRoot
    "uussu",  // BindSlotRoot
];
