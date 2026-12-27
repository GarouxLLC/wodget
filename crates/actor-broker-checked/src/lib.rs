//! Same-source unified actor isolation, surface ownership, lifecycle, relay,
//! neutral-response, credential-policy, and SSR mediation broker kernels
//! (`AI-02..06`, `FM-06..08`).
//! Guarantees remain conditional on the explicit unproved premises W-A1..W-A5.
#![forbid(unsafe_code)]
#![allow(clippy::ptr_arg)]

pub mod credentials;
pub mod host_ops;
pub mod lifecycle;
pub mod neutral_response;
pub mod relay;
pub mod ssr_mediation;
pub mod surfaces;
