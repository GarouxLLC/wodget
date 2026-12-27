//! Zero-dependency WebAssembly C-ABI security broker wrapping the unmodified
//! Verus-verified `crates/fetch-boundary-checked` and `crates/actor-broker-checked`
//! crates.
//!
//! All binary decoding, session management, and verified mediation live in the
//! `#[forbid(unsafe_code)]` modules `wire`, `broker`, and `unified`. Only the thin
//! `extern "C"` exports below use `#[unsafe(no_mangle)]` for WebAssembly symbol export.

use std::sync::Mutex;

#[forbid(unsafe_code)]
pub mod broker;
#[forbid(unsafe_code)]
pub mod unified;
#[forbid(unsafe_code)]
pub mod wire;

pub use broker::Broker;
pub use unified::{
    RouteStoreWriteBatchInput, RouteStoreWriteBatchItem, RouteStoreWriteBatchOutput,
    RoutedStoreWriteEntry, decode_route_store_write_batch_output,
    try_encode_route_store_write_batch,
};

/// In-process Rust helper calling the exact same Verus-verified atomic
/// store-write batch admission and wire codec as `broker_route_store_write_batch`.
pub fn broker_route_store_write_batch_in_process(
    broker: &mut Broker,
    input: &RouteStoreWriteBatchInput,
) -> Result<RouteStoreWriteBatchOutput, i32> {
    broker.route_store_write_batch(input)
}

static GLOBAL_BROKER: Mutex<Broker> = Mutex::new(Broker::new());

fn with_broker<R>(fallback: R, f: impl FnOnce(&mut Broker) -> R) -> R {
    match GLOBAL_BROKER.try_lock() {
        Ok(mut guard) => f(&mut guard),
        Err(_) => fallback,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn broker_abi_version() -> u32 {
    wire::ABI_VERSION
}

/// Ensures the broker's linear-memory input buffer holds at least `len` bytes
/// (capped at `MAX_INPUT_BYTES` = 1 MiB) and returns its pointer, or `0` on failure.
///
/// Hosts must create their `Uint8Array` view over `exports.memory.buffer` *after*
/// calling `broker_input_ptr`, because growing the buffer may grow WASM memory.
#[unsafe(no_mangle)]
pub extern "C" fn broker_input_ptr(len: u32) -> usize {
    let Ok(len) = usize::try_from(len) else {
        return 0;
    };
    with_broker(0, |broker| match broker.reserve_input(len) {
        Some(ptr) => ptr as usize,
        None => 0,
    })
}

/// Ensures the broker's linear-memory input buffer holds at least `len` bytes
/// for `broker_evaluate_neutral_response` (capped at `MAX_UNIFIED_NEUTRAL_INPUT_BYTES`
/// = 20 MiB so any compiler-admitted 8 MiB provider plan rule plus matching
/// observed headers fits without budget mismatch) and returns its pointer, or
/// `0` on failure.
#[unsafe(no_mangle)]
pub extern "C" fn broker_neutral_input_ptr(len: u32) -> usize {
    let Ok(len) = usize::try_from(len) else {
        return 0;
    };
    with_broker(0, |broker| match broker.reserve_neutral_input(len) {
        Some(ptr) => ptr as usize,
        None => 0,
    })
}

/// Returns the linear-memory pointer to the output bytes written by the last call.
#[unsafe(no_mangle)]
pub extern "C" fn broker_output_ptr() -> usize {
    with_broker(0, |broker| broker.output().as_ptr() as usize)
}

/// Returns the byte length of the output written by the last call.
#[unsafe(no_mangle)]
pub extern "C" fn broker_output_len() -> u32 {
    with_broker(0, |broker| {
        u32::try_from(broker.output().len()).unwrap_or(0)
    })
}

/// Returns the number of steps processed in the active session.
#[unsafe(no_mangle)]
pub extern "C" fn broker_frame_count() -> u32 {
    with_broker(0, |broker| broker.frame_count())
}

/// Resets the active session's verified `Machine` state while retaining policy and plans.
#[unsafe(no_mangle)]
pub extern "C" fn broker_reset() -> i32 {
    with_broker(wire::ERR_REENTRANT, |broker| broker.reset())
}

/// Initializes a new mediation session from `input[..len]`. Returns `0` on success or `< 0`.
#[unsafe(no_mangle)]
pub extern "C" fn broker_init(len: u32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return wire::ERR_BAD_INPUT_LEN;
    };
    with_broker(wire::ERR_REENTRANT, |broker| broker.init_from_input(len))
}

/// Validates a closed effect plan via `fetch_boundary_checked::effect_plan::check_plan`.
/// Returns `0` (Accepted), `1` (Denied), `2` (Incomplete), or `< 0` on error.
#[unsafe(no_mangle)]
pub extern "C" fn broker_check_plan(len: u32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return wire::ERR_BAD_INPUT_LEN;
    };
    with_broker(wire::ERR_REENTRANT, |broker| {
        broker.check_plan_from_input(len)
    })
}

/// Advances the verified `fetch_boundary_checked::mediation::Machine` by one `O(1)`
/// step for the `Frame` in `input[..len]`, encodes the resulting `Observation` into
/// the output buffer, and returns its tag (`0..=9`) or `< 0`.
#[unsafe(no_mangle)]
pub extern "C" fn broker_step(len: u32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return wire::ERR_BAD_INPUT_LEN;
    };
    with_broker(wire::ERR_REENTRANT, |broker| broker.step_from_input(len))
}

/// Checks return/argument data-only confinement via `fetch_boundary_checked::authority::check_data`.
/// Returns `1` (data-only), `0` (rejected), or `< 0` on decode error.
#[unsafe(no_mangle)]
pub extern "C" fn broker_check_data(len: u32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return wire::ERR_BAD_INPUT_LEN;
    };
    with_broker(wire::ERR_REENTRANT, |broker| {
        broker.check_data_from_input(len)
    })
}

/// Checks single dispatch admission via `fetch_boundary_checked::dispatch::admit_dispatch`.
/// Returns `1` (admitted), `0` (denied), or `< 0` on error.
#[unsafe(no_mangle)]
pub extern "C" fn broker_admit_dispatch(len: u32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return wire::ERR_BAD_INPUT_LEN;
    };
    with_broker(wire::ERR_REENTRANT, |broker| {
        broker.admit_dispatch_from_input(len)
    })
}

/// Statelessly executes a full frame trace against the session policy and plans via
/// `fetch_boundary_checked::mediation::execute`. Writes `[complete:u8, obs_count:u32, obs...]`
/// into the output buffer and returns `obs_count` (`>= 0`) or `< 0` on error.
#[unsafe(no_mangle)]
pub extern "C" fn broker_execute_trace(len: u32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return wire::ERR_BAD_INPUT_LEN;
    };
    with_broker(wire::ERR_REENTRANT, |broker| {
        broker.execute_trace_from_input(len)
    })
}

/// Evaluates a neutral response and settles mutation/query/stream outcome via
/// `actor_broker_checked::neutral_response::{evaluate_response, settle_outcome}`.
/// Writes `[eval_tag:u8, rule_index_or_count:u32, verdict:u8, settled_outcome:u8]`
/// into the output buffer and returns `eval_tag` (`0=Matched, 1=Indeterminate,
/// 2=ProtocolError`) or `< 0` on wire error.
#[unsafe(no_mangle)]
pub extern "C" fn broker_evaluate_neutral_response(len: u32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return wire::ERR_BAD_INPUT_LEN;
    };
    with_broker(wire::ERR_REENTRANT, |broker| {
        broker.evaluate_neutral_response_from_input(len)
    })
}

/// Validates host credential header policy and injection via
/// `actor_broker_checked::credentials::{prevalidate_credential_policy, validate_credential_injection}`.
/// Writes `[ok:u8, code_or_total_bytes:u32]` into the output buffer (never echoing
/// credential bytes) and returns `1` (valid), `0` (rejected), or `< 0` on wire error.
#[unsafe(no_mangle)]
pub extern "C" fn broker_validate_credentials(len: u32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return wire::ERR_BAD_INPUT_LEN;
    };
    with_broker(wire::ERR_REENTRANT, |broker| {
        broker.validate_credentials_from_input(len)
    })
}

/// Checks per-actor host-operation dual-approval and liveness admission via
/// `actor_broker_checked::host_ops::admit_host_op`.
/// Returns `1` (admitted), `0` (denied), or `< 0` on wire error.
#[unsafe(no_mangle)]
pub extern "C" fn broker_admit_host_op(len: u32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return wire::ERR_BAD_INPUT_LEN;
    };
    with_broker(wire::ERR_REENTRANT, |broker| {
        broker.admit_host_op_from_input(len)
    })
}

/// Validates surface slot table bijection and non-nesting via
/// `actor_broker_checked::surfaces::validate_slot_table`.
/// Returns `1` (valid), `0` (invalid), or `< 0` on wire error.
#[unsafe(no_mangle)]
pub extern "C" fn broker_validate_slot_table(len: u32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return wire::ERR_BAD_INPUT_LEN;
    };
    with_broker(wire::ERR_REENTRANT, |broker| {
        broker.validate_slot_table_from_input(len)
    })
}

/// Checks DOM operation ownership admission via
/// `actor_broker_checked::surfaces::admit_dom_op`.
/// Returns `1` (admitted), `0` (denied), or `< 0` on wire error.
#[unsafe(no_mangle)]
pub extern "C" fn broker_admit_dom_op(len: u32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return wire::ERR_BAD_INPUT_LEN;
    };
    with_broker(wire::ERR_REENTRANT, |broker| {
        broker.admit_dom_op_from_input(len)
    })
}

/// Verifies that every broker relay edge is covered by the statically verified
/// flow-graph relay table via `actor_broker_checked::relay::check_relay_table_covered`.
/// Returns `1` (covered), `0` (uncovered), or `< 0` on wire error.
#[unsafe(no_mangle)]
pub extern "C" fn broker_check_relay_coverage(len: u32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return wire::ERR_BAD_INPUT_LEN;
    };
    with_broker(wire::ERR_REENTRANT, |broker| {
        broker.check_relay_coverage_from_input(len)
    })
}

/// Verifies directly from the broker's actual store-write/read, invalidation,
/// and application-preference grant tables that every routable relay edge is
/// covered by the statically verified flow-graph relay table via
/// `actor_broker_checked::relay::{check_store_grants_covered,
/// check_invalidation_grants_covered, check_app_pref_grants_covered}`.
/// Returns `1` (covered), `0` (uncovered), or `< 0` on wire error.
#[unsafe(no_mangle)]
pub extern "C" fn broker_check_routing_tables_covered(len: u32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return wire::ERR_BAD_INPUT_LEN;
    };
    with_broker(wire::ERR_REENTRANT, |broker| {
        broker.check_routing_tables_covered_from_input(len)
    })
}

/// Checks confined WASM capability digest and import allowlist pin via
/// `actor_broker_checked::ssr_mediation::admit_capability_pin`.
/// Returns `1` (admitted), `0` (denied), or `< 0` on wire error.
#[unsafe(no_mangle)]
pub extern "C" fn broker_admit_capability_pin(len: u32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return wire::ERR_BAD_INPUT_LEN;
    };
    with_broker(wire::ERR_REENTRANT, |broker| {
        broker.admit_capability_pin_from_input(len)
    })
}

/// Initializes a stateful flow-graph-verified relay routing session via
/// `actor_broker_checked::relay::CheckedRelayRouter::new` (`AI-05` + `AI-06`).
/// Writes `[1]` and returns `1` if every routable grant is covered by
/// `flow_graph_relays`, writes `[0]` and returns `0` (clearing any active relay
/// session, fail-closed) if uncovered, or `< 0` on wire error.
#[unsafe(no_mangle)]
pub extern "C" fn broker_init_relays(len: u32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return wire::ERR_BAD_INPUT_LEN;
    };
    with_broker(wire::ERR_REENTRANT, |broker| {
        broker.init_relays_from_input(len)
    })
}

/// Marks actor `actor_idx` retired in the active relay session so it can no
/// longer write or receive B06/B07 relays. Writes `[1]` and returns `1` if
/// `actor_idx < actor_count`, writes `[0]` and returns `0` if out of range, or
/// returns `ERR_UNINITIALIZED` if no relay session is active.
#[unsafe(no_mangle)]
pub extern "C" fn broker_retire_actor(actor_idx: u32) -> i32 {
    let Ok(actor_idx) = usize::try_from(actor_idx) else {
        return wire::ERR_BAD_INPUT_LEN;
    };
    with_broker(wire::ERR_REENTRANT, |broker| broker.retire_actor(actor_idx))
}

/// Resets the active relay session's per-drain pass counter to zero while
/// preserving its lifetime monotonic `relay_seq`, retired-actor set, and
/// flow-graph-verified routing tables (`AI-05` + `AI-06`).
/// Writes `[1]` and returns `1` when a live relay session is active, or writes
/// `[0]` and returns `0` if uninitialized or disposed.
#[unsafe(no_mangle)]
pub extern "C" fn broker_begin_relay_drain() -> i32 {
    with_broker(wire::ERR_REENTRANT, |broker| broker.begin_relay_drain())
}

/// Routes a B06 store write through the active `CheckedRelayRouter`.
/// Writes `[1, relay_seq: u32, count: u32, recipients: u32...]` and returns `1`
/// when admitted, writes `[0]` and returns `0` when denied, or returns `< 0` on
/// uninitialized/wire error.
#[unsafe(no_mangle)]
pub extern "C" fn broker_route_store_write(len: u32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return wire::ERR_BAD_INPUT_LEN;
    };
    with_broker(wire::ERR_REENTRANT, |broker| {
        broker.route_store_write_from_input(len)
    })
}

/// Atomically routes a B06 store-write transaction batch through the active
/// `CheckedRelayRouter` (`AI-05` + `AI-06`).
/// Writes `[1, tx_id: u32, count: u32, (relay_seq: u32, recipient_count: u32, recipients: u32...)...]`
/// and returns `1` when admitted, writes `[0, tx_id: u32, 0: u32]` and returns
/// `0` when denied (with zero broker state consumed), or returns `< 0` on
/// uninitialized/ABI/wire error (with zero broker state consumed).
#[unsafe(no_mangle)]
pub extern "C" fn broker_route_store_write_batch(len: u32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return wire::ERR_BAD_INPUT_LEN;
    };
    with_broker(wire::ERR_REENTRANT, |broker| {
        broker.route_store_write_batch_from_input(len)
    })
}

/// Routes a B07 query invalidation through the active `CheckedRelayRouter`.
/// Writes `[1, relay_seq: u32, count: u32, (reader: u32, query_id: u32)...]`
/// and returns `1` when admitted, writes `[0]` and returns `0` when denied, or
/// returns `< 0` on uninitialized/wire error.
#[unsafe(no_mangle)]
pub extern "C" fn broker_route_invalidation(len: u32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return wire::ERR_BAD_INPUT_LEN;
    };
    with_broker(wire::ERR_REENTRANT, |broker| {
        broker.route_invalidation_from_input(len)
    })
}
