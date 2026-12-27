//! Zero-dependency WebAssembly C-ABI runtime for compiled Wodget actors.
//!
//! Executes actor state, derived expressions, shared `$fn` pure functions,
//! resumable `Await` action continuations, resource queries/families/cursors,
//! and keyed Virtual-DOM diffing entirely inside WebAssembly linear memory.
//! Emits compact binary DOM patch commands and structured effect intents
//! (routed externally through the Verus-verified `fetch_broker_wasm.wasm`).
//!
//! All IR decoding, value/JSON handling, VM execution, VDOM diffing, and
//! session orchestration live in `#[forbid(unsafe_code)]` modules. Only the
//! thin `extern "C"` exports below use `#[unsafe(no_mangle)]` for WASM export.

use std::sync::Mutex;

#[cfg(feature = "doc-engine")]
#[forbid(unsafe_code)]
pub mod doc_engine;
#[forbid(unsafe_code)]
pub mod ir_bin;
#[forbid(unsafe_code)]
pub mod runtime;
#[forbid(unsafe_code)]
pub mod ssr;
#[forbid(unsafe_code)]
pub mod value;
#[forbid(unsafe_code)]
pub mod vdom;
#[forbid(unsafe_code)]
pub mod vm;

pub use runtime::Runtime;

static GLOBAL_RUNTIME: Mutex<Runtime> = Mutex::new(Runtime::new());

fn with_runtime<R>(fallback: R, f: impl FnOnce(&mut Runtime) -> R) -> R {
    match GLOBAL_RUNTIME.try_lock() {
        Ok(mut guard) => f(&mut guard),
        Err(_) => fallback,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn actor_abi_version() -> u32 {
    ir_bin::ABI_VERSION
}

#[unsafe(no_mangle)]
pub extern "C" fn actor_capabilities_flags() -> u32 {
    let base = ir_bin::CAP_NEEDS_WIR
        | ir_bin::CAP_SSR_HTML
        | ir_bin::CAP_HYDRATE
        | ir_bin::CAP_ISOLATED_BIND;
    #[cfg(feature = "doc-engine")]
    {
        base | ir_bin::CAP_DOC_ENGINE
    }
    #[cfg(not(feature = "doc-engine"))]
    {
        base
    }
}

/// Ensures the runtime's linear-memory input buffer holds at least `len` bytes
/// and returns its pointer, or `0` on allocation or profile-limit failure.
///
/// Hosts MUST construct their `Uint8Array` view over `exports.memory.buffer`
/// *after* calling `actor_input_ptr`, because growing the buffer may grow WASM memory.
#[unsafe(no_mangle)]
pub extern "C" fn actor_input_ptr(len: u32) -> usize {
    let Ok(len) = usize::try_from(len) else {
        return 0;
    };
    with_runtime(0, |rt| match rt.reserve_input(len) {
        Some(ptr) => ptr as usize,
        None => 0,
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn actor_output_ptr() -> usize {
    with_runtime(0, |rt| rt.output().as_ptr() as usize)
}

#[unsafe(no_mangle)]
pub extern "C" fn actor_output_len() -> u32 {
    with_runtime(0, |rt| u32::try_from(rt.output().len()).unwrap_or(0))
}

#[unsafe(no_mangle)]
pub extern "C" fn actor_load_program(len: u32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return ir_bin::ERR_BAD_INPUT_LEN;
    };
    with_runtime(ir_bin::ERR_REENTRANT, |rt| rt.load_program_from_input(len))
}

#[unsafe(no_mangle)]
pub extern "C" fn actor_set_isolated_actor(actor_idx: u32) -> i32 {
    with_runtime(ir_bin::ERR_REENTRANT, |rt| rt.set_isolated_actor(actor_idx))
}

#[unsafe(no_mangle)]
pub extern "C" fn actor_bind_isolated_actor(actor_idx: u32, name_len: u32) -> i32 {
    let Ok(len) = usize::try_from(name_len) else {
        return ir_bin::ERR_BAD_INPUT_LEN;
    };
    with_runtime(ir_bin::ERR_REENTRANT, |rt| {
        rt.bind_isolated_actor_from_input(actor_idx, len)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn actor_load_program_for_actor(len: u32, actor_idx: u32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return ir_bin::ERR_BAD_INPUT_LEN;
    };
    with_runtime(ir_bin::ERR_REENTRANT, |rt| {
        rt.load_program_for_actor_from_input(len, actor_idx)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn actor_set_dom_prefix(len: u32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return ir_bin::ERR_BAD_INPUT_LEN;
    };
    with_runtime(ir_bin::ERR_REENTRANT, |rt| {
        rt.set_dom_prefix_from_input(len)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn actor_mount() -> i32 {
    with_runtime(ir_bin::ERR_REENTRANT, |rt| rt.mount())
}

#[unsafe(no_mangle)]
pub extern "C" fn actor_set_ssr_context(len: u32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return ir_bin::ERR_BAD_INPUT_LEN;
    };
    with_runtime(ir_bin::ERR_REENTRANT, |rt| {
        rt.set_ssr_context_from_input(len)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn actor_mount_ssr() -> i32 {
    with_runtime(ir_bin::ERR_REENTRANT, |rt| rt.mount_ssr())
}

#[unsafe(no_mangle)]
pub extern "C" fn actor_hydrate_prepare() -> i32 {
    with_runtime(ir_bin::ERR_REENTRANT, |rt| rt.hydrate_prepare())
}

#[unsafe(no_mangle)]
pub extern "C" fn actor_hydrate() -> i32 {
    with_runtime(ir_bin::ERR_REENTRANT, |rt| rt.hydrate())
}

#[unsafe(no_mangle)]
pub extern "C" fn actor_dispatch_event(len: u32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return ir_bin::ERR_BAD_INPUT_LEN;
    };
    with_runtime(ir_bin::ERR_REENTRANT, |rt| {
        rt.dispatch_event_from_input(len)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn actor_deliver_response(len: u32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return ir_bin::ERR_BAD_INPUT_LEN;
    };
    with_runtime(ir_bin::ERR_REENTRANT, |rt| {
        rt.deliver_response_from_input(len)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn actor_deliver_tagged_response(len: u32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return ir_bin::ERR_BAD_INPUT_LEN;
    };
    with_runtime(ir_bin::ERR_REENTRANT, |rt| {
        rt.deliver_tagged_response_from_input(len)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn actor_deliver_error(len: u32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return ir_bin::ERR_BAD_INPUT_LEN;
    };
    with_runtime(ir_bin::ERR_REENTRANT, |rt| rt.deliver_error_from_input(len))
}

#[unsafe(no_mangle)]
pub extern "C" fn actor_deliver_store_update(len: u32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return ir_bin::ERR_BAD_INPUT_LEN;
    };
    with_runtime(ir_bin::ERR_REENTRANT, |rt| {
        rt.deliver_store_update_from_input(len)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn actor_deliver_store_update_batch(len: u32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return ir_bin::ERR_BAD_INPUT_LEN;
    };
    with_runtime(ir_bin::ERR_REENTRANT, |rt| {
        rt.deliver_store_update_batch_from_input(len)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn actor_deliver_invalidation(len: u32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return ir_bin::ERR_BAD_INPUT_LEN;
    };
    with_runtime(ir_bin::ERR_REENTRANT, |rt| {
        rt.deliver_invalidation_from_input(len)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn actor_cancel(effect_id: u32) -> i32 {
    with_runtime(ir_bin::ERR_REENTRANT, |rt| rt.cancel_effect(effect_id))
}

#[unsafe(no_mangle)]
pub extern "C" fn actor_stream_complete(effect_id: u32) -> i32 {
    with_runtime(ir_bin::ERR_REENTRANT, |rt| rt.stream_complete(effect_id))
}

#[unsafe(no_mangle)]
pub extern "C" fn actor_doc_call(len: u32) -> i32 {
    let Ok(len) = usize::try_from(len) else {
        return ir_bin::ERR_BAD_INPUT_LEN;
    };
    with_runtime(ir_bin::ERR_REENTRANT, |rt| rt.doc_call_from_input(len))
}

#[unsafe(no_mangle)]
pub extern "C" fn actor_dispose() -> i32 {
    with_runtime(ir_bin::ERR_REENTRANT, |rt| rt.dispose())
}
