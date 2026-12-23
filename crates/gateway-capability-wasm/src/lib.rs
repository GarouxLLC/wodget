//! Zero-dependency WebAssembly C-ABI declarative REST/JSON Gateway capability
//! runtime implementing **WASM Capability State-Machine ABI v1**.
//!
//! Compiles to `wasm32-wasip1 --release` with zero DOM, fetch, or window imports.
//! All JSON parsing, plan validation, request normalization, response projection,
//! NDJSON streaming, and closed `FailureCode` mapping live in `#[forbid(unsafe_code)]`
//! modules (`json`, `plan`, `engine`). Only the thin `extern "C"` WASM exports below
//! use `#[unsafe(no_mangle)]`.

use std::sync::Mutex;

#[forbid(unsafe_code)]
pub mod engine;
#[forbid(unsafe_code)]
pub mod json;
#[forbid(unsafe_code)]
pub mod plan;

pub use engine::GatewayEngine;
pub use plan::GatewayPlan;

static GLOBAL_ENGINE: Mutex<GatewayEngine> = Mutex::new(GatewayEngine::new());

fn with_engine<R>(fallback: R, f: impl FnOnce(&mut GatewayEngine) -> R) -> R {
    match GLOBAL_ENGINE.try_lock() {
        Ok(mut guard) => f(&mut guard),
        Err(_) => fallback,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn cap_abi_version() -> u32 {
    engine::CAP_ABI_VERSION
}

/// Ensures the linear-memory input buffer holds at least `len` bytes (capped at
/// `MAX_INPUT_BYTES` = 1 MiB by default, or `MAX_COMPLETE_INPUT_BYTES` = 32 MiB
/// when a Complete-profile v2 plan is loaded) and returns its pointer, or `0`
/// on failure.
///
/// Hosts MUST construct their `Uint8Array` view over `exports.memory.buffer`
/// *after* calling `cap_input_ptr`, because growing the buffer may grow memory.
#[unsafe(no_mangle)]
pub extern "C" fn cap_input_ptr(len: u32) -> u32 {
    let Ok(len) = usize::try_from(len) else {
        return 0;
    };
    with_engine(0, |eng| match eng.reserve_input(len) {
        Some(ptr) => u32::try_from(ptr as usize).unwrap_or(0),
        None => 0,
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn cap_output_ptr() -> u32 {
    with_engine(0, |eng| {
        u32::try_from(eng.output().as_ptr() as usize).unwrap_or(0)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn cap_output_len() -> u32 {
    with_engine(0, |eng| u32::try_from(eng.output().len()).unwrap_or(0))
}

#[unsafe(no_mangle)]
pub extern "C" fn cap_init_plan(len: u32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return engine::ERR_BAD_INPUT_LEN;
    };
    with_engine(engine::ERR_REENTRANT, |eng| eng.init_plan_from_input(len))
}

#[unsafe(no_mangle)]
pub extern "C" fn cap_start(op_id: u32, arg_len: u32) -> i32 {
    let Ok(arg_len) = usize::try_from(arg_len) else {
        return engine::ERR_BAD_INPUT_LEN;
    };
    with_engine(engine::ERR_REENTRANT, |eng| {
        eng.start_from_input(op_id, arg_len)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn cap_set_response_headers(len: u32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return engine::ERR_BAD_INPUT_LEN;
    };
    with_engine(engine::ERR_REENTRANT, |eng| {
        eng.set_response_headers_from_input(len)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn cap_on_response(status: u32, body_len: u32) -> i32 {
    let Ok(body_len) = usize::try_from(body_len) else {
        return engine::ERR_BAD_INPUT_LEN;
    };
    with_engine(engine::ERR_REENTRANT, |eng| {
        eng.on_response_from_input(status, body_len)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn cap_on_chunk(chunk_len: u32, is_eof: u32) -> i32 {
    let Ok(chunk_len) = usize::try_from(chunk_len) else {
        return engine::ERR_BAD_INPUT_LEN;
    };
    with_engine(engine::ERR_REENTRANT, |eng| {
        eng.on_chunk_from_input(chunk_len, is_eof)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn cap_dispose() -> i32 {
    with_engine(engine::ERR_REENTRANT, |eng| eng.dispose())
}
