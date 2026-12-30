//! Standalone lazy ES module Canvas host-view adapter (`adapters/canvas.mjs`,
//! gated by `has_canvas`).
//!
//! Confined to boundary B19 behind opaque `OP_SYNC_HOST`: zero network access,
//! zero innerHTML/eval, hi-DPI Canvas 2D scatter plot with cursor-centered
//! wheel zoom, drag pan, hover crosshair & tooltip, smart label collision
//! avoidance, and keyboard selection.

pub(super) const ADAPTER_MODULE_JS: &str = include_str!("assets/adapters/canvas.mjs");
