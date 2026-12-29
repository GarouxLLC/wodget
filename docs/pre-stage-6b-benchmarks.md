# Pre-Stage 6B — DOM Shell Slimming Benchmarks & Exit Evidence

Measured against the `origin/main` baseline commit `9cb6acb` (after PR #35 and PR #36) on Windows 11 x64 (`rustc`, Oxc JS minifier, real headless Chromium V8 CDP harness in `crates/wodget-ssr/tests/pre_stage6_browser.rs`).

> **Scope note (C1):** All measurements below are empirical C1 test evidence. No formal proof, whole-browser, or noninterference claim follows from these benchmarks. `crates/{flow-kernel,fetch-boundary,actor-broker,flow-lower}-checked/`, `vendor/`, and `harnesses/phase-4-5-bench/historical-runner/Cargo.lock` are untouched relative to `9cb6acb`.

## 1. `dom-shell.mjs` Size Comparison (`9cb6acb` Baseline vs Pre-Stage 6B)

Rich host-view adapters (`document_editor`, `canvas_board`, `tile_map`, `force_graph`, `canvas_points`) and `drag` are extracted out of `dom-shell.mjs` into standalone content-pinned ES modules (`adapters/*.mjs`) loaded lazily only when mounted, so rich-adapter feature flags contribute **0 bytes** to `dom-shell.mjs`. In addition, all `LEGACY` single-VM (`--no-per-actor-isolation`) code paths are isolated in `src/backends/wasm/dom_shell/legacy.rs` and excluded from default per-actor shells (`0x1xxx`), shrinking the audited per-actor kernel while eliminating 8 duplicate precomputed variants (12 canonical masks vs 20 on `9cb6acb`).

| Feature Mask | Profile / Shell Variant | `9cb6acb` Minified (B) | `9cb6acb` Gzip (B) | Pre-Stage 6B Minified (B) | Pre-Stage 6B Gzip (B) | Delta Minified | Delta Gzip |
|---|---|---:|---:|---:|---:|---:|---:|
| `0x1000` | Minimal per-actor CSR (default audited kernel) | 125,989 | 36,215 | 126,067 | 36,924 | +78 B (+0.1%) | +709 B (+2.0%) |
| `0x1002` | Per-actor CSR + `canvas_points` (lazy) | 136,253 | 40,244 | 126,067 | 36,924 | **-10,186 B (-7.5%)** | **-3,320 B (-8.2%)** |
| `0x1010` | Per-actor CSR + `document_editor` (lazy) | 151,829 | 43,217 | 126,067 | 36,924 | **-25,762 B (-17.0%)** | **-6,293 B (-14.6%)** |
| `0x1601` | Per-actor CSR + caps + `drag` (lazy) | 215,103 | 57,938 | 204,067 | 55,402 | **-11,036 B (-5.1%)** | **-2,536 B (-4.4%)** |
| `0x1680` | Per-actor CSR + caps + clipboard | 211,392 | 56,667 | 207,967 | 56,577 | **-3,425 B (-1.6%)** | **-90 B (-0.2%)** |
| `0x16a0` | Per-actor CSR + caps + clipboard + history | 216,406 | 58,234 | 212,989 | 58,171 | **-3,417 B (-1.6%)** | **-63 B (-0.1%)** |
| `0x1761` | Per-actor CSR + caps + services + timers + history + `drag` (lazy) | 223,811 | 60,834 | 212,781 | 58,334 | **-11,030 B (-4.9%)** | **-2,500 B (-4.1%)** |
| `0x1800` | Minimal per-actor SSR (default audited SSR kernel) | 188,585 | 51,122 | 183,147 | 50,897 | **-5,438 B (-2.9%)** | **-225 B (-0.4%)** |
| `0x0000` | Legacy shared-VM CSR (`--no-per-actor-isolation` opt-out) | 94,564 | 28,790 | 99,708 | 30,273 | +5,144 B (+5.4%) | +1,483 B (+5.2%) |
| `0x0800` | Legacy shared-VM SSR (`--no-per-actor-isolation` opt-out) | 140,413 | 39,850 | 145,562 | 41,365 | +5,149 B (+3.7%) | +1,515 B (+3.8%) |

Notes:
- **Cold vs warm kernel cost:** `dom-shell.mjs` is fetched once cold (uncompressed/gzipped bytes above) and cached across warm navigations; the minimal per-actor kernel (`0x1000`) holds steady at `+78 B` (+0.06%) despite adding the generic SHA-256 lazy-adapter verification loader and broker transport binary wire marshaler, while removing ~1,093 lines of legacy shared-VM branches from `core.rs` + `hydrate.rs` and dropping SSR minimal shell (`0x1800`) by **-5,438 B**.
- **All-features rich app savings:** Apps combining rich host views (`document_editor`, `canvas_board`, `tile_map`, `force_graph`, `canvas_points`, `drag`) no longer inline **92,051 B minified (`32,602 B gz`)** into `dom-shell.mjs`; undeclared adapters emit **0 bytes** into the bundle and declared adapters are fetched only when actually mounted.
- Legacy opt-out (`0x0000` / `0x0800`) delta reflects moving shared-VM setup into the dedicated `legacy.rs` emitter plus the lazy-adapter/transport-broker marshaling stubs; default per-actor bundles never emit `legacy.rs` code and reject `actor_isolation: "shared"` / `"not_applicable"` fail-closed with `ACTOR_ISOLATION_MISMATCH`.

## 2. Lazy Adapter Module Sizes & Chromium Load Cost

Measured in real headless Chromium (`cdp_pre_stage6b_lazy_adapters_isolated_shell_and_transport_bench`) with cold `fetch()` + `crypto.subtle.digest('SHA-256')` + dynamic `import()` over loopback HTTP (`CompressionStream('gzip')` for wire size):

| Adapter Key | Emitted Module Path | Feature Flag | Minified Bytes | Gzipped Bytes | Cold Fetch + SHA-256 + `import()` (ms) |
|---|---|---|---:|---:|---:|
| `document_editor` | `./adapters/documents.mjs` | `has_document_editor` | 25,734 | 7,058 | 10.4 |
| `canvas_board` | `./adapters/canvas-board.mjs` | `has_canvas_board` | 22,346 | 8,033 | 27.7 |
| `tile_map` | `./adapters/tile-map.mjs` | `has_tile_map` | 13,302 | 5,246 | 11.5 |
| `force_graph` | `./adapters/force-graph.mjs` | `has_force_graph` | 12,976 | 5,360 | 10.2 |
| `canvas_points` | `./adapters/canvas.mjs` | `has_canvas` | 10,202 | 4,069 | 12.1 |
| `drag` | `./adapters/drag.mjs` | `has_drag` | 7,491 | 2,836 | 9.8 |
| **Total (all 6 extracted)** | `adapters/*.mjs` | — | **92,051** | **32,602** | — |

End-to-end lazy mount & negative-control measurements in real Chromium:
- **Unmounted rich adapter overhead:** Mounting a `tile_map` app with `show_map = false` recorded `lazyAdaptersLoaded = 0` (**0 network requests, 0 adapter bytes fetched**).
- **First mount via `OP_SYNC_HOST`:** Clicking `.toggle-map` triggered lazy fetch + SHA-256 verification + `import('./adapters/tile-map.mjs')` + canvas mount in **37.3 ms** (`lazyAdaptersLoaded = 1`, `mountedOk = true`).
- **Tampered adapter negative control:** Serving a modified `adapters/tile-map.mjs` failed closed with `ADAPTER_DIGEST_MISMATCH` (`tamperRejected = true`, `digestRejections = 1`, `lazyAdaptersLoaded = 0`).
- **Shared-VM isolation negative control:** Passing `actor_isolation: "shared"` to default per-actor `dom-shell.mjs` failed closed with `ACTOR_ISOLATION_MISMATCH`.

## 3. `fetch_broker_wasm.wasm` Binary Size & Linear Memory

Moving canonical URL/path/query/header construction, Wire/Neutral plan lowering (`LOWER_MODE_RAW_FETCH`, `LOWER_MODE_WASM_CAP`, `LOWER_MODE_DIRECT_ROUTE`), value-oblivious `check_request_byte_budget`, `measure_response_headers`, and `match_stream_start_rules` into `crates/fetch-broker-wasm/src/transport.rs`:

| Artifact / Metric | `9cb6acb` Baseline | Pre-Stage 6B | Delta |
|---|---:|---:|---:|
| `fetch_broker_wasm.wasm` (`wasm32-wasip1 --release`) | 244,544 B | 312,275 B | +67,731 B (+27.7%) |
| `fetch_broker_wasm.wasm` (`wasm32-unknown-unknown --release`) | 223,142 B | 292,018 B | +68,876 B (+30.9%) |
| Chromium V8 initial linear memory (`memory.buffer`) | 2 pages (128 KiB) | 2 pages (128 KiB) | 0 pages |
| Chromium V8 peak linear memory (after 6,300 transport calls) | 2 pages (128 KiB) | 2 pages (128 KiB) | 0 pages |

Pinned release SHA-256 digests:
- `wasm32-wasip1/release/fetch_broker_wasm.wasm` (`312,275 B`): `6bcd68eea5a0a3185a795cdb4e1697d63f137e546fc31a6b48b430ef5424c090`
- `wasm32-unknown-unknown/release/fetch_broker_wasm.wasm` (`292,018 B`): `9d139176b5c5aac911f0d97d083b20ef787b92203811f6038b4220ac8ed137d8`

## 4. Request-Dispatch Latency (WASM Transport Lowering vs JS Baseline)

Measured in real headless Chromium V8 (`cdp_pre_stage6b_lazy_adapters_isolated_shell_and_transport_bench`), 2,000 iterations after a 100-iteration warmup over the same `GET https://api.example.test/v1/items/42?q=hello` request with 2 headers (`Accept`, `X-Trace`) and 4,096 B request budget:

| Operation | Mean Latency (µs/op) | Notes |
|---|---:|---|
| JS baseline (`new URL` + path split + `TextEncoder` header/URL byte sum) | 6.85 µs | Simplified JS subset in same V8 session (no full WHATWG divergence/CRLF/Wire `Field` encoding) |
| `broker_lower_transport_request` (WASM Mode 0 full canonicalization + Wire `Field` encoding + budget) | **7.30 µs** | Full strict URL/path/query/header canonicalization + budget check in Rust WASM (`+0.45 µs/op` vs simplified JS) |
| `broker_check_request_budget` (WASM value-oblivious post-credential check) | **0.40 µs** | Checked arithmetic over URL + header/field/body byte lengths (zero raw credential bytes in WASM) |
| `broker_measure_response_headers` (WASM 4 response headers incl. `set-cookie` exclusion) | **1.55 µs** | Normalized header count + byte accounting + remaining body budget |

Note on `p50`/`p95` timer quantization: Chromium reduces `performance.now()` resolution to 100 µs buckets for Spectre mitigation, so per-call sub-10 µs operations report `p50 = 0 µs` while the aggregate 2,000-iteration wall-clock mean provides accurate sub-microsecond throughput (`7.30 µs`, `0.40 µs`, `1.55 µs`).
