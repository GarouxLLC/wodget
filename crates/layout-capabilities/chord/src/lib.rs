//! `platform.layout.chord.v1` — Chord / Flow Ribbon Diagram WASM layout module.

#[forbid(unsafe_code)]
pub mod layout;

layout_cap_abi::export_layout_capability!(layout::handle);
