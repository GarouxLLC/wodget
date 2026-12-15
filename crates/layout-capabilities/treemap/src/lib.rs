//! `platform.layout.treemap.v1` — Squarified Hierarchical Treemap WASM layout module.

#[forbid(unsafe_code)]
pub mod layout;

layout_cap_abi::export_layout_capability!(layout::handle);
