//! Independent declarative graph semantics and same-source executable checks.
//! Work in progress: see verification/README.md for actual obligation status.
#![forbid(unsafe_code)]
// Borrow the certificate's Vec representation directly so executable and
// specification views share one representation; these borrows allocate nothing.
#![allow(clippy::ptr_arg)]
pub mod budget;
pub mod certificate;
pub mod decide;
pub mod interning;
pub mod model;
pub mod soundness;
pub mod transfer;
pub mod witness;
