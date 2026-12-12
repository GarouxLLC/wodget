//! Zero-dependency WebAssembly C-ABI security broker wrapping the unmodified
//! Verus-verified `crates/fetch-boundary-checked` crate.
//!
//! All binary decoding, session management, and verified mediation live in the
//! `#[forbid(unsafe_code)]` modules `wire` and `broker`. Only the thin `extern "C"`
//! exports below use `#[unsafe(no_mangle)]` for WebAssembly symbol export.

use std::sync::Mutex;

#[forbid(unsafe_code)]
pub mod broker;
#[forbid(unsafe_code)]
pub mod wire;

pub use broker::Broker;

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

/// Returns the number of frames currently recorded in the active session trace.
#[unsafe(no_mangle)]
pub extern "C" fn broker_frame_count() -> u32 {
    with_broker(0, |broker| broker.frame_count())
}

/// Clears the active session's append-only frame trace while retaining policy and plans.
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

/// Appends one `Frame` from `input[..len]` to the session trace, executes the full
/// trace through `fetch_boundary_checked::mediation::execute`, encodes the resulting
/// `Observation` into the output buffer, and returns its tag (`0..=9`) or `< 0`.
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
