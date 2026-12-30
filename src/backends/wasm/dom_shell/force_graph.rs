//! Standalone lazy ES module Force-Directed Graph host-view adapter
//! (`adapters/force-graph.mjs`, gated by `has_force_graph`).
//!
//! Confined to boundary B19 behind opaque `OP_SYNC_HOST`: zero network access,
//! zero innerHTML/eval, owned Canvas 2D rendering with Velocity-Verlet physics,
//! pointer drag-to-pin, double-click unpin, cursor-centered wheel zoom, canvas
//! pan, hover inspection, and keyboard navigation.

pub(super) const ADAPTER_MODULE_JS: &str = concat!(
    include_str!("assets/adapters/force_graph.mjs"),
    include_str!("assets/adapters/force_graph_action_immediate.mjs"),
    include_str!("assets/adapters/force_graph_scene_before.mjs"),
    include_str!("assets/adapters/force_graph_scene_immediate.mjs"),
    include_str!("assets/adapters/force_graph_tail.mjs"),
);
pub(super) const STAGED_ADAPTER_MODULE_JS: &str = concat!(
    include_str!("assets/adapters/force_graph.mjs"),
    include_str!("assets/adapters/force_graph_action_staged.mjs"),
    include_str!("assets/adapters/force_graph_scene_before.mjs"),
    include_str!("assets/adapters/force_graph_scene_staged.mjs"),
    include_str!("assets/adapters/force_graph_tail.mjs"),
);
