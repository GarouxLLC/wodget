//! Standalone lazy ES module spatial whiteboard host-view adapter
//! (`adapters/canvas-board.mjs`, gated by `has_canvas_board`).
//!
//! Confined to boundary B19 behind opaque `OP_SYNC_HOST`: zero network access,
//! zero innerHTML/eval, hi-DPI Canvas 2D spatial board with infinite dot grid,
//! cursor-centered wheel zoom, pan, 60 fps sticky-note/card/frame dragging and
//! 4-corner handle resizing with optional grid snap, rubber-band edge creation
//! (`connect` tool), clickable/selectable arrows, seamless transparent in-place
//! editing directly inside box titles, bodies, frame headers, and arrow pills,
//! and keyboard navigation/deletion.

pub(super) const ADAPTER_MODULE_JS: &str = include_str!("assets/adapters/canvas_board.mjs");
