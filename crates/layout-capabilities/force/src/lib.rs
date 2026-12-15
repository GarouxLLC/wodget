//! `platform.layout.force.v1` — Deterministic Barnes-Hut Force Layout WASM module.

#[forbid(unsafe_code)]
pub mod layout;

layout_cap_abi::export_layout_capability!(layout::handle);
