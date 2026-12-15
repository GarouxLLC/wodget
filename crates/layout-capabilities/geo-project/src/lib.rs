//! `platform.layout.geo_project.v1` — Local Map Projection & Simplification WASM layout module.

#[forbid(unsafe_code)]
pub mod layout;

layout_cap_abi::export_layout_capability!(layout::handle);
