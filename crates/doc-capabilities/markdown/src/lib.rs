//! `platform.doc.markdown.v1` — Zero-import local-only ConfinedWasm document
//! capability providing Markdown/plain parsing, export, pure edit command
//! normalization, and range validation over ordinary Wodget records.

#[forbid(unsafe_code)]
pub mod engine;

layout_cap_abi::export_layout_capability!(engine::handle);
