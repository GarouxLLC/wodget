//! Standalone lazy ES module Force-Directed Graph host-view adapter
//! (`adapters/force-graph.mjs`, gated by `has_force_graph`).
//!
//! Confined to boundary B19 behind opaque `OP_SYNC_HOST`: zero network access,
//! zero innerHTML/eval, owned Canvas 2D rendering with Velocity-Verlet physics,
//! pointer drag-to-pin, double-click unpin, cursor-centered wheel zoom, canvas
//! pan, hover inspection, and keyboard navigation.

pub(super) const ADAPTER_MODULE_JS: &str = include_str!("assets/adapters/force_graph.mjs");
