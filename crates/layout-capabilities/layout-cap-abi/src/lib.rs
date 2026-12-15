//! Shared zero-dependency WASM Capability ABI v1 helper crate for local-only
//! spatial layout modules (`wasm32-unknown-unknown`, 0 imports).
//!
//! All internal modules (`abi`, `json`, `sort`, `wasm_inspect`) are
//! `#[forbid(unsafe_code)]`. Downstream layout crates invoke
//! `export_layout_capability!(handler_fn)` to emit the 6 required `extern "C"`
//! exports (`cap_abi_version`, `cap_input_ptr`, `cap_output_ptr`,
//! `cap_output_len`, `cap_start`, `cap_dispose`) with zero `unsafe {}` blocks.

#[forbid(unsafe_code)]
pub mod abi;
#[forbid(unsafe_code)]
pub mod json;
#[forbid(unsafe_code)]
pub mod sort;
#[forbid(unsafe_code)]
pub mod wasm_inspect;

pub use abi::{
    ABI_VERSION, AbiState, CapError, ERR_BAD_INPUT_LEN, ERR_REENTRANT, LayoutHandler,
    MAX_INPUT_BYTES, MAX_OUTPUT_BYTES, STATUS_COMPLETE_ERR, STATUS_COMPLETE_OK, STATUS_OK,
    invoke_json, invoke_json_op,
};
pub use json::{JsonError, JsonVal, JsonWriter, fmt_num, parse, round2};
pub use sort::{StrIndex, stable_sort_by};

/// Generates the 6 WASM Capability ABI v1 `extern "C"` exports backed by a
/// single `static Mutex<AbiState>` with `try_lock()`, fallible input buffer
/// reservation, and zero `unsafe {}` blocks.
///
/// The handler must have signature:
/// `fn(op_id: u32, input: &layout_cap_abi::JsonVal, out: &mut layout_cap_abi::JsonWriter) -> Result<(), layout_cap_abi::CapError>`.
#[macro_export]
macro_rules! export_layout_capability {
    ($handler:path) => {
        static __LAYOUT_CAP_STATE: ::std::sync::Mutex<$crate::AbiState> =
            ::std::sync::Mutex::new($crate::AbiState::new());

        fn __with_layout_state<R>(fallback: R, f: impl FnOnce(&mut $crate::AbiState) -> R) -> R {
            match __LAYOUT_CAP_STATE.try_lock() {
                ::std::result::Result::Ok(mut guard) => f(&mut guard),
                ::std::result::Result::Err(_) => fallback,
            }
        }

        #[allow(unsafe_code)]
        #[unsafe(no_mangle)]
        pub extern "C" fn cap_abi_version() -> u32 {
            $crate::ABI_VERSION
        }

        #[allow(unsafe_code)]
        #[unsafe(no_mangle)]
        pub extern "C" fn cap_input_ptr(len: u32) -> u32 {
            let ::std::result::Result::Ok(len) = usize::try_from(len) else {
                return 0;
            };
            __with_layout_state(0, |st| match st.reserve_input(len) {
                ::std::option::Option::Some(ptr) => u32::try_from(ptr as usize).unwrap_or(0),
                ::std::option::Option::None => 0,
            })
        }

        #[allow(unsafe_code)]
        #[unsafe(no_mangle)]
        pub extern "C" fn cap_output_ptr() -> u32 {
            __with_layout_state(0, |st| {
                u32::try_from(st.output().as_ptr() as usize).unwrap_or(0)
            })
        }

        #[allow(unsafe_code)]
        #[unsafe(no_mangle)]
        pub extern "C" fn cap_output_len() -> u32 {
            __with_layout_state(0, |st| u32::try_from(st.output().len()).unwrap_or(0))
        }

        #[allow(unsafe_code)]
        #[unsafe(no_mangle)]
        pub extern "C" fn cap_start(op_id: u32, arg_len: u32) -> i32 {
            let ::std::result::Result::Ok(arg_len) = usize::try_from(arg_len) else {
                return $crate::ERR_BAD_INPUT_LEN;
            };
            __with_layout_state($crate::ERR_REENTRANT, |st| {
                st.start(op_id, arg_len, $handler)
            })
        }

        #[allow(unsafe_code)]
        #[unsafe(no_mangle)]
        pub extern "C" fn cap_dispose() -> i32 {
            __with_layout_state($crate::ERR_REENTRANT, |st| st.dispose())
        }
    };
}
