# Charts and Data Visualizations (`examples/viz-gallery`)

Combines Wodget's chart and data visualization layers in one WebAssembly example:

1. **SVG Charts (`libraries/charts/*.wodget`)** — Capability-free local-SVG chart components: `SparklineCard`, `BarChart`, `AreaLineChart`, `RadarChart`, and `DonutChart`.
2. **Force-Directed Graph (`force_graph` host view adapter)** — Interactive physics network graph with node dragging, pinning, 1-hop neighborhood isolation, arrow and label toggles, and camera reset.
3. **Canvas Scatter Plot (`canvas_points` host view adapter)** — Scatter plot with hover crosshair and tooltip, pinch/wheel zoom up to 8×, drag pan, label de-collision, region filtering, and switchable X/Y metric projections linked to actor state.
4. **Sankey Flow and Squarified Treemap** — Local-SVG flow isolation and hierarchical area tiles demonstrating the rendering surface for `local_only` WebAssembly layout capabilities (`crates/layout-capabilities/*`: `sankey`, `treemap`, `force`, `contour`, `hierarchy`, `chord`).
5. **World Tile Map (`tile_map` host view adapter)** — Slippy-tile world basemap using public-domain NASA GIBS Blue Marble imagery (`min_zoom: 1`, `max_zoom: 8`) configured via policy `tile_origin` with clickable hubs, curved routes, and camera controls.

For the interactive spatial whiteboard (`canvas_board`), see `examples/canvas-board/`.

## Commands

```text
cargo run --locked -- --root . --target-profile=web-uix-1 check examples/viz-gallery/app.wodget examples/viz-gallery/policy.json
cargo run --locked -- --root . --target-profile=web-uix-1 compile-wasm examples/viz-gallery/app.wodget examples/viz-gallery/policy.json target/viz-gallery
```
