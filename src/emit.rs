//! Compatibility entry point for the original demo emitter.
//! New consumers should use web::emit or wasm::emit with a checker-issued Checked AST.
pub use crate::artifacts::Artifacts;
pub use crate::backends::wasm::WasmBundle;
use crate::{Diagnostic, check::Checked};

pub fn emit(checked: &Checked<'_>) -> Result<Artifacts, Diagnostic> {
    Ok(crate::demo::emit(checked))
}

pub fn emit_wasm(checked: &Checked<'_>) -> Result<WasmBundle, Diagnostic> {
    crate::backends::wasm::emit(checked)
}

pub fn emit_wasm_embed(checked: &Checked<'_>) -> Result<WasmBundle, Diagnostic> {
    crate::backends::wasm::emit_embed(checked)
}
