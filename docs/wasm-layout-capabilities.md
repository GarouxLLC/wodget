# Zero-Network WASM Layout Capabilities for Wodget & Platform

> **Scope & Claim Hygiene**: This document describes Wodget's catalog of
> `local_only` `ConfinedWasm` spatial layout capabilities compiled to
> `wasm32-unknown-unknown` with zero ambient imports (`allowed_imports: []`)
> and zero transport ports (`local_only: true`). It builds directly on
> Wodget's existing WebAssembly compilation target (`pn3.embed.wasm.confined.v1`,
> see [wasm-target.md](./wasm-target.md)) with **zero compiler or broker changes**.
> Layout modules, the actor VM, and `dom-shell.mjs` are backed by C1 test
> evidence only — not formally proved — and runtime confinement remains
> conditional on the explicit, unproved **`W-A1..W-A5`** premises. External
> APIs always retain server-side authorization.

---

## 1. Architecture Overview

Wodget actors omit unbounded loops, general recursion, and mutable heap graphs
so actor turns remain bounded and statically analyzable. Iterative spatial
layout algorithms (Gauss-Seidel Sankey relaxation, squarified treemaps,
Barnes-Hut force layouts, marching-squares contouring, tidy trees/circle packs,
chords, and geographic map projections) therefore run outside `.wodget` as
**`local_only` `ConfinedWasm` `query` capabilities**:

```mermaid
flowchart LR
    API["Backend API"] -->|"Brokered Query"| Actor["Wodget Actor (WASM)"]
    Actor -->|"Raw domain graph (JSON)"| Shell["dom-shell.mjs + Fetch Broker (local_only)"]
    Shell -->|"Fresh isolated WASM instance (0 imports, SHA-256 pinned)"| Cap["Layout WASM Module (e.g. sankey_layout_v1.wasm)"]
    Cap -->|"STATUS_COMPLETE_OK (rc=2): x/y/w/h + SVG path_d"| Shell
    Shell -->|"WIR TypeSpec schema check"| Actor
    Actor -->|"100% pure .wodget SVG + filters + inspector"| DOM["Browser SVG / HTML"]
```

- **100% of visual display, styling, filtering, path isolation, and tooltips**
  stay in `.wodget` actors and `.wodget` stylesheets.
- **Spatial computation** executes in a fresh, zero-import, zero-network
  linear-memory WebAssembly instance per call (`cap_dispose()` runs in
  `finally`).
- **Zero `app.js`, zero `ses.js`**: bundles ship strict `'wasm-unsafe-eval'`
  CSP and classify under `pn3.embed.wasm.confined.v1`
  (`applicable_conditional`, `ses_required: false`) when paired with
  `ConfinedWasm` neutral API capabilities.

---

## 2. Confinement & ABI v1 Guarantees

| Property | Enforcement Mechanism |
| :--- | :--- |
| **Zero ambient imports** | `allowed_imports: []` in binding manifest; `verifyWasmCapability()` inspects `WebAssembly.Module.imports(mod)` and fails closed with `CAP_FORBIDDEN_IMPORT` on any import. |
| **Zero network authority** | Contract declares zero `family: "transport"` ports -> compiler emits `local_only: true` (`ORIGIN_NONE = 0`, `METHOD_NONE = 255`, `CREDENTIALS_NONE = 255`). If a module ever returns `STATUS_NEED_TRANSPORT (rc = 1)`, `dom-shell.mjs` rejects as `denied` with zero `fetch()` calls. |
| **SHA-256 binary pinning** | `trust: "confined_wasm"` requires a 64-hex `source_digest`. `preloadWasmCapabilities()` copies a private `rawBytes.slice()` snapshot and checks SHA-256 during `mount()` before `actor_mount` (`CAP_DIGEST_MISMATCH`). |
| **Zero cross-call leakage** | `runWasmCapability()` instantiates a fresh linear-memory WASM instance per invocation and calls `cap_dispose()` in `finally`. |
| **Typed output validation** | WASM capability returns pass `brokerReturn` in `dom-shell.mjs` (`broker_check_data` is used for injected JS capabilities) and strict `WIR1` `TypeSpec` validation in `actor-wasm-runtime` before reaching actor state. |
| **Deterministic & bounded** | Zero RNG or hash-map iteration ordering (`BTreeMap` / sorted indices only); explicit hard caps on nodes, links, iterations, and input/output byte budgets return `STATUS_COMPLETE_ERR (rc = 3)` instead of trapping. |

### Local-Only WASM Capability ABI v1 Exports

| Export | Signature | Contract |
| :--- | :--- | :--- |
| `memory` | `Memory` | WASM linear memory (`-zstack-size=65536`, 2-page / 128 KiB initial). |
| `cap_abi_version` | `() -> u32` | Returns `1`. |
| `cap_input_ptr` | `(len: u32) -> u32` | Reserves `len` bytes (`<= 1_048_576`) and returns pointer, or `0` on budget refusal. |
| `cap_output_ptr` | `() -> u32` | Pointer to UTF-8 JSON output produced by `cap_start`. |
| `cap_output_len` | `() -> u32` | Byte length of UTF-8 JSON output (`<= 2_097_152`). |
| `cap_start` | `(op_id: u32, arg_len: u32) -> i32` | Parses input JSON, computes layout, writes output JSON, returns `2` (`STATUS_COMPLETE_OK`) or `3` (`STATUS_COMPLETE_ERR`). Returning `1` (`STATUS_NEED_TRANSPORT`) is forbidden on `local_only` routes. |
| `cap_dispose` | `() -> i32` | Clears internal buffers and returns `0`. |

---

## 3. Layout Module Catalog & Exact `.wodget` Contracts

Each layout family ships as an independent, versioned `wasm32-unknown-unknown`
module (`<= 50 KB` raw / `<= 20 KB` gzip) for minimal downloads and
least-privilege SHA-256 pinning.

---

### Module 1: `platform.layout.sankey.v1` — Multi-Stage Relaxed Sankey

- **Algorithm**: Explicit or topological stage assignment, flow-conserving
  node summation, iterative Gauss-Seidel vertical relaxation and barycentric
  crossing minimization (`iterations <= 64`), sorted link offset stacking,
  cubic-Bézier centerline `path_d` (`M ... C ...`), and precomputed multi-hop
  `upstream_ids` / `downstream_ids` closures for O(1) hover/click isolation.
- **Hard Bounds**: `max_nodes = 500`, `max_links = 2_000`, `max_stages = 16`,
  `max_iterations = 64`. Rejects negative link weights and cycles with
  `invalid_input`.
- **Worked Reference App**:
  [examples/sankey-wasm-layout/](../examples/sankey-wasm-layout/app.wodget),
  [examples/sankey_wasm_layout_demo.rs](../examples/sankey_wasm_layout_demo.rs),
  and [tests/sankey_wasm_layout.rs](../tests/sankey_wasm_layout.rs).

```wodget
record SankeyRawNode {
  id: text;
  label: text;
  stage: number;
  group: text;
}
record SankeyRawLink {
  id: text;
  source: text;
  target: text;
  value: number;
}
record SankeyLayoutInput {
  width: number;
  height: number;
  node_width: number;
  node_padding: number;
  iterations: number;
  nodes: list<SankeyRawNode>;
  links: list<SankeyRawLink>;
}
record SankeyNodeBox {
  id: text;
  stage: number;
  value: number;
  x: number;
  y: number;
  w: number;
  h: number;
  upstream_ids: list<text>;
  downstream_ids: list<text>;
}
record SankeyLinkRibbon {
  id: text;
  source: text;
  target: text;
  value: number;
  stroke_width: number;
  y0: number;
  y1: number;
  path_d: text;
}
record SankeyLayoutOutput {
  nodes: list<SankeyNodeBox>;
  links: list<SankeyLinkRibbon>;
}

capability compute_sankey query(SankeyLayoutInput) -> SankeyLayoutOutput;
```

---

### Module 2: `platform.layout.treemap.v1` — Squarified Hierarchical Treemap

- **Algorithm**: Bruls–Huizing–van Wijk squarified strip packing (plus
  `"binary"` and `"slice_dice"` tiling modes) with configurable outer/inner
  padding and parent header inset heights.
- **Hard Bounds**: `max_nodes = 2_000`, `max_depth = 8`. Rejects negative
  values and cyclic `parent_id` references.

```wodget
record TreemapRawItem {
  id: text;
  parent_id: text;
  value: number;
}
record TreemapLayoutInput {
  width: number;
  height: number;
  padding_outer: number;
  padding_inner: number;
  header_height: number;
  tiling: text;
  items: list<TreemapRawItem>;
}
record TreemapGroupBox {
  id: text;
  depth: number;
  value: number;
  x: number;
  y: number;
  w: number;
  h: number;
}
record TreemapLeafBox {
  id: text;
  parent_id: text;
  value: number;
  share_pct: number;
  x: number;
  y: number;
  w: number;
  h: number;
}
record TreemapLayoutOutput {
  groups: list<TreemapGroupBox>;
  leaves: list<TreemapLeafBox>;
}

capability compute_treemap query(TreemapLayoutInput) -> TreemapLayoutOutput;
```

---

### Module 3: `platform.layout.force.v1` — Deterministic Barnes-Hut Force Layout

- **Algorithm**: Deterministic phyllotaxis seeding (or caller-supplied initial
  `(x, y)`), velocity-Verlet integrator with Barnes-Hut quadtree
  ($O(N \log N)$, $\theta = 0.9$), Hooke link springs, centering gravity, circle
  collision resolution, and pinned nodes (`fixed: bool`).
- **Hard Bounds**: `max_nodes = 2_000`, `max_links = 8_000`,
  `max_iterations = 300`.
- **Optional-Field Semantics**: Omit `x` and `y` on `ForceRawNode` (or declare
  `option<number>` and pass `null`) to use deterministic phyllotaxis seeding —
  passing `0, 0` supplies explicit initial coordinates and initializes node
  positions at `(0, 0)` (set `fixed: true` to pin a node in place). Optional
  numeric/boolean fields (`radius`, `fixed`, `weight`, `charge`,
  `link_distance`, `gravity`, `collision_pad`, `iterations`) may likewise be
  omitted or `null` to accept module defaults.

```wodget
record ForceRawNode {
  id: text;
  radius: number;
  x: option<number>;   // omit or pass null for phyllotaxis seeding (0, 0 initializes at (0, 0))
  y: option<number>;   // omit or pass null for phyllotaxis seeding (0, 0 initializes at (0, 0))
  fixed: bool;
}
record ForceRawLink {
  source: text;
  target: text;
  weight: number;
}
record ForceLayoutInput {
  width: number;
  height: number;
  charge: number;
  link_distance: number;
  gravity: number;
  collision_pad: number;
  iterations: number;
  nodes: list<ForceRawNode>;
  links: list<ForceRawLink>;
}
record ForceNodePos {
  id: text;
  x: number;
  y: number;
}
record ForceBounds {
  min_x: number;
  min_y: number;
  max_x: number;
  max_y: number;
}
record ForceLayoutOutput {
  nodes: list<ForceNodePos>;
  bounds: ForceBounds;
  view_box: text;
}

capability compute_force query(ForceLayoutInput) -> ForceLayoutOutput;
```

---

### Module 4: `platform.layout.contour.v1` — Marching-Squares Contours & KDE

- **Algorithm**: Supports both direct scalar-grid marching-squares isolines /
  closed isobands (`mode: "grid"`) and 2D Gaussian Kernel Density Estimation
  over `(x, y)` scatter points (`mode: "kde"`).
- **Hard Bounds**: `max_grid_cells = 16_384` (128×128), `max_points = 5_000`,
  `max_levels = 32`.
- **Optional-Field Semantics**:
  - Omit `levels` (or declare `option<list<number>>` and pass `null`) to compute
    8 automatic threshold levels; passing an empty list `[]` requests zero
    thresholds and returns empty `{ bands: [], lines: [] }`.
  - In `"kde"` mode, pass a strictly positive `bandwidth > 0` (or omit / pass
    `null` for the automatic default); passing `0` fails with `invalid_input`
    (`bandwidth must be positive`).
  - `"grid"` mode requires `cols`, `rows`, and `values` (`rows * cols` entries);
    `"kde"` mode requires `points` (optional per-point `weight`, default `1`)
    and accepts optional `cols`/`rows` (default `64`, max `128`) and optional
    domain bounds `x_min`, `x_max`, `y_min`, `y_max`.

```wodget
record ContourPoint {
  x: number;
  y: number;
}
record ContourLayoutInput {
  mode: text;
  width: number;
  height: number;
  cols: number;
  rows: number;
  bandwidth: option<number>;       // positive (> 0) in "kde" mode, or omit/null for default
  levels: option<list<number>>;    // omit or pass null for 8 auto-levels ([] returns empty)
  values: list<number>;            // used in "grid" mode (length = rows * cols)
  points: list<ContourPoint>;      // used in "kde" mode
}
record ContourPath {
  level_idx: number;
  threshold: number;
  path_d: text;
}
record ContourLayoutOutput {
  bands: list<ContourPath>;
  lines: list<ContourPath>;
}

capability compute_contour query(ContourLayoutInput) -> ContourLayoutOutput;
```

---

### Module 5: `platform.layout.hierarchy.v1` — Tidy Tree, Dendrogram, Sunburst & Circle Pack

- **Algorithm**: Four flat-table hierarchy layouts selected by `mode` (or by
  `op_id` `0..3` when `mode` is omitted):
  - `"tree"` (`op_id = 0`): Reingold–Tilford linear/radial tidy tree +
    cubic-Bézier link `path_d`.
  - `"cluster"` (`op_id = 1`): Leaf-aligned dendrogram + cubic-Bézier link
    `path_d`.
  - `"sunburst"` (`op_id = 2`): Radial partition arcs (`x0`, `x1`, `y0`, `y1`,
    `arc_d`, `label_x`, `label_y`, `angle_deg`; no `links`).
  - `"pack"` (`op_id = 3`): Front-chain circle packing (`cx`, `cy`, `r`; no
    `links`).
- **Hard Bounds**: `max_nodes = 2_000`, `max_depth = 16`.
- **Optional Input Fields & Per-Mode Output Contracts**: `HierarchyLayoutInput`
  accepts optional `mode` (`"tree" | "cluster" | "sunburst" | "pack"`),
  `orientation` (`"horizontal"` default, `"vertical"`, or `"radial"`, used by
  `"tree"`/`"cluster"`), `padding` (default `0`), and `inner_radius` (default
  `0`, used by `"sunburst"`), and reads either `nodes` or `items`. Because
  `WIR1` `TypeSpec::Record` enforces exact output field names and counts, bind
  each mode shape to its matching output record and `op_id`.

```wodget
record HierarchyRawNode {
  id: text;
  parent_id: text;
  value: number;
}
record HierarchyLayoutInput {
  mode: option<text>;          // "tree" | "cluster" | "sunburst" | "pack" (or omit to use op_id 0..3)
  orientation: option<text>;   // "horizontal" (default) | "vertical" | "radial" (tree/cluster)
  width: number;
  height: number;
  padding: option<number>;
  inner_radius: option<number>; // sunburst center cutout radius (default 0)
  nodes: list<HierarchyRawNode>;
}

// --- Modes "tree" (op_id = 0) and "cluster" (op_id = 1) ---
record HierarchyTreeNode {
  id: text;
  parent_id: text;
  depth: number;
  value: number;
  x: number;
  y: number;
}
record HierarchyLinkGeom {
  source: text;
  target: text;
  path_d: text;
}
record HierarchyTreeOutput {
  nodes: list<HierarchyTreeNode>;
  links: list<HierarchyLinkGeom>;
}

// --- Mode "sunburst" (op_id = 2; no `links` field) ---
record HierarchySunburstNode {
  id: text;
  parent_id: text;
  depth: number;
  value: number;
  x0: number;
  x1: number;
  y0: number;
  y1: number;
  arc_d: text;
  label_x: number;
  label_y: number;
  angle_deg: number;
}
record HierarchySunburstOutput {
  nodes: list<HierarchySunburstNode>;
}

// --- Mode "pack" (op_id = 3; no `links` field) ---
record HierarchyPackNode {
  id: text;
  parent_id: text;
  depth: number;
  value: number;
  cx: number;
  cy: number;
  r: number;
}
record HierarchyPackOutput {
  nodes: list<HierarchyPackNode>;
}

capability compute_hierarchy_tree query(HierarchyLayoutInput) -> HierarchyTreeOutput;         // op_id: 0
capability compute_hierarchy_cluster query(HierarchyLayoutInput) -> HierarchyTreeOutput;      // op_id: 1
capability compute_hierarchy_sunburst query(HierarchyLayoutInput) -> HierarchySunburstOutput; // op_id: 2
capability compute_hierarchy_pack query(HierarchyLayoutInput) -> HierarchyPackOutput;         // op_id: 3
```

---

### Module 6: `platform.layout.chord.v1` — Chord / Flow Ribbon Diagram

- **Algorithm**: Angular group arc partitioning with configurable `pad_angle`,
  crossing-minimizing ribbon sorting, outer group arc `path_d`, interior
  quadratic-Bézier ribbon `path_d`, and label anchors `(label_x, label_y, angle_deg)`.
- **Hard Bounds**: `max_groups = 64` (square $N \times N$ `matrix`, up to
  `4_096` entries).
- **Optional Input Fields**: `width`, `height`, and `matrix` are required;
  `labels` (length must match `matrix` dimension; defaults to `"0"`, `"1"`, ...),
  `label_offset` (default `10`), `pad_angle` (default `0.04`), `inner_radius`
  (default `outer_radius * 0.88`), and `outer_radius` (default derived from
  `min(width, height)`) may be omitted or passed as `null`.

```wodget
record ChordLayoutInput {
  width: number;
  height: number;
  matrix: list<list<number>>;
  labels: option<list<text>>;
  label_offset: option<number>;
  pad_angle: option<number>;
  inner_radius: option<number>;
  outer_radius: option<number>;
}
record ChordGroupArc {
  index: number;
  label: text;
  value: number;
  start_angle: number;
  end_angle: number;
  path_d: text;
  label_x: number;
  label_y: number;
  angle_deg: number;
}
record ChordRibbonGeom {
  source: number;
  target: number;
  source_value: number;
  target_value: number;
  source_start_angle: number;
  source_end_angle: number;
  target_start_angle: number;
  target_end_angle: number;
  path_d: text;
}
record ChordLayoutOutput {
  cx: number;
  cy: number;
  inner_radius: number;
  outer_radius: number;
  groups: list<ChordGroupArc>;
  ribbons: list<ChordRibbonGeom>;
}

capability compute_chord query(ChordLayoutInput) -> ChordLayoutOutput;
```

---

### Module 7: `platform.layout.geo_project.v1` — Local Map Projection & Simplification

- **Algorithm**: Pure mathematical map projection (`"mercator"`, `"albers_usa"`,
  `"equal_earth"`, `"orthographic"`), Ramer–Douglas–Peucker vertex
  simplification, and automatic `fit_extent` scaling over local polygon rings
  passed from the actor's data query (zero tile fetches, zero external GeoJSON
  fetches).
- **Hard Bounds**: `max_features = 1_000`, `max_vertices = 50_000`.
- **Optional Input Fields**: `width`, `height`, and `features` are required
  (each feature's `rings` is `list<list<GeoCoord>>`, with no wrapper record);
  `projection` (default `"equal_earth"`), `padding` (default `0`),
  `simplify_tolerance` (default `0`), `center_lon` (default `0`), `center_lat`
  (default `0`), and `fit_extent` (default `true`) may be omitted or passed as
  `null`.

```wodget
record GeoCoord {
  lon: number;
  lat: number;
}
record GeoRawFeature {
  id: text;
  rings: list<list<GeoCoord>>;
}
record GeoProjectInput {
  width: number;
  height: number;
  projection: option<text>;
  padding: option<number>;
  simplify_tolerance: option<number>;
  center_lon: option<number>;
  center_lat: option<number>;
  fit_extent: option<bool>;
  features: list<GeoRawFeature>;
}
record GeoBounds {
  min_x: number;
  min_y: number;
  max_x: number;
  max_y: number;
}
record GeoProjectedFeature {
  id: text;
  path_d: text;
  cx: number;
  cy: number;
}
record GeoProjectOutput {
  view_box: text;
  bounds: GeoBounds;
  features: list<GeoProjectedFeature>;
}

capability compute_geo_project query(GeoProjectInput) -> GeoProjectOutput;
```

---

## 4. `policy.json` Fragment

Reference any layout module in `policy.json` using `"transport": "neutral"` and
its catalog binding ID:

```json
{
  "providers": {
    "compute_sankey": {
      "transport": "neutral",
      "configuration": {
        "binding": "platform.layout.sankey.v1",
        "export": "compute_sankey"
      }
    }
  },
  "operations": {
    "compute_sankey": {
      "kind": "query",
      "input": { "record": "SankeyLayoutInput" },
      "output": { "record": "SankeyLayoutOutput" },
      "binding": "compute_sankey",
      "invalidates": []
    }
  },
  "actors": {
    "sankey_studio": {
      "reads": [],
      "uses": ["load_scenario", "compute_sankey"]
    }
  }
}
```

---

## 5. `provider-package.json` & `provider-approval.json` Shapes

Every layout capability is admitted as a standard `pn2` / `pn_value1` neutral
binding with `trust: "confined_wasm"`, `allowed_imports: []`, and only
invocation ports (`pn.identity`, `pn.completion` — **zero** `transport` ports):

### `provider-package.json` (excerpt for `platform.layout.sankey.v1`)

```json
{
  "schema_version": 1,
  "contracts": {
    "<contract-sha256>": {
      "schema_version": 1,
      "abi": "pn2",
      "codec": "pn_value1",
      "schemas": {
        "SankeyRawNode": {
          "kind": "record",
          "fields": {
            "id": { "kind": "text" },
            "label": { "kind": "text" },
            "stage": { "kind": "number" },
            "group": { "kind": "text" }
          }
        },
        "SankeyRawLink": {
          "kind": "record",
          "fields": {
            "id": { "kind": "text" },
            "source": { "kind": "text" },
            "target": { "kind": "text" },
            "value": { "kind": "number" }
          }
        },
        "SankeyLayoutInput": {
          "kind": "record",
          "fields": {
            "width": { "kind": "number" },
            "height": { "kind": "number" },
            "node_width": { "kind": "number" },
            "node_padding": { "kind": "number" },
            "iterations": { "kind": "number" },
            "nodes": { "kind": "list", "item": { "kind": "named", "name": "SankeyRawNode" } },
            "links": { "kind": "list", "item": { "kind": "named", "name": "SankeyRawLink" } }
          }
        },
        "SankeyNodeBox": {
          "kind": "record",
          "fields": {
            "id": { "kind": "text" },
            "stage": { "kind": "number" },
            "value": { "kind": "number" },
            "x": { "kind": "number" },
            "y": { "kind": "number" },
            "w": { "kind": "number" },
            "h": { "kind": "number" },
            "upstream_ids": { "kind": "list", "item": { "kind": "text" } },
            "downstream_ids": { "kind": "list", "item": { "kind": "text" } }
          }
        },
        "SankeyLinkRibbon": {
          "kind": "record",
          "fields": {
            "id": { "kind": "text" },
            "source": { "kind": "text" },
            "target": { "kind": "text" },
            "value": { "kind": "number" },
            "stroke_width": { "kind": "number" },
            "y0": { "kind": "number" },
            "y1": { "kind": "number" },
            "path_d": { "kind": "text" }
          }
        },
        "SankeyLayoutOutput": {
          "kind": "record",
          "fields": {
            "nodes": { "kind": "list", "item": { "kind": "named", "name": "SankeyNodeBox" } },
            "links": { "kind": "list", "item": { "kind": "named", "name": "SankeyLinkRibbon" } }
          }
        }
      },
      "operations": {
        "compute_sankey": {
          "kind": "query",
          "input": { "kind": "named", "name": "SankeyLayoutInput" },
          "output": { "kind": "named", "name": "SankeyLayoutOutput" },
          "ports": [
            { "id": "pn.identity", "direction": "ingress", "family": "identity", "schema": { "kind": "text" } },
            { "id": "pn.completion", "direction": "ingress", "family": "completion", "schema": { "kind": "bool" } }
          ],
          "limits": { "bytes": 67108864, "nodes": 1000000, "depth": 64, "items": 100000 },
          "errors": "host_failure1",
          "retry": "no_automatic_retry"
        }
      }
    }
  },
  "bindings": {
    "platform.layout.sankey.v1": {
      "schema_version": 1,
      "id": "platform.layout.sankey.v1",
      "abi": "pn2",
      "codec": "pn_value1",
      "delivery": "runtime",
      "trust": "confined_wasm",
      "instance_scope": "invocation",
      "implementation_digest": "<64-hex-sha256-of-sankey_layout_v1.wasm>",
      "source_digest": "<64-hex-sha256-of-sankey_layout_v1.wasm>",
      "allowed_imports": [],
      "configuration": {
        "contract_digest": "<contract-sha256>",
        "schema": { "kind": "bool" },
        "custody": "browser",
        "value": { "tag": "bool", "value": false }
      },
      "exports": {
        "compute_sankey": {
          "contract_digest": "<contract-sha256>",
          "operation": "compute_sankey",
          "ports": {
            "pn.identity": {
              "direction": "ingress",
              "family": "identity",
              "audience": "current_invocation",
              "destination": "host:invocation",
              "plan_digest": "<invocation-plan-sha256>"
            },
            "pn.completion": {
              "direction": "ingress",
              "family": "completion",
              "audience": "current_invocation",
              "destination": "host:invocation",
              "plan_digest": "<invocation-plan-sha256>"
            }
          }
        }
      }
    }
  }
}
```

### `provider-approval.json` (excerpt)

```json
{
  "schema_version": 2,
  "bindings": {
    "platform.layout.sankey.v1": {
      "digest": "<binding-sha256>",
      "delivery": "runtime",
      "trust": "confined_wasm",
      "exports": {
        "compute_sankey": {
          "contract_digest": "<contract-sha256>",
          "operation": "compute_sankey",
          "kind": "query",
          "limits": { "bytes": 67108864, "nodes": 1000000, "depth": 64, "items": 100000 },
          "ports": {
            "pn.identity": {
              "direction": "ingress",
              "family": "identity",
              "audience": "current_invocation",
              "destination": "host:invocation",
              "plan_digest": "<invocation-plan-sha256>"
            },
            "pn.completion": {
              "direction": "ingress",
              "family": "completion",
              "audience": "current_invocation",
              "destination": "host:invocation",
              "plan_digest": "<invocation-plan-sha256>"
            }
          }
        }
      }
    }
  },
  "actors": {
    "sankey_studio": {
      "compute_sankey": {
        "binding": "platform.layout.sankey.v1",
        "export": "compute_sankey"
      }
    }
  }
}
```

### Compile-Time Admission Command

```text
wodget --target=wasm --embed --value-profile=complete \
  providers-compile app.wodget policy.json provider-package.json provider-approval.json out/
```

No `--provider-plan` transport plan file is needed for `local_only` layout
exports. When an app combines backend API queries with layout capabilities,
supply `--provider-plan=<plan.json>` only for the network-bearing API exports.

---

## 6. Platform & MCP Discovery / Auto-Approval Workflow

Platform's authoring MCP server exposes the 7 layout modules alongside external
API integrations under category `"platform_layout"` (e.g. via
`list_integrations` / `get_integration_contract` or `list_layout_capabilities`):

1. **Discovery**: Lists catalog IDs (`platform.layout.sankey.v1` ..
   `platform.layout.geo_project.v1`), hard input bounds, expected artifact
   sizes, and recommended SVG chart use cases.
2. **Contract Retrieval**: Returns:
   - The exact `.wodget` `record` + `capability` declarations to paste into
     `app.wodget`.
   - The matching `policy.json` `providers` + `operations` fragment.
   - A starter `.wodget` SVG template wiring raw domain query data into the
     layout capability with hover/click highlighting and custom inspector views.
3. **Zero-Friction Auto-Approval**: Because every layout module declares zero
   transport ports (`local_only: true`, zero outward network or data egress)
   and `allowed_imports: []` with a platform-pinned `source_digest`, Platform's
   build pipeline can merge the pre-signed binding/approval entry automatically
   without prompting end-users for third-party API consent.

---

## 7. Host `mount()` Integration

The host page mounts the compiled WASM bundle via `dom-shell.mjs` and maps each
referenced layout binding (or operation) to its immutable static `.wasm` URL:

```js
import { mount } from '/apps/sankey/dom-shell.mjs';

const handle = await mount(document.getElementById('app'), {
  config: '/apps/sankey/manifest.json',
  wir: '/apps/sankey/app.wir',
  actorWasm: '/runtime/actor_wasm_runtime_core.wasm',
  brokerWasm: '/runtime/fetch_broker_wasm.wasm',
  capabilities: {
    'platform.layout.sankey.v1': {
      kind: 'wasm',
      url: '/platform-caps/sankey-layout-v1.wasm',
    },
    // Multi-op bindings (such as platform.layout.hierarchy.v1) map operation names to op_ids via `opIds`:
    // 'platform.layout.hierarchy.v1': {
    //   kind: 'wasm',
    //   url: '/platform-caps/hierarchy-layout-v1.wasm',
    //   opIds: { compute_hierarchy_tree: 0, compute_hierarchy_cluster: 1, compute_hierarchy_sunburst: 2, compute_hierarchy_pack: 3 },
    // },
    // Real backend API capabilities sit alongside seamlessly
    'sankey.scenario_api.v1': {
      kind: 'wasm',
      url: '/platform-caps/gateway-capability-v1.wasm',
      plan: scenarioApiPlan,
      opId: 0,
    },
  },
});
```

During `mount()`, `dom-shell.mjs` automatically:
1. Preloads `/platform-caps/sankey-layout-v1.wasm` before `actor_mount` runs.
2. Copies a private `rawBytes.slice()` snapshot and checks SHA-256 against
   `manifest.json`'s authoritative `source_digest` (`CAP_DIGEST_MISMATCH`).
3. Verifies `WebAssembly.Module.imports(mod).length === 0` against
   `allowed_imports: []` (`CAP_FORBIDDEN_IMPORT`).
4. Enforces `local_only: true` in `runWasmCapability()` and
   `fetch_broker_wasm.wasm` so any rogue `STATUS_NEED_TRANSPORT (rc = 1)`
   attempt fails closed as `denied` with zero `fetch()` calls.

---

## 8. Running the Sample & Verification Suite

```text
# 1. Deterministic Rust compiler, admission, and confinement tests
cargo test --locked --test sankey_wasm_layout

# 2. Live headless Chromium CDP E2E + all 5 security negative controls
#    (requires built actor_wasm_runtime_core.wasm, fetch_broker_wasm.wasm,
#     gateway_capability_wasm.wasm, and sankey_layout_v1.wasm)
cargo test --locked --test sankey_wasm_layout -- --ignored --nocapture

# 3. Run the local interactive demo server (default http://127.0.0.1:8791/)
cargo run --locked --example sankey_wasm_layout_demo -- 8791
```
