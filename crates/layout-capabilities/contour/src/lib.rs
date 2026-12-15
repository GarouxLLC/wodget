//! `platform.layout.contour.v1` — Marching-Squares Contours & 2D Gaussian KDE WASM layout module.

#[forbid(unsafe_code)]
pub mod layout;

layout_cap_abi::export_layout_capability!(layout::handle);
