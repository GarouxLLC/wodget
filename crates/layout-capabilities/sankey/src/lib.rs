//! `platform.layout.sankey.v1` — Multi-Stage Relaxed Sankey WASM layout module.

#[forbid(unsafe_code)]
pub mod layout;

layout_cap_abi::export_layout_capability!(layout::handle);
