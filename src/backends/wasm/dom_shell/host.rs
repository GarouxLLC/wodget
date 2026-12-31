//! The candidate is emitted only on explicit request by the Rust browser harness.
//! All DOM commands use the shared operand schema. This code never reads WFRM.

use std::fmt::Write;
use wodget_dom_vocab::host::*;

pub fn emit() -> String {
    let mut out = codec();
    out.push_str(FIXTURE);
    out
}

pub(super) fn codec() -> String {
    let mut cases = String::new();
    for &op in RANGED_COMMANDS {
        let fields = COMMANDS[usize::from(op)]
            .strip_suffix('s')
            .expect("range requires a final string");
        command(
            &mut cases,
            u16::from(op) | TEXT_REF,
            op,
            fields,
            include_str!("assets/host/text_range.mjs"),
        );
    }
    for (tag, fields) in COMMANDS.iter().enumerate() {
        command(&mut cases, tag as u16, tag as u8, fields, "");
    }
    format!(
        include_str!("assets/host/codec.mjs"),
        cases = cases,
        bridge = BRIDGE,
        VERSION = VERSION,
        BIND = BIND,
        PREPARE = PREPARE,
        FINISH = FINISH,
        DISPOSE = DISPOSE,
        BOUND = BOUND,
        APPLY = APPLY,
        WORK = WORK,
        RETIRE = RETIRE,
        CLEANUP = CLEANUP,
        OBSERVE = OBSERVE,
        ORDERED = ORDERED,
        NESTED_INPUT = NESTED_INPUT,
        CHECK_EDITS = CHECK_EDITS,
        INDEX_REPLAY = INDEX_REPLAY,
        READ_REPLAY = READ_REPLAY,
        CONTROL = CONTROL,
        CAPABILITY_PLAN = CAPABILITY_PLAN,
        DATA_CREDIT = DATA_CREDIT,
        DOM_INPUT = DOM_INPUT,
        DOM_PREFIX = DOM_PREFIX,
        CREDENTIAL_ERROR = CREDENTIAL_ERROR,
        FETCH_TABLES = FETCH_TABLES,
        LAYOUT = LAYOUT,
        STYLE = STYLE,
        ASSET = ASSET,
        FAULT_SCOPE = FAULT_SCOPE,
        EDIT_ORDER = EDIT_ORDER,
        RECOVER_SCOPE = RECOVER_SCOPE,
        ACTOR_PLAN = ACTOR_PLAN,
        VIEW = VIEW,
        NETWORK_PLAN = NETWORK_PLAN,
        PROVIDER_RESULT = PROVIDER_RESULT,
        PROVIDER_FAILURE = PROVIDER_FAILURE,
        REQUEST_EXCEPTION = REQUEST_EXCEPTION,
        COUNTDOWN = COUNTDOWN,
        ONCE_DELAY = ONCE_DELAY,
        CLOCK_INTERVAL = CLOCK_INTERVAL,
        SHORTCUT = SHORTCUT,
        VISIBILITY = VISIBILITY,
        INTERSECTION = INTERSECTION,
        SERVICE = SERVICE,
        ROUTE_PARSE = ROUTE_PARSE,
        ROUTE_FORMAT = ROUTE_FORMAT,
        EXTERNAL_URL = EXTERNAL_URL,
        PREFERENCE = PREFERENCE,
        ACTIVATION = ACTIVATION,
        ACTIVATION_FAILURE = ACTIVATION_FAILURE,
        CONTROL_FORM = CONTROL_FORM,
        CONTROL_DRAFT = CONTROL_DRAFT,
        CONTROL_SELECT = CONTROL_SELECT,
        CONTROL_RANGE = CONTROL_RANGE,
        VALIDITY_FLAGS = serde_json::to_string(&VALIDITY_FLAGS).expect("static names"),
        MAX_EDIT_ROWS = MAX_EDIT_ROWS,
        MAX_EDIT_BYTES = MAX_EDIT_BYTES,
        OBSERVE_TIMER = OBSERVE_TIMER,
        EFFECT_COUNTS = EFFECT_COUNTS,
        STALE = STALE,
        HOST_VALUE = HOST_VALUE,
        HOST_FAILURE = HOST_FAILURE,
        HOST_LIVE = HOST_LIVE,
        NEXT_RELAY = NEXT_RELAY,
        PREPARE_STORE = PREPARE_STORE,
        PREPARE_INVALIDATION = PREPARE_INVALIDATION,
        PREPARE_EFFECT = PREPARE_EFFECT,
        DELIVERY_RESULT = DELIVERY_RESULT,
        HOST_SEND = HOST_SEND,
        HOST_REFUSED = HOST_REFUSED,
        HOST_COMPLETE = HOST_COMPLETE,
        HOST_BODY = HOST_BODY,
        BUFFER_PACKET = BUFFER_PACKET,
        HOST_EVALUATE = HOST_EVALUATE,
        HOST_MATCH = HOST_MATCH,
        HOST_STREAM_START = HOST_STREAM_START,
        STRICT = STRICT,
        ADOPT = ADOPT,
        EARLY_SLOTS = EARLY_SLOTS,
        EARLY_SWAP = EARLY_SWAP,
        INSPECT = INSPECT,
        REJECT = REJECT,
        PREPARE_INSPECT = PREPARE_INSPECT,
        PREPARE_REPLAY = PREPARE_REPLAY,
        MATCH_REPLAY = MATCH_REPLAY,
        MATCH_STORES = MATCH_STORES,
        RELEASE_HELD = RELEASE_HELD,
        REPLACE_ACTOR = REPLACE_ACTOR,
        SEED_SNAPSHOT = SEED_SNAPSHOT,
        RESTORE_SNAPSHOTS = RESTORE_SNAPSHOTS,
        CHECK_SWAP = CHECK_SWAP,
        PLAN_REPLAY = PLAN_REPLAY,
        MAX_REPLAY_STEPS = MAX_REPLAY_STEPS,
        RESPONSE_VALUE = RESPONSE_VALUE,
        RESPONSE_FAILED = RESPONSE_FAILED,
        RESPONSE_END = RESPONSE_END,
        RESPONSE_MISMATCH = RESPONSE_MISMATCH,
        RESPONSE_UNKNOWN = RESPONSE_UNKNOWN,
        DRIVER_DENIED = DRIVER_DENIED,
    )
}

fn command(out: &mut String, tag: u16, op: u8, fields: &str, tail: &str) {
    if tag & DESCRIPTOR == 0 && matches!(op, 4 | 5 | 7) {
        let extended = format!("{}{}", tail, include_str!("assets/host/attribute.mjs"));
        command(out, tag | DESCRIPTOR, op, fields, &extended);
    }
    let mut reads = String::new();
    for field in fields.chars() {
        write!(
            reads,
            include_str!("assets/host/operand.mjs"),
            field = field
        )
        .unwrap();
    }
    write!(
        out,
        include_str!("assets/host/command.mjs"),
        tag = tag,
        op = op,
        reads = reads,
        tail = tail
    )
    .unwrap();
}

const BRIDGE: &str = include_str!("assets/host/bridge.mjs");
pub(super) const HYDRATION: &str = include_str!("assets/host/hydration.mjs");
pub(super) const NETWORK: &str = include_str!("assets/host/network.mjs");

const FIXTURE: &str = include_str!("assets/host/fixture.mjs");
