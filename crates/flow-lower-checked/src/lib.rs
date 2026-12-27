//! Same-source verified typed-IR flow-graph lowering, endpoint resolution, and
//! end-to-end flow-exclusion composition kernels (`FL-01..03`, `FS-01`).
//! Guarantees remain conditional on the explicit unproved premises `L-A1..L-A3`,
//! `W-A1..W-A5`, and `F-A1..F-A6`.
#![forbid(unsafe_code)]
#![allow(clippy::ptr_arg, clippy::vec_init_then_push)]

pub mod actor;
pub mod compose;
pub mod expr;
pub mod model;
pub mod resolve;
