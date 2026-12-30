//! Standalone lazy ES module Web Mercator (`EPSG:3857`) slippy-tile map
//! host-view adapter (`adapters/tile-map.mjs`, gated by `has_tile_map`).
//!
//! Confined to boundary B19 behind opaque `OP_SYNC_HOST`: zero `innerHTML`/`eval`,
//! policy-owned `tile_origin` and `tile_path_template` URL construction (strictly
//! clamped integer `{z}`, wrapped `{x}`, clamped `{y}` — never concatenating
//! actor text), bounded 256-entry LRU tile cache with parent-tile fallback,
//! HiDPI canvas, cursor-centered wheel zoom, drag-to-pan, double-click zoom,
//! on-canvas `+`/`-` controls, curved Bezier arcs, collision-aware label
//! placement, and bottom-right attribution pill.

pub(super) const ADAPTER_MODULE_JS: &str = concat!(
    include_str!("assets/adapters/tile_map.mjs"),
    include_str!("assets/adapters/tile_map_settings_immediate.mjs"),
    include_str!("assets/adapters/tile_map_source_before.mjs"),
    include_str!("assets/adapters/tile_map_source_immediate.mjs"),
    include_str!("assets/adapters/tile_map_key_before.mjs"),
    include_str!("assets/adapters/tile_map_key_immediate.mjs"),
    include_str!("assets/adapters/tile_map_load_before.mjs"),
    include_str!("assets/adapters/tile_map_load_immediate.mjs"),
    include_str!("assets/adapters/tile_map_event_before.mjs"),
    include_str!("assets/adapters/tile_map_event_immediate.mjs"),
    include_str!("assets/adapters/tile_map_update_before.mjs"),
    include_str!("assets/adapters/tile_map_update_immediate.mjs"),
    include_str!("assets/adapters/tile_map_tail.mjs"),
);
pub(super) const STAGED_ADAPTER_MODULE_JS: &str = concat!(
    include_str!("assets/adapters/tile_map.mjs"),
    include_str!("assets/adapters/tile_map_settings_staged.mjs"),
    include_str!("assets/adapters/tile_map_source_before.mjs"),
    include_str!("assets/adapters/tile_map_key_before.mjs"),
    include_str!("assets/adapters/tile_map_key_staged.mjs"),
    include_str!("assets/adapters/tile_map_load_before.mjs"),
    include_str!("assets/adapters/tile_map_load_staged.mjs"),
    include_str!("assets/adapters/tile_map_event_before.mjs"),
    include_str!("assets/adapters/tile_map_event_staged.mjs"),
    include_str!("assets/adapters/tile_map_update_before.mjs"),
    include_str!("assets/adapters/tile_map_update_staged.mjs"),
    include_str!("assets/adapters/tile_map_tail.mjs"),
);
