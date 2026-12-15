# Two-WASM-Module Actor vs. Classic JS+SES Head-to-Head Benchmark

> **Status**: Prototype benchmark & interactivity evidence on branch `proto/wasm-security-broker`.
> **Claim hygiene (C1 + scoped Verus exception)**:
> - Verus verification (56 proof obligations across `FM-01..03`) covers **only** `crates/fetch-boundary-checked/` compiled into `fetch_broker_wasm.wasm`.
> - `crates/actor-wasm-runtime/` (`actor_wasm_runtime.wasm`), the `.wir` v2 encoder, and `dom-shell.js` are C1 safe Rust/JS prototype artifacts (**not** formally verified).
> - Browser security remains conditional on the explicit, unproved `F-A1..F-A6` host/runtime premises; Chromium benchmark and interactivity runs are **test evidence**, not whole-compiler, noninterference, or production-security claims.

## 1. Test Methodology

One local Rust HTTP server ([server.rs](../../examples/wasm-actor-prototype/server.rs)) serves **all 11 real Wodget applications** in **both modes** from the same loopback origin so measurements are apples-to-apples:

- **Classic JS+SES (`/classic/<app>/`)**: Standard `wodget` web compilation output (`app.js` + pinned `ses.js` + `app.css`), using the exact same synthetic `Fixture` (`/demo-api/*`) and live Rust `wodget` compiler endpoints (`/site-api/*`).
- **Two-WASM-Module Actor (`/apps/<app>/`)**:
  - `actor_wasm_runtime.wasm` executes all compiled actor logic, expressions, shared stores, derived state, VDOM diffing, and effect scheduling from the binary `.wir` v2 module (`0 B` compiled actor JS, `0 B` `ses.js`; `/apps/*/app.js` and `/apps/*/ses.js` return strict `403 Forbidden`).
  - `fetch_broker_wasm.wasm` mediates every JSON HTTP request in `O(1)` time before the thin JS shell invokes native `fetch`.
  - `dom-shell.js` (724 lines) applies binary `WFRM` patches, binds host view adapters (`canvas_points`, `timer_countdown`, `timer_once`, `shortcut`, `navigation_guard`, `relative_clock`), and forwards DOM events to WASM.

**Measurement environment**:
- Headless Chromium (`--headless=new --disable-gpu`, `1280×860` viewport) driven via CDP in [tests/wasm_actor_prototype.rs](../../tests/wasm_actor_prototype.rs).
- **Load timings**: Averaged over **5 fresh navigations** (`about:blank` -> target URL, `WODGET_BENCH_RUNS=5`) per app per mode (`110` total page loads), measuring `navigationStart -> domContentLoadedEventEnd` (`DCL`) and `navigationStart -> First Ready Render` (symmetric domain-specific DOM readiness predicate + `data-ready="true"` + `inFlight === 0`).
- **Gzip sizes**: Computed symmetrically across both modes using the zero-dependency, `#[forbid(unsafe_code)]` RFC 1952 fixed-Huffman compressor in [gzip.rs](../../examples/wasm-actor-prototype/gzip.rs). Because fixed-Huffman compresses ~10–18% less aggressively than zlib dynamic-Huffman (e.g., `actor_wasm_runtime.wasm` is `156,472 B` with `gzip.rs` vs. `130,884 B` with standard dynamic-Huffman gzip), both Classic and WASM-Actor numbers reflect the exact same deterministic compressor.

---

## 2. Shared WASM-Actor Runtime Footprint

The shared runtime is downloaded **once** and cached across all apps on an origin:

| Shared Artifact | Raw Bytes | Gzip (`gzip.rs`) | Notes |
|---|---:|---:|---|
| `actor_wasm_runtime.wasm` | 352,443 B (344.2 KB) | 156,472 B *(130,884 B std gz)* | `opt-level = "z"`, LTO, `strip = true`, `panic = "abort"` (down **-17.5%** raw / **-7.9%** std gz from `427,434 B` / `142,082 B` at `6933c10`, despite multi-actor + host-view VM expansion) |
| `fetch_broker_wasm.wasm` | 65,094 B (63.6 KB) | 29,727 B | Compiled directly from Verus-checked `crates/fetch-boundary-checked/` |
| `dom-shell.js` (724 lines) | 46,400 B (45.3 KB) | 16,398 B | Thin DOM patcher + host adapters + telemetry HUD (`0 B` actor JS, `0 B` `ses.js`) |
| **Total Shared Runtime** | **463,937 B (453.1 KB)** | **202,597 B (197.8 KB)** | Amortized to **0 B** on cached navigations |

---

## 3. Bundle Size Comparison (Raw & Gzip: Cold First-Load vs. Warm Marginal)

Every app ships **`0 B` compiled actor JS** and **`0 B` `ses.js`** in WASM-Actor mode.
- **Classic Total** = `app.js + ses.js + app.css`
- **WASM-Actor Cold Total** = `Shared Runtime (463,937 B raw / 202,597 B gz) + app.wir + app.css`
- **WASM-Actor Warm Marginal** = `app.wir + app.css` (bytes fetched when the shared runtime is cached)

| App | Classic Raw | Classic Gz | WASM Cold Raw | WASM Cold Gz | WASM Warm Raw | WASM Warm Gz | `.wir` Raw / Gz | Cold Raw Δ | Warm Raw Δ | Warm Gz Δ |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `crm` *(11 actors, 39 routes)* | 1,723,759 B | 311,058 B | 861,345 B | 275,538 B | **397,408 B** | **72,941 B** | 380,410 / 68,326 B | **-50.0%** | **-76.9%** | **-76.6%** |
| `wodget-site` *(`wodget.dev`)* | 1,267,217 B | 239,767 B | 707,594 B | 256,390 B | **243,657 B** | **53,793 B** | 206,214 / 45,213 B | **-44.2%** | **-80.8%** | **-77.6%** |
| `interactive-map` | 509,407 B | 142,152 B | 481,422 B | 208,336 B | **17,485 B** | **5,739 B** | 12,837 / 3,829 B | **-5.5%** | **-96.6%** | **-96.0%** |
| `ui-tabs` | 583,192 B | 145,765 B | 495,821 B | 208,622 B | **31,884 B** | **6,025 B** | 30,366 / 5,199 B | **-15.0%** | **-94.5%** | **-95.9%** |
| `ui-listbox` | 579,237 B | 146,086 B | 496,860 B | 209,253 B | **32,923 B** | **6,656 B** | 31,219 / 5,802 B | **-14.2%** | **-94.3%** | **-95.4%** |
| `ui-combobox` | 620,219 B | 147,245 B | 500,183 B | 208,408 B | **36,246 B** | **5,811 B** | 34,677 / 5,010 B | **-19.4%** | **-94.2%** | **-96.1%** |
| `ui-menu` | 622,980 B | 147,808 B | 502,712 B | 209,232 B | **38,775 B** | **6,635 B** | 37,243 / 5,822 B | **-19.3%** | **-93.8%** | **-95.5%** |
| `ui-notices` | 638,222 B | 149,706 B | 498,365 B | 208,897 B | **34,428 B** | **6,300 B** | 32,902 / 5,475 B | **-21.9%** | **-94.6%** | **-95.8%** |
| `ui-controls` | 521,591 B | 139,660 B | 476,656 B | 205,904 B | **12,719 B** | **3,307 B** | 10,647 / 2,392 B | **-8.6%** | **-97.6%** | **-97.6%** |
| `crm-board` | 522,702 B | 149,289 B | 477,840 B | 207,498 B | **13,903 B** | **4,901 B** | 11,568 / 3,717 B | **-8.6%** | **-97.3%** | **-96.7%** |
| `p5-company` | 497,833 B | 138,251 B | 474,514 B | 206,152 B | **10,577 B** | **3,555 B** | 8,484 / 2,414 B | **-4.7%** | **-97.9%** | **-97.4%** |

**Key size takeaways**:
1. **Smaller raw footprint even on cold first load across all 11 apps** (`-4.7%` on single-view `p5-company` up to **`-50.0%`** on the 11-actor CRM workspace and **`-44.2%`** on `wodget.dev`).
2. **Even on cold gzip**, the largest app (`crm`) is already **-11.4% smaller** (`275.5 KB` vs. `311.1 KB`) despite fixed-Huffman gzip penalizing WASM bytecode more than JS text; with standard dynamic-Huffman or Brotli on the shared WASM modules, cold compressed parity improves by another ~30 KB.
3. **Warm marginal per-app payload drops 76.9%–97.9%**: a complete UI component example compiles to **10.6–38.8 KB raw (3.3–6.7 KB gz)** of `.wir + app.css`, and the full 11-actor, 39-route CRM workspace compiles to **380.4 KB raw (68.3 KB gz)** of `.wir` vs. **1,706,761 B (1.63 MiB) raw** of Classic `app.js + ses.js` (`~1.28 MB` `app.js` + `~430 KB` `ses.js`).

---

## 4. Head-to-Head Load Times in Real Headless Chromium (5-Run Mean)

| App | Classic `DCL` | Classic Ready | WASM-Actor `DCL` | WASM-Actor Ready | `DCL` Speedup | Ready Speedup |
|---|---:|---:|---:|---:|---:|---:|
| `crm` | 111.0 ms | 122.0 ms | **12.8 ms** | **81.2 ms** | **8.67×** | **1.50×** |
| `wodget-site` | 87.1 ms | 103.2 ms | **13.7 ms** | **38.4 ms** | **6.36×** | **2.69×** |
| `interactive-map` | 51.5 ms | 64.2 ms | **14.5 ms** | **46.5 ms** | **3.55×** | **1.38×** |
| `ui-tabs` | 70.7 ms | 85.6 ms | **12.1 ms** | **29.3 ms** | **5.84×** | **2.92×** |
| `ui-listbox` | 54.9 ms | 64.6 ms | **12.8 ms** | **28.3 ms** | **4.29×** | **2.28×** |
| `ui-combobox` | 67.9 ms | 83.3 ms | **12.5 ms** | **28.2 ms** | **5.43×** | **2.95×** |
| `ui-menu` | 60.9 ms | 77.4 ms | **12.2 ms** | **34.0 ms** | **4.99×** | **2.28×** |
| `ui-notices` | 47.8 ms | 63.2 ms | **12.6 ms** | **30.0 ms** | **3.79×** | **2.11×** |
| `ui-controls` | 39.7 ms | 56.2 ms | **13.0 ms** | **29.4 ms** | **3.05×** | **1.91×** |
| `crm-board` | 47.1 ms | 85.6 ms | **12.3 ms** | **61.6 ms** | **3.83×** | **1.39×** |
| `p5-company` | 46.6 ms | 64.7 ms | **12.3 ms** | **47.2 ms** | **3.79×** | **1.37×** |

**Why WASM-Actor loads 1.37×–2.95× faster across every single app**:
- Classic JS+SES synchronously parses `ses.js` (~430 KB), executes `lockdown()` to freeze all JS intrinsics, constructs SES `Compartment`s, and parses the full `app.js` bundle before `DOMContentLoaded` (`39.7–111.0 ms`).
- WASM-Actor skips SES `lockdown()` completely (`DCL` stays flat at **`12.1–14.5 ms`** regardless of app size!), streams and instantiates `actor_wasm_runtime.wasm` + `fetch_broker_wasm.wasm` in parallel via `WebAssembly.instantiateStreaming`, decodes the binary `.wir` in microseconds, and emits the initial `WFRM` patch frame directly to the DOM.

---

## 5. Interactivity, Telemetry & Security Matrix (WASM-Actor Mode)

Every app passed **real headless Chromium interactivity verification** with **`0` console errors**, **`0 B` actor JS**, **`0 B` `ses.js`**, and **`0` unauthorized server hits**:

| App | Live Interactions Verified in Chromium | Live VDOM Nodes | Total Patches | Avg Event→Patch | Avg `O(1)` Broker | Real Dispatches | Blocked Attacks | Console Errors / Unauth Hits |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| `crm` | Sidebar routes (`People`, `Opportunities`, `Pipeline`, `Tasks`, `Companies`), Global Search dialog (`"Aster"` -> `Aster 1` via `timer_once` debounce), Create Company modal (`"Quantum Harbor"` via `p7_create_company`) | 398 | 5,249 | 795 µs | 16.67 µs | 40 | 3 | 0 / 0 |
| `wodget-site` | FlowExplorer tabs (`Post the SSN` -> `FLOW_CONTRACT_VIOLATION`), Components gallery (12 cards) -> live `Tabs` demo, Playground live `Check` (`POST /site-api/compile_program` -> `Admitted`) & `Visual` contract (`POST /site-api/describe_contract`) | 120 | 1,910 | 1,183 µs | <10 µs* | 2 | 1 | 0 / 0 |
| `interactive-map` | Region filters (`East` -> 2 sites, `All` -> 8 sites), WASM `Zoom +` (`1.5x`), `canvas_points` keyboard `ArrowRight` -> `Glacier Relay` + real pointer click -> `Bayou Station`, live `p5_companies` query | 220 | 937 | 571 µs | 12.50 µs | 1 | 2 | 0 / 0 |
| `ui-tabs` | Keyboard roving tabindex (`ArrowRight` skipping disabled tab `b` -> `c`, `End` -> `d`, `Home` -> `a`) | 95 | 497 | 910 µs | — | 0 | 0 | 0 / 0 |
| `ui-listbox` | `ArrowDown` + `Enter` selection & `aria-activedescendant` tracking | 85 | 351 | 650 µs | — | 0 | 0 | 0 / 0 |
| `ui-combobox` | Typing `"Ch"` with mid-typing caret preserved (`selectionStart === 2`), filtered popup (`Cherry`), `ArrowDown` + `Enter` -> `chosen:c` | 59 | 309 | 850 µs | — | 0 | 0 | 0 / 0 |
| `ui-menu` | Trigger click -> anchored popover open (`aria-expanded="true"`), `ArrowDown`, `Escape` close & focus restore | 71 | 317 | 807 µs | — | 0 | 0 | 0 / 0 |
| `ui-notices` | Timed notice trigger (`Timed Undo`), `timer_countdown` live expiration (`expired:timed`) | 87 | 339 | 1,667 µs | — | 0 | 0 | 0 / 0 |
| `ui-controls` | Mid-string caret preservation (`"Alpha"` -> `"AlXYpha"` at offset 4, mirrored input synced), invalid form error, `Disclosure` toggle (`aria-expanded` `true -> false -> true`) | 67 | 263 | 267 µs | — | 0 | 0 | 0 / 0 |
| `crm-board` | Keyboard Kanban drag-and-drop (`Space` -> `ArrowDown` -> `Enter`) -> broker-mediated `p8_move` -> `"Stage saved"` | 214 | 1,357 | 1,700 µs | 23.40 µs | 14 | 2 | 0 / 0 |
| `p5-company` | Cross-actor company switch (`Aster Labs` -> `Beacon Works`) via broker-mediated queries + unauthorized `p8_move` denial | 194 | 514 | 400 µs | 12.24 µs | 15 | 1 | 0 / 0 |

*\*`wodget-site` broker calls completed below Chromium's `performance.now()` coarsened 100 µs timer quantum across 2 dispatches (`0 µs` reported); across CRM's 40 dispatches, mean broker mediation was **16.67 µs**.*

---

## 6. Interactivity & Visual Debugging Log

Real Chromium driving and visual screenshot inspection uncovered and resolved **6 concrete issues**:

1. **DOM Root & Compartment Layout Parity (`compiler.rs`, `dom-shell.js`)**:
   - *Symptom*: Initial WASM-Actor HTML emitted `<main id="app">` without the Wodget layout class (`class="workspace"`, `class="site"`, etc.) or `data-compartment="<actor>"` on actor root containers.
   - *Fix*: Emitted `<main id="app" class="{layout}"></main>` matching [src/backends/web/html.rs](../../src/backends/web/html.rs) and set `data-compartment` (plus `data-ifc-actor` under `web-uix-1`) on `OP_CREATE_ACTOR_ROOT`, restoring 1:1 visual styling across CRM, `wodget.dev`, and all 6 UI components.
2. **Fixture Query Contract Constraint (`examples/wasm-actor-prototype/apps/interactive-map/app.wodget`)**:
   - *Symptom*: `interactive-map` showed `BROKER ACCOUNTS: 0` in Classic and WASM modes because `POST /demo-api/p5_companies` returned HTTP 400 when `limit: 6`.
   - *Fix*: Inspected [src/providers/query_fixture.rs](../../src/providers/query_fixture.rs) (`limit == 2` required by the pinned fixture) and updated `interactive-map` to query `limit: 2`, populating `Aster Labs` and `Beacon Works` cleanly through the broker.
3. **Wodget Legacy Profile CSP & Builtin Constraints (`interactive-map/app.wodget`)**:
   - *Symptom*: `wodget check` rejected `lowercase(...)`, `<code>`, SVG `preserveAspectRatio`, and dynamic `<circle fill={...}>` under `Profile::Legacy`.
   - *Fix*: Switched to `lower_ascii(...)`, `<strong>`, `viewBox="0 0 600 180"`, and static SVG `fill` + `.svg-marker-selected circle` CSS selector; verified `Admitted` via `wodget check`.
4. **`DOMContentLoaded` Sampling Race (`tests/wasm_actor_prototype.rs`)**:
   - *Symptom*: On fast loopback loads, `wodget-site` Classic occasionally satisfied its domain-ready predicate before Chromium finalized `navigation.domContentLoadedEventEnd`, reporting `0.0 ms`.
   - *Fix*: Added `probe["dcl"] > 0.0` to `measure_mode_loads` so both modes always record valid navigation timing entries.
5. **Canvas Right-Edge Label Clipping (`examples/wasm-actor-prototype/web/dom-shell.js`)**:
   - *Symptom*: Visual audit of `interactive-map-wasm-actor.png` at `1.5×` zoom showed `Harbor Lab` and `Chesapeake Ops` text labels clipping slightly against the right border of the `canvas_points` plot.
   - *Fix*: Flipped `ctx.textAlign = 'right'` with `x - 12` offset whenever `x > canvas.width - 135`; re-verified clean labels in the updated screenshot.
6. **CRM Fixed Sidebar & Record Dialog HUD Overlap (`examples/wasm-actor-prototype/web/hud.css`)**:
   - *Symptom*: Visual audit of `crm-wasm-actor.png` revealed CRM's fixed `.open-search`, `.saved`, and top-layer `dialog.record-dialog` overlapped the 46 px prototype HUD bar and sidebar `"Favorites"` link.
   - *Fix*: Scoped `body.lab-actor-body` top-offset rules for `.open-search`, `.saved`, `.workspace`, `dialog.record-dialog`, and `dialog.search-dialog` (strictly without referencing `data-selected`); re-verified clean non-overlapping layout in the updated screenshot.

---

## 7. Reproducing Locally

```powershell
# 1. Build both WASM modules (from repo root)
cargo build --manifest-path crates/actor-wasm-runtime/Cargo.toml --target wasm32-wasip1 --release
cargo build --manifest-path crates/fetch-broker-wasm/Cargo.toml --target wasm32-wasip1 --release

# 2. Run deterministic compilation, wire-encoding, and router unit tests
cargo test --locked --test wasm_actor_prototype

# 3. Run the 11-app headless Chromium head-to-head benchmark + interactivity suite
$env:WODGET_BENCH_RUNS = "5"
cargo test --locked --test wasm_actor_prototype -- --ignored --nocapture

# 4. Launch the interactive side-by-side showcase server (WASM-Actor + Classic JS+SES)
cargo run --example wasm_actor_prototype -- --port 8787
# Open http://127.0.0.1:8787/apps/crm/  (or click "Compare Classic JS+SES" in the HUD)
```
