//! Closed effect-plan validation and a reference authority/dispatch machine.
//! Pending work: verification/actor-fetch/theorems.json is the status authority.
//! The JavaScript broker does not execute this reference machine.
#![forbid(unsafe_code)]
#![allow(clippy::ptr_arg)]
pub mod authority;
pub mod dispatch;
pub mod effect_plan;
pub mod mediation;
pub mod stream;
pub mod wire_core;
pub mod wire_frame;
