//! Zero-dependency WebAssembly C-ABI security broker wrapping the unmodified
//! Verus-verified `crates/fetch-boundary-checked` and `crates/actor-broker-checked`
//! crates.
//!
//! All binary decoding, session management, and verified mediation live in the
//! `#[forbid(unsafe_code)]` modules `wire`, `broker`, and `unified`. Only the thin
//! `extern "C"` exports below use `#[unsafe(no_mangle)]` for WebAssembly symbol export.

//!
//! The staged image omits immediate-only WASM entry points. Native
//! callers retain the Rust functions for parity tests. The WHST step
//! calls the underlying admissions directly without a second ABI hop.

use std::sync::Mutex;

#[forbid(unsafe_code)]
pub mod broker;
#[forbid(unsafe_code)]
pub mod dom_broker;
#[forbid(unsafe_code)]
mod host_effects;
#[forbid(unsafe_code)]
mod host_relay;
#[forbid(unsafe_code)]
pub mod host_session;
#[forbid(unsafe_code)]
mod host_table;
#[forbid(unsafe_code)]
mod host_transport;
#[forbid(unsafe_code)]
pub mod host_wire;
#[forbid(unsafe_code)]
pub mod hydration;
#[forbid(unsafe_code)]
pub mod transport;
#[forbid(unsafe_code)]
pub mod unified;
#[forbid(unsafe_code)]
pub mod wire;

pub use broker::Broker;
pub use dom_broker::{DOM_VOCAB_ABI_VERSION, WFRM_BROKER_ABI_VERSION};
pub use transport::TRANSPORT_BROKER_ABI_VERSION;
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

#[cfg(feature = "candidate-host")]
#[unsafe(no_mangle)]
pub extern "C" fn broker_host_abi_version() -> u32 {
    u32::from(wodget_dom_vocab::host::VERSION)
}

#[cfg(all(feature = "candidate-host", not(feature = "candidate-core")))]
#[unsafe(no_mangle)]
pub extern "C" fn broker_host_editor_version() -> u32 {
    1
}

#[cfg(feature = "candidate-host")]
#[unsafe(no_mangle)]
pub extern "C" fn broker_host_input_ptr(len: u32) -> usize {
    with_broker(0, |broker| {
        broker
            .reserve_host_input(len as usize)
            .map_or(0, |p| p as usize)
    })
}

#[cfg(feature = "candidate-host")]
#[unsafe(no_mangle)]
pub extern "C" fn broker_host_step(len: u32) -> i32 {
    with_broker(0, |broker| broker.host_step_from_input(len as usize))
}

/// Returns the versioned ABI identifier for the shared closed DOM vocabulary.
#[unsafe(no_mangle)]
pub extern "C" fn broker_dom_vocab_abi_version() -> u32 {
    dom_broker::DOM_VOCAB_ABI_VERSION
}

/// Returns the versioned ABI identifier for the stateful per-frame `WFRM` patch broker & adopt ABI.
#[unsafe(no_mangle)]
pub extern "C" fn broker_wfrm_abi_version() -> u32 {
    dom_broker::WFRM_BROKER_ABI_VERSION
}

/// Returns the versioned ABI identifier for the broker transport lowering,
/// request/response budget, and stream-start matching exports.
#[unsafe(no_mangle)]
pub extern "C" fn broker_transport_abi_version() -> u32 {
    transport::TRANSPORT_BROKER_ABI_VERSION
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
#[cfg_attr(not(feature = "candidate-host"), unsafe(no_mangle))]
pub extern "C" fn broker_neutral_input_ptr(len: u32) -> usize {
    let Ok(len) = usize::try_from(len) else {
        return 0;
    };
    with_broker(0, |broker| match broker.reserve_neutral_input(len) {
        Some(ptr) => ptr as usize,
        None => 0,
    })
}

/// Ensures the broker's linear-memory input buffer holds at least `len` bytes
/// for `broker_validate_frame` / `broker_adopt_subtree` (capped at `MAX_WFRM_BYTES` = 16 MiB)
/// and returns its pointer, or `0` on failure.
#[cfg_attr(not(feature = "candidate-host"), unsafe(no_mangle))]
pub extern "C" fn broker_wfrm_input_ptr(len: u32) -> usize {
    let Ok(len) = usize::try_from(len) else {
        return 0;
    };
    with_broker(0, |broker| match broker.reserve_wfrm_input(len) {
        Some(ptr) => ptr as usize,
        None => 0,
    })
}

/// Ensures the broker's linear-memory input buffer holds at least `len` bytes
/// for `broker_admit_replay_entry` (capped at `MAX_REPLAY_INPUT_BYTES` = 4 MiB + 64 KiB)
/// and returns its pointer, or `0` on failure.
#[cfg_attr(not(feature = "candidate-host"), unsafe(no_mangle))]
pub extern "C" fn broker_replay_input_ptr(len: u32) -> usize {
    let Ok(len) = usize::try_from(len) else {
        return 0;
    };
    with_broker(0, |broker| match broker.reserve_replay_input(len) {
        Some(ptr) => ptr as usize,
        None => 0,
    })
}

/// Ensures the broker's linear-memory input buffer holds at least `len` bytes
/// for Pre-Stage 6B transport lowering, request budget checking, response
/// header measurement, and stream-start rule matching (capped at
/// `MAX_TRANSPORT_INPUT_BYTES` = 16 MiB) and returns its pointer, or `0` on failure.
#[unsafe(no_mangle)]
pub extern "C" fn broker_transport_input_ptr(len: u32) -> usize {
    let Ok(len) = usize::try_from(len) else {
        return 0;
    };
    with_broker(0, |broker| match broker.reserve_transport_input(len) {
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
#[cfg_attr(not(feature = "candidate-host"), unsafe(no_mangle))]
pub extern "C" fn broker_frame_count() -> u32 {
    with_broker(0, |broker| broker.frame_count())
}

/// Resets the active session's verified `Machine` state while retaining policy and plans.
#[cfg_attr(not(feature = "candidate-host"), unsafe(no_mangle))]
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
#[cfg_attr(not(feature = "candidate-host"), unsafe(no_mangle))]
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
#[cfg_attr(not(feature = "candidate-host"), unsafe(no_mangle))]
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
#[cfg_attr(not(feature = "candidate-host"), unsafe(no_mangle))]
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
#[cfg_attr(not(feature = "candidate-host"), unsafe(no_mangle))]
pub extern "C" fn broker_admit_host_op(len: u32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return wire::ERR_BAD_INPUT_LEN;
    };
    with_broker(wire::ERR_REENTRANT, |broker| {
        broker.admit_host_op_from_input(len)
    })
}

/// Initializes the immutable per-actor host-operation grant & replay metadata
/// tables once in broker linear memory for O(log G) cached admission via
/// `broker_admit_host_op_cached` and `REPLAY_KIND_HISTORY`/`REPLAY_KIND_SESSION`.
/// Writes `[1]` and returns `1` on success, `[0]` and returns `0` on invalid
/// metadata (fail-closed), or `< 0` on wire error.
#[cfg_attr(not(feature = "candidate-host"), unsafe(no_mangle))]
pub extern "C" fn broker_init_host_grants(len: u32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return wire::ERR_BAD_INPUT_LEN;
    };
    with_broker(wire::ERR_REENTRANT, |broker| {
        broker.init_host_grants_from_input(len)
    })
}

/// Register a staged manifest's operation names, adapters and scoped uses.
/// Success returns one little-endian u32 ID per operation in input order.
#[cfg(feature = "candidate-host")]
#[unsafe(no_mangle)]
pub extern "C" fn broker_register_host_operations(len: u32) -> i32 {
    with_broker(wire::ERR_REENTRANT, |broker| {
        broker.register_host_operations_from_input(len as usize)
    })
}

/// Fast-path O(log G) cached host-operation admission against the immutable tables
/// initialized via `broker_init_host_grants`, still invoking Verus-verified
/// `actor_broker_checked::host_ops::admit_host_op` without per-call array serialization.
/// Returns `1` (admitted), `0` (denied), or `ERR_UNINITIALIZED` (`-1`).
#[unsafe(no_mangle)]
pub extern "C" fn broker_admit_host_op_cached(actor_idx: u32, op_kind: u32, target_id: u32) -> i32 {
    with_broker(wire::ERR_REENTRANT, |broker| {
        broker.admit_host_op_cached(actor_idx, op_kind, target_id)
    })
}

/// Optional one-time registration of immutable `(Grant -> op_name)` bindings for
/// `broker_admit_replay_entry` query responses. Returns `1` on success, `0` on
/// conflicting bindings (fail-closed), or `< 0` on wire error.
#[unsafe(no_mangle)]
pub extern "C" fn broker_init_replay_ops(len: u32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return wire::ERR_BAD_INPUT_LEN;
    };
    with_broker(wire::ERR_REENTRANT, |broker| {
        broker.init_replay_ops_from_input(len)
    })
}

/// Validates surface slot table bijection and non-nesting via
/// `actor_broker_checked::surfaces::validate_slot_table`.
/// Returns `1` (valid), `0` (invalid), or `< 0` on wire error.
#[cfg_attr(not(feature = "candidate-host"), unsafe(no_mangle))]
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
#[cfg_attr(not(feature = "candidate-host"), unsafe(no_mangle))]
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
#[cfg_attr(not(feature = "candidate-host"), unsafe(no_mangle))]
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
#[cfg_attr(not(feature = "candidate-host"), unsafe(no_mangle))]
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
#[cfg_attr(not(feature = "candidate-host"), unsafe(no_mangle))]
pub extern "C" fn broker_begin_relay_drain() -> i32 {
    with_broker(wire::ERR_REENTRANT, |broker| broker.begin_relay_drain())
}

/// Routes a B06 store write through the active `CheckedRelayRouter`.
/// Writes `[1, relay_seq: u32, count: u32, recipients: u32...]` and returns `1`
/// when admitted, writes `[0]` and returns `0` when denied, or returns `< 0` on
/// uninitialized/wire error.
#[cfg_attr(not(feature = "candidate-host"), unsafe(no_mangle))]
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
#[cfg_attr(not(feature = "candidate-host"), unsafe(no_mangle))]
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
#[cfg_attr(not(feature = "candidate-host"), unsafe(no_mangle))]
pub extern "C" fn broker_route_invalidation(len: u32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return wire::ERR_BAD_INPUT_LEN;
    };
    with_broker(wire::ERR_REENTRANT, |broker| {
        broker.route_invalidation_from_input(len)
    })
}

/// Initializes the stateful DOM slot table & ownership tracker inside broker linear memory
/// using `actor_broker_checked::surfaces::validate_slot_table`.
/// Returns `1` when valid, `0` when rejected (clearing state fail-closed), or `< 0` on wire error.
#[cfg_attr(not(feature = "candidate-host"), unsafe(no_mangle))]
pub extern "C" fn broker_init_dom_slots(len: u32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return wire::ERR_BAD_INPUT_LEN;
    };
    with_broker(wire::ERR_REENTRANT, |broker| {
        broker.init_dom_slots_from_input(len)
    })
}

/// Clears all tracked DOM nodes and opaque hosts owned by `actor_idx` (e.g. during fallback reset).
/// Returns `1` on success or `< 0` on uninitialized/out-of-range actor.
#[cfg_attr(not(feature = "candidate-host"), unsafe(no_mangle))]
pub extern "C" fn broker_reset_actor_dom(actor_idx: u32) -> i32 {
    with_broker(wire::ERR_REENTRANT, |broker| {
        broker.reset_actor_dom(actor_idx)
    })
}

/// Atomically validates one complete `WFRM` frame in `input[..len]` emitted by `actor_idx`
/// against `wodget-dom-vocab`, `AI-03` ownership, reserved `data-wodget*` blocking, and
/// opaque `OP_SYNC_HOST` container protection. Mutates zero ownership state on failure.
/// Returns `1` when admitted, or a distinct negative status code on violation.
#[cfg_attr(not(feature = "candidate-host"), unsafe(no_mangle))]
pub extern "C" fn broker_validate_frame(actor_idx: u32, len: u32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return wire::ERR_BAD_INPUT_LEN;
    };
    with_broker(wire::ERR_REENTRANT, |broker| {
        broker.validate_frame_from_input(actor_idx, len)
    })
}

/// Atomically validates an SSR walked slot subtree in `input[..len]` for `actor_idx`
/// against `wodget-dom-vocab`, slot ownership, and decoy-slot rules, committing `NodeOwnership`
/// ONLY if the entire subtree passes. Mutates zero state on failure.
/// Returns `1` when admitted, or a distinct negative status code on violation.
#[cfg_attr(not(feature = "candidate-host"), unsafe(no_mangle))]
pub extern "C" fn broker_adopt_subtree(actor_idx: u32, len: u32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return wire::ERR_BAD_INPUT_LEN;
    };
    with_broker(wire::ERR_REENTRANT, |broker| {
        broker.adopt_subtree_from_input(actor_idx, len)
    })
}

/// Starts a new `HydrationGate` mount (`Uninitialized -> Hydrating`) for `actor_count` actors.
/// Returns `1` on success or `< 0` on invalid state/count.
#[unsafe(no_mangle)]
pub extern "C" fn broker_hydration_begin(actor_count: u32) -> i32 {
    let Ok(actor_count) = usize::try_from(actor_count) else {
        return wire::ERR_BAD_INPUT_LEN;
    };
    with_broker(wire::ERR_REENTRANT, |broker| {
        broker.hydration_begin(actor_count)
    })
}

/// Marks `actor_idx` bound/adopted in `HydrationGate`; automatically transitions
/// `Hydrating -> AwaitingConfirm` once every actor `0..actor_count` is bound.
/// Returns `1` on success or `< 0` on invalid state/actor.
#[unsafe(no_mangle)]
pub extern "C" fn broker_hydration_mark_actor_bound(actor_idx: u32) -> i32 {
    let Ok(actor_idx) = usize::try_from(actor_idx) else {
        return wire::ERR_BAD_INPUT_LEN;
    };
    with_broker(wire::ERR_REENTRANT, |broker| {
        broker.hydration_mark_actor_bound(actor_idx)
    })
}

/// Finalizes `HydrationGate` confirmation (`approved`: `1 = true`, `0 = false`).
/// Transitions `AwaitingConfirm -> Live` when `approved == 1`, or fails closed into `Failed`.
/// Returns `1` if now `Live`, `0` if cleanly rejected (`approved == 0`), or `< 0` on error.
#[unsafe(no_mangle)]
pub extern "C" fn broker_hydration_confirm(approved: u32) -> i32 {
    let approved_bool = match approved {
        0 => false,
        1 => true,
        _ => return wire::ERR_INVALID_TAG,
    };
    with_broker(wire::ERR_REENTRANT, |broker| {
        broker.hydration_confirm(approved_bool)
    })
}

/// Returns `1` iff `HydrationGate` is in `Live`, otherwise `0`.
#[unsafe(no_mangle)]
pub extern "C" fn broker_hydration_is_live() -> i32 {
    with_broker(0, |broker| broker.hydration_is_live())
}

/// Returns the current `HydrationGate` state code (`0=Uninitialized, 1=Hydrating,
/// 2=AwaitingConfirm, 3=Live, 4=Failed`).
#[cfg_attr(not(feature = "candidate-host"), unsafe(no_mangle))]
pub extern "C" fn broker_hydration_state() -> u32 {
    with_broker(hydration::HYDRATION_STATE_FAILED, |broker| {
        broker.hydration_state()
    })
}

/// Dedicated broker-mediated SSR replay admission for `data-wodget-replay` deliveries
/// (`ok`/`tagged`/`error` query responses and `store_update` entries) in `input[..len]`.
/// Enforces `Hydrating` state, `FM-08` query-only rules, actor grants, `check_data`,
/// and `AI-05`/`AI-06` store-read grants. Returns `1` if admitted, or `< 0` on violation.
#[cfg_attr(not(feature = "candidate-host"), unsafe(no_mangle))]
pub extern "C" fn broker_admit_replay_entry(actor_idx: u32, len: u32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return wire::ERR_BAD_INPUT_LEN;
    };
    with_broker(wire::ERR_REENTRANT, |broker| {
        broker.admit_replay_entry_from_input(actor_idx, len)
    })
}

/// Canonicalizes a raw fetch URL, WASM capability request, or direct Wire/Neutral
/// route request in `input[..len]`, enforcing origin pinning, path/query/header
/// canonicalization, Wire/Neutral plan lowering, and request byte budgets.
/// Returns `1` on admission (canonical request in output buffer), `0` on
/// structured rejection (`[0, err_kind, msg]`), or `< 0` on wire error.
#[unsafe(no_mangle)]
pub extern "C" fn broker_lower_transport_request(len: u32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return wire::ERR_BAD_INPUT_LEN;
    };
    with_broker(wire::ERR_REENTRANT, |broker| {
        broker.lower_transport_request_from_input(len)
    })
}

/// Value-oblivious request byte-budget verification (also used post-`Issue`
/// after host `credential_headers` injection without copying credential bytes
/// into WASM linear memory). Returns `1` if within budget, `0` if exceeded,
/// or `< 0` on wire error.
#[unsafe(no_mangle)]
pub extern "C" fn broker_check_request_budget(len: u32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return wire::ERR_BAD_INPUT_LEN;
    };
    with_broker(wire::ERR_REENTRANT, |broker| {
        broker.check_request_budget_from_input(len)
    })
}

/// Measures response header count and byte budget (excluding `set-cookie`,
/// trimming HTTP whitespace, folding duplicate header bytes) and returns
/// remaining body bytes. Returns `1` if within budget, `0` if exceeded, or
/// `< 0` on wire error.
#[unsafe(no_mangle)]
pub extern "C" fn broker_measure_response_headers(len: u32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return wire::ERR_BAD_INPUT_LEN;
    };
    with_broker(wire::ERR_REENTRANT, |broker| {
        broker.measure_response_headers_from_input(len)
    })
}

/// Evaluates approved neutral stream-start rules against observed HTTP status
/// and headers before streaming body chunks. Returns `1` if matched, `0` if
/// unmatched/ambiguous, or `< 0` on wire error.
#[cfg_attr(not(feature = "candidate-host"), unsafe(no_mangle))]
pub extern "C" fn broker_match_stream_start(len: u32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return wire::ERR_BAD_INPUT_LEN;
    };
    with_broker(wire::ERR_REENTRANT, |broker| {
        broker.match_stream_start_from_input(len)
    })
}
