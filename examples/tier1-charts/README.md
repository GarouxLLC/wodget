# Wodget Charts Gallery (`examples/tier1-charts`)

Interactive showcase for the **Tier 1 Opinionated Local-SVG Charts Library** (`libraries/charts/`), compiled under `--target-profile=web-uix-1` and `compile-wasm` (`0 B app.js`, `0 B ses.js`).

## Architecture: How `libraries/charts/` Complements Wodget's Visualization Stack

Wodget separates statistical chart rendering from iterative graph/flow layout computation:

| Layer | Location | Execution Model | Best Fit |
| --- | --- | --- | --- |
| **Reusable Charts** | `libraries/charts/*.wodget` | Capability-free `.wodget` modules, pure Wodget geometry & local-only SVG (`B11`/`B13`), admitted `web-uix-1` CSS | Standard statistical charts (`BarChart`, `AreaLineChart`, `RadarChart`, `DonutChart`, `SparklineCard`) |
| **Visualization Atlas** | `examples/viz-d3/` | Application-specific multi-panel visualization patterns with brokered JSON datasets | Curated analytical dashboards & custom composite templates |
| **ConfinedWasm Spatial Layouts** | `examples/sankey-wasm-layout/` | Zero-import `ConfinedWasm` capability computing iterative topological coordinates + `.wodget` SVG display | Iterative graph & flow topologies (multi-stage Sankey, force-directed layouts, treemaps) |

Because `libraries/charts/` is completely capability-free, any Wodget application can import its components and pair them directly with `SparklineCard` KPI headers above a `ConfinedWasm` Sankey or force-graph view without granting any additional capabilities or adding JavaScript dependencies.

## Library Modules

- `libraries/charts/types.wodget` — Typed data schemas (`ChartTone`, `BarItem`, `SeriesPoint`, `LineSeries`, `RadarAxis`, `DonutSegment`, `SparkPoint`).
- `libraries/charts/math.wodget` — Pure deterministic scaling, nice axis ceilings, SVG path builders (`M`/`L`/`Z`), trig-based radar polygon geometry, donut `stroke-dasharray`/`stroke-dashoffset` math, and compact value formatting.
- `libraries/charts/bar-chart.wodget` — `BarChart` with rounded gradient bars, optional comparison bars, dashed gridlines, dim-siblings hover/selection polish, and `scaleY` reveal animation.
- `libraries/charts/area-line-chart.wodget` — `AreaLineChart` with multi-series vertical gradient fills, interactive series legend toggles, hover/focus markers, and a vertical selection guide line.
- `libraries/charts/radar-chart.wodget` — `RadarChart` with concentric web polygons, primary + benchmark comparison overlays, and interactive vertices.
- `libraries/charts/donut-chart.wodget` — `DonutChart` with deterministic SVG circle arcs, optional `center` KPI slot, and interactive percentage breakdown rows.
- `libraries/charts/sparkline.wodget` — `SparklineCard` compact KPI header with delta pill and gradient sparkline.
- `libraries/charts/styles.wodget` — Publication-grade light/dark (`prefers-color-scheme`) styling, tabular numerals, and `prefers-reduced-motion: reduce` support strictly admitted by `web-uix-1`.

## Commands

```bash
# Verify formatting
cargo run --locked -- fmt --check libraries/charts/types.wodget libraries/charts/math.wodget libraries/charts/bar-chart.wodget libraries/charts/area-line-chart.wodget libraries/charts/radar-chart.wodget libraries/charts/donut-chart.wodget libraries/charts/sparkline.wodget libraries/charts/styles.wodget examples/tier1-charts/app.wodget

# Type-check & admit under web-uix-1
cargo run --locked -- --root . --target-profile=web-uix-1 check examples/tier1-charts/app.wodget examples/tier1-charts/policy.json

# Compile to WebAssembly (0 B app.js, 0 B ses.js)
cargo run --locked -- --root . --target-profile=web-uix-1 compile-wasm examples/tier1-charts/app.wodget examples/tier1-charts/policy.json target/tier1-charts-wasm

# Run integration tests
cargo test --locked --test tier1_charts
```
