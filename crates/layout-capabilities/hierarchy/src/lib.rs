//! `platform.layout.hierarchy.v1` — Tidy Tree, Dendrogram, Sunburst & Circle Pack WASM layout module.

#[forbid(unsafe_code)]
pub mod layout;

layout_cap_abi::export_layout_capability!(layout::handle);
