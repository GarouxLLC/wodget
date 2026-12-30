//! Pointer & keyboard drag-and-drop lazy adapter ES module (`has_drag`).
//!
//! Emitted as a standalone ES module (`adapters/drag.mjs`) and loaded lazily
//! by `dom-shell.mjs` only when declared in `manifest.dom_shell_features` and
//! a drag source/target attribute is mounted.

pub(super) const ADAPTER_MODULE_JS: &str = concat!(
    include_str!("assets/adapters/drag.mjs"),
    include_str!("assets/adapters/drag_drop_immediate.mjs"),
    include_str!("assets/adapters/drag_tail.mjs"),
);
pub(super) const STAGED_ADAPTER_MODULE_JS: &str = concat!(
    include_str!("assets/adapters/drag.mjs"),
    include_str!("assets/adapters/drag_drop_staged.mjs"),
    include_str!("assets/adapters/drag_tail.mjs"),
);
