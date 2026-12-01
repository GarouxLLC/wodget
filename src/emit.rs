//! Compatibility entry point for the original demo emitter.
//! New consumers should use web::emit with a checker-issued Checked AST.
pub use crate::artifacts::Artifacts;
use crate::{Diagnostic, check::Checked};

pub fn emit(checked: &Checked<'_>) -> Result<Artifacts, Diagnostic> {
    Ok(crate::demo::emit(checked))
}
