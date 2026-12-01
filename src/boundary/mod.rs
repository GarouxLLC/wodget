//! Deterministic boundary descriptions and models, separate from browser/IO.
//!
//! A catalog entry describes a boundary; it is neither a grant nor evidence that
//! the current runtime implements the proposed actor/capability-complete profile.
pub mod admission;
pub mod catalog;
pub mod model;
pub mod relay;
