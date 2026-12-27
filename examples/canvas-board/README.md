# Spatial Whiteboard (`examples/canvas-board`)

Demonstrates the `canvas_board` host view adapter (`<host capability="render_board">`).

The `board` actor owns the full list of nodes, edges, selection state, and active tool. On every state change, it passes a typed `BoardScene` record into the adapter. User interactions on the canvas return typed `BoardEvent` records (`select`, `select_edge`, `move_node`, `resize_node`, `edit_node_title`, `edit_node_body`, `edit_edge_label`, `add_node`, `connect`, `delete_node`, `delete_edge`, `clear_selection`) that the actor applies to its state.

## Interactions

- **Move and resize:** Drag any sticky note, card, or frame to move it; drag any of the four corner handles on a selected item to resize it.
- **Inline text editing:** Double-click a box title, body, frame header, or arrow label to edit text directly on the canvas.
- **Pan and zoom:** Pinch on a trackpad or touchscreen, scroll with a mouse wheel, or use the Pan tool and toolbar buttons.
- **Connect and inspect:** Switch to Connect mode to draw arrows between items, or use the side panel to edit properties, reverse arrows, or delete items.

## Commands

```text
cargo run --locked -- --root . --target-profile=web-uix-1 check examples/canvas-board/app.wodget examples/canvas-board/policy.json
cargo run --locked -- --root . --target-profile=web-uix-1 compile-wasm examples/canvas-board/app.wodget examples/canvas-board/policy.json target/canvas-board
```
