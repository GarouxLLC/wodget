# Pre-Stage 6B — DOM Shell Slimming Benchmarks & Exit Evidence

Measured against the `origin/main` baseline commit `9cb6acb` (after PR #35 and PR #36) on Windows 11 x64 (`rustc`, Oxc JS minifier, real headless Chromium V8 CDP harness in `crates/wodget-ssr/tests/pre_stage6_browser.rs`).

> **Scope note (C1):** All measurements below are empirical C1 test evidence. No formal proof, whole-browser, or noninterference claim follows from these benchmarks. `crates/{flow-kernel,fetch-boundary,actor-broker,flow-lower}-checked/`, `vendor/`, and `harnesses/phase-4-5-bench/historical-runner/Cargo.lock` are untouched relative to `9cb6acb`.

## 1. `dom-shell.mjs` Size Comparison (`9cb6acb` Baseline vs Pre-Stage 6B)

Rich host-view adapters (`document_editor`, `canvas_board`, `tile_map`, `force_graph`, `canvas_points`) and `drag` are extracted out of `dom-shell.mjs` into standalone content-pinned ES modules (`adapters/*.mjs`) executed strictly via browser-enforced Subresource Integrity (`<script type="module" integrity="sha256-..." crossorigin="anonymous">`) under strict CSP (`script-src 'self'`), so rich-adapter feature flags contribute **0 bytes** to `dom-shell.mjs`. In addition, all `LEGACY` single-VM (`--no-per-actor-isolation`) code paths are isolated in `src/backends/wasm/dom_shell/legacy.rs` and excluded from default per-actor shells (`0x1xxx`), eliminating 8 duplicate precomputed variants (12 canonical masks vs 20 on `9cb6acb`).

| Feature Mask | Profile / Shell Variant | `9cb6acb` Minified (B) | `9cb6acb` Gzip (B) | Pre-Stage 6B Minified (B) | Pre-Stage 6B Gzip (B) | Delta Minified | Delta Gzip |
|---|---|---:|---:|---:|---:|---:|---:|
| `0x1000` | Minimal per-actor CSR (default audited kernel) | 125,989 | 36,215 | 130,156 | 38,177 | +4,167 B (+3.3%) | +1,962 B (+5.4%) |
| `0x1002` | Per-actor CSR + `canvas_points` (lazy SRI) | 136,253 | 40,244 | 130,156 | 38,177 | **-6,097 B (-4.5%)** | **-2,067 B (-5.1%)** |
| `0x1010` | Per-actor CSR + `document_editor` (lazy SRI) | 151,829 | 43,217 | 130,156 | 38,177 | **-21,673 B (-14.3%)** | **-5,040 B (-11.7%)** |
| `0x1601` | Per-actor CSR + caps + `drag` (lazy SRI) | 215,103 | 57,938 | 208,164 | 56,630 | **-6,939 B (-3.2%)** | **-1,308 B (-2.3%)** |
| `0x1680` | Per-actor CSR + caps + clipboard | 211,392 | 56,667 | 212,064 | 57,795 | +672 B (+0.3%) | +1,128 B (+2.0%) |
| `0x16a0` | Per-actor CSR + caps + clipboard + history | 216,406 | 58,234 | 217,086 | 59,406 | +680 B (+0.3%) | +1,172 B (+2.0%) |
| `0x1761` | Per-actor CSR + caps + services + timers + history + `drag` (lazy SRI) | 223,811 | 60,834 | 216,878 | 59,550 | **-6,933 B (-3.1%)** | **-1,284 B (-2.1%)** |
| `0x1800` | Minimal per-actor SSR (default audited SSR kernel) | 188,585 | 51,122 | 187,235 | 52,151 | **-1,350 B (-0.7%)** | +1,029 B (+2.0%) |
| `0x0000` | Legacy shared-VM CSR (`--no-per-actor-isolation` opt-out) | 94,564 | 28,790 | 103,806 | 31,508 | +9,242 B (+9.8%) | +2,718 B (+9.4%) |
| `0x0800` | Legacy shared-VM SSR (`--no-per-actor-isolation` opt-out) | 140,413 | 39,850 | 149,663 | 42,607 | +9,250 B (+6.6%) | +2,757 B (+6.9%) |

Notes:
- **Zero-TOCTOU SRI loader & failure recovery overhead:** The minimal per-actor kernel (`0x1000`) includes browser-enforced SRI (`sha256HexToSri`, single-flight `<script type="module" integrity="sha256-..." crossorigin="anonymous">`), explicit failure propagation (`mountAdapterError` / `adapterLoadFailures`), deterministic retry on subsequent `update(scene)`, and the `broker_transport_abi_version` + binary transport wire codec, while eliminating ~1,093 lines of legacy shared-VM branches from `core.rs` + `hydrate.rs` and shrinking SSR minimal (`0x1800`) and all rich-adapter kernels (`0x1002`, `0x1010`, `0x1601`, `0x1761`).
- **All-features rich app savings:** Apps combining rich host views (`document_editor`, `canvas_board`, `tile_map`, `force_graph`, `canvas_points`, `drag`) no longer inline **92,851 B minified (`33,049 B gz`)** into `dom-shell.mjs`; undeclared adapters emit **0 bytes** into the bundle and declared adapters are fetched only when actually mounted.
- Default per-actor bundles never emit `legacy.rs` code and reject `actor_isolation: "shared"` / `"not_applicable"` fail-closed with `ACTOR_ISOLATION_MISMATCH`.

## 2. Lazy Adapter Module Sizes & Chromium Load Cost

Measured in real headless Chromium (`cdp_pre_stage6b_lazy_adapters_isolated_shell_and_transport_bench` & `cdp_pre_stage6b_sri_toctou_retry_and_header_budget_decoding`) over loopback HTTP (`CompressionStream('gzip')` for wire size):

| Adapter Key | Emitted Module Path | Feature Flag | Minified Bytes | Gzipped Bytes | Cold Load + SHA-256 + `import()` (ms) |
|---|---|---|---:|---:|---:|
| `document_editor` | `./adapters/documents.mjs` | `has_document_editor` | 25,871 | 7,135 | 11.6 |
| `canvas_board` | `./adapters/canvas-board.mjs` | `has_canvas_board` | 22,480 | 8,104 | 11.1 |
| `tile_map` | `./adapters/tile-map.mjs` | `has_tile_map` | 13,432 | 5,318 | 10.8 |
| `force_graph` | `./adapters/force-graph.mjs` | `has_force_graph` | 13,109 | 5,438 | 11.3 |
| `canvas_points` | `./adapters/canvas.mjs` | `has_canvas` | 10,337 | 4,146 | 9.9 |
| `drag` | `./adapters/drag.mjs` | `has_drag` | 7,622 | 2,908 | 13.3 |
| **Total (all 6 extracted)** | `adapters/*.mjs` | — | **92,851** | **33,049** | — |

End-to-end lazy mount, strict-CSP SRI TOCTOU, and transient-retry measurements in real Chromium:
- **Unmounted rich adapter overhead:** Mounting a `tile_map` app with `show_map = false` recorded `lazyAdaptersLoaded = 0` (**0 network requests, 0 adapter bytes fetched**).
- **First mount via `OP_SYNC_HOST` (single-request SRI script load):** Clicking `.toggle-map` triggered browser-enforced SRI `<script type="module" integrity="sha256-..." crossorigin="anonymous">` + canvas mount in **24.3 ms** (`lazyAdaptersLoaded = 1`, `mountedOk = true`).
- **Strict-CSP TOCTOU negative control:** Under production CSP (`default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; ...`), serving tampered bytes containing `globalThis.__TOCTOU_TAMPERED_RAN = true` was blocked atomically by Chromium SRI before any JS executed (`tamperedExecuted = false`, `digestRejections = 1`, `adapterLoadFailures = 1`, `lazyAdaptersLoaded = 0`, `data-wodget-adapter-state="error"`, `ADAPTER_DIGEST_MISMATCH`).
- **Initial-mount failure propagation:** Mounting an app whose initial frame requires a failing adapter rejected `mount()` with `ADAPTER_DIGEST_MISMATCH: tile_map` instead of resolving with a permanently blank host view.
- **Transient HTTP 503 failure & deterministic recovery:** Attempt 1 hit HTTP 503 (`data-wodget-adapter-state="error"`, `ADAPTER_LOAD_FAILED: HTTP 503 loading tile_map`, `adapterLoadFailures = 1`, `digestRejections = 0`); triggering `update(scene)` retried via `#wodget-retry=1`, received HTTP 200, passed SRI, and mounted `<canvas>` (`data-wodget-adapter-state="ready"`, `lazyAdaptersLoaded = 1`, `flaky_hits = 2`).
- **Shared-VM isolation negative control:** Passing `actor_isolation: "shared"` to default per-actor `dom-shell.mjs` failed closed with `ACTOR_ISOLATION_MISMATCH`.

## 3. `fetch_broker_wasm.wasm` Binary Size & Linear Memory

Moving canonical URL/path/query/header construction, Wire/Neutral plan lowering (`LOWER_MODE_RAW_FETCH`, `LOWER_MODE_WASM_CAP`, `LOWER_MODE_DIRECT_ROUTE`), value-oblivious `check_request_byte_budget`, `measure_response_headers`, `match_stream_start_rules`, and `broker_transport_abi_version() -> 1` into `crates/fetch-broker-wasm/src/transport.rs` (built from `crates/fetch-broker-wasm/` with `.cargo/config.toml` `-zstack-size=65536`):

| Artifact / Metric | `9cb6acb` Baseline | Pre-Stage 6B | Delta |
|---|---:|---:|---:|
| `fetch_broker_wasm.wasm` (`wasm32-wasip1 --release`) | 244,544 B | 312,317 B | +67,773 B (+27.7%) |
| `fetch_broker_wasm.wasm` (`wasm32-unknown-unknown --release`) | 223,142 B | 292,050 B | +68,908 B (+30.9%) |
| Chromium V8 initial linear memory (`-zstack-size=65536`) | 2 pages (128 KiB) | 2 pages (128 KiB) | 0 pages |
| Chromium V8 peak linear memory (after 6,300 transport calls) | 2 pages (128 KiB) | 2 pages (128 KiB) | 0 pages |

Pinned release SHA-256 digests (`TRANSPORT_ABI_VERSION = 1`):
- `wasm32-wasip1/release/fetch_broker_wasm.wasm` (`312,317 B`): `a1188669fb0005c5ed767bd83fb194f1d61168a79cfeb2f49a8e46a9678e1dd7`
- `wasm32-unknown-unknown/release/fetch_broker_wasm.wasm` (`292,050 B`): `43152d9bc22c43764a8ebde1344ff8790aed2b9fa3cbba5943123b49a7535431`

## 4. Request-Dispatch Latency (WASM Transport Lowering vs JS Baseline)

Measured in real headless Chromium V8 (`cdp_pre_stage6b_lazy_adapters_isolated_shell_and_transport_bench`), 2,000 iterations after a 100-iteration warmup over the same `GET https://api.example.test/v1/items/42?q=hello` request with 2 headers (`Accept`, `X-Trace`) and 4,096 B request budget:

| Operation | Mean Latency (µs/op) | Notes |
|---|---:|---|
| JS baseline (`new URL` + path split + `TextEncoder` header/URL byte sum) | 6.50 µs | Simplified JS subset in same V8 session (no full WHATWG divergence/CRLF/Wire `Field` encoding) |
| `broker_lower_transport_request` (WASM Mode 0 full canonicalization + Wire `Field` encoding + budget) | **9.35 µs** | Full strict URL/path/query/header canonicalization + budget check in Rust WASM |
| `broker_check_request_budget` (WASM value-oblivious post-credential check) | **0.50 µs** | Checked arithmetic over URL + header/field/body byte lengths (zero raw credential bytes in WASM) |
| `broker_measure_response_headers` (WASM 4 response headers incl. `set-cookie` exclusion) | **1.75 µs** | Fixed 15-byte output verified for both `errCode = 1` (header count exceeded) and `errCode = 2` (header bytes exceeded) |

Note on `p50`/`p95` timer quantization: Chromium reduces `performance.now()` resolution to 100 µs buckets for Spectre mitigation, so per-call sub-10 µs operations report `p50 = 0 µs` while the aggregate 2,000-iteration wall-clock mean provides sub-microsecond throughput.
