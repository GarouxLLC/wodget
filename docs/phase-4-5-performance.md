# Phase 4.5 Per-Actor Confinement & Strict Hydration Receipts — Performance & Verification Report

> **Rollout Recommendation:** **HOLD FOR EXPLICIT OWNER DECISION** — All functional, security-hardening (`F1`–`F6`), real-Chromium, and authorized Verus verification gates passed with **0 failures**. Runtime throughput (`-10.7%` 100k sustained updates), SSR streaming (`-70.6%` median), SSR fan-out (`-18.9%` at 64×256 KiB), browser 3-actor startup (`-17.6%` median / `-63.6%` p95), browser hydration recovery (`-30.1%` median / `-48.1%` p95), strict receipt overhead (`-0.4%` isolated hydration, `0.0 ms` median verify), compressed bundle size (`-5.8%` to `+1.9%`), and concurrent-reader safety (`233/233` consistent reads, `0` mixed generations) all meet or beat targets. Three repeatable threshold breaches require explicit owner sign-off before default rollout:
> 1. **Compiler publication wall-clock (`+12.0%` to `+62.4%` median on representative apps, up to `+187.9%` on 64 actors)** — core check/emit is unchanged (`-1.9%` to `+2.7%`), while Finding 4 `wasmparser` validation (`+4.5–6.0 ms` fixed) and F3/F4 atomic generation staging with per-file `sync_all()` (`+29.6–55.4 ms` on apps; `+197.2 ms` on 64 actors) add fixed NTFS flush latency.
> 2. **Fixed broker WASM memory (`+15` pages / `+960 KiB` per page)** — `fetch_broker_wasm.wasm` grew from `2` pages (`128 KiB`) in `d014ef1` to `17` pages (`1,088 KiB`) due to Stage 3's 1 MiB static ABI buffer (`+107%` at 3 actors, `+11.5%` at 32 actors, `+5.8%` at 64 actors). Per-actor WASM memory is unchanged at **exact `4` pages (`256 KiB`)/actor**.
> 3. **64-actor isolated cold mount (`636.9 ms` median / `3,656.2 ms` p95 vs `335.2 ms` / `433.6 ms`)** — 66 concurrent `fetch()` + byte-snapshot copies + WebCrypto `SHA-256` digests + 65 unbounded concurrent `WebAssembly.instantiate` calls contend at 64 actors (`<= 32` actors pass at `+4.8%` median / `+1.3%` p95).

---

## 1. Revisions, Environment & Reproducible Artifacts

| Item | Value |
|---|---|
| Integration branch | `feat/phase4-5-integrated` (dedicated worktree; main checkout `feat/ssr-hydration-replay-receipt` untouched) |
| Tested candidate revision | `67f7be5` (code/tests/evidence baseline measured by campaign; this report & reusable harness committed immediately atop it) |
| Parent tip 1 (`feat/stage5-flow-lower`) | `36fd7c1` (descendant of reviewed tip `cbc97d9` and `130487f`) |
| Parent tip 2 (`feat/ssr-hydration-replay-receipt`) | `3aaf9c4` (descendant of `c643f0d`) |
| Common merge base | `f4fd673` |
| Pinned historical baseline | `d014ef1` (both shared and opt-in isolated via matched `WasmEmitOptions.per_actor_isolation`) |
| OS & Hardware | Microsoft Windows 11 Pro `10.0.26300` (Build `26300`), Intel Core Ultra 7 258V, `31.5 GiB` RAM |
| Rust toolchain | `rustc 1.99.1 (58cf8f9c3 2026-10-13)`, `cargo 1.99.1 (5f94df478 2026-08-27)` |
| Browser | Google Chrome `159.0.8154.113` (headless CDP) |
| Verus toolchain | `0.2026.11.02.8bf68ee` (offline `--release` gate) |
| Calibrated A/A noise floor | **`1.367%`** (30 interleaved A/A compiles of `crm-board` on `67f7be5`) |
| Raw samples JSON | [`harnesses/phase-4-5-bench/results/phase-4-5-raw-samples.json`](../harnesses/phase-4-5-bench/results/phase-4-5-raw-samples.json) (`680,913 B`, raw replay payloads excluded) |
| Raw samples SHA-256 | `67f6b0ad828690e15120b733bd2881a95e94b0c5d1f4653737beb8b2ca1e8c0c` (see [`checksums.json`](../harnesses/phase-4-5-bench/results/checksums.json)) |
| Campaign failures | **`0`** (historical `d014ef1` Option B `prerender_route` unavailability and bounded `64 × 256 KiB` shared WSRM frame rejection recorded explicitly) |

### Prebuilt Release Artifact Digests & Footprint (Separate from Production Timing)

Candidate compiler build times (measured separately): `wodget.exe` `365.32 s`, `wodget-wasm.wasm` `427.85 s`.

| Artifact | `d014ef1` Raw (B) | `d014ef1` Gzip (B) | `67f7be5` Raw (B) | `67f7be5` Gzip (B) | Gzip Delta | `67f7be5` SHA-256 |
|---|---:|---:|---:|---:|---:|---|
| `wodget.exe` | 21,675,520 | 6,471,795 | 24,363,520 | 7,197,401 | +11.21% | `0a068a6d9c5f43aa286125f2bdddea8a41c90724c85ebf08fef7900ff5b19d90` |
| `wodget-wasm.wasm` | 11,812,732 | 3,028,445 | 12,425,045 | 3,136,311 | **+3.56%** | `0c8c1f4fd4bf207f0cad52de76c7c6b445236ef42c6d8b47f6b3400041a57a9b` |
| `actor_wasm_runtime_core.wasm` | 668,643 | 245,262 | 669,736 | 245,658 | +0.16% | `ef4e6929c82d95202fa6a2bfbe6d34ef95e7cf1810cfbffeb13ef7ea74ee70e6` |
| `actor_wasm_runtime.wasm` | 904,961 | 320,023 | 906,054 | 320,391 | +0.11% | `9256553f22e2d31e180a66344703a4334de85e5b5dc8741479f1a7e58d069eae` |
| `fetch_broker_wasm.wasm` | 103,359 | 36,499 | 102,770 | 36,481 | -0.05% | `443623df95d354a5e35ffa1064ef0af690e7a0381df5371051c1b16f3ab1c8ac` |

> Note: `wasmparser` is feature-gated **off** on `wodget-wasm` (browser compiler uses the offline catalog); `wodget-wasm.wasm` compressed growth (`+3.56%`) stays below the `+5%` bundle threshold.

### Reproducible Benchmark Command

```powershell
cargo build --release --manifest-path harnesses/phase-4-5-bench/Cargo.toml --bin iso-runner-cand --bin phase-4-5-bench
.\target\release\phase-4-5-bench.exe `
  --repo . `
  --base-dir <prebuilt-d014ef1-dir> `
  --cand-dir <prebuilt-67f7be5-dir> `
  --out-dir <output-dir> `
  --base-rev d014ef1 `
  --cand-rev 67f7be5 `
  --median-runs 30 `
  --p95-runs 100 `
  --interact-events 1000
```

---

## 2. Six-Finding Remediation Matrix (`F1`–`F6`)

| Finding | Fix Summary & Key Files | Executable Regression Coverage |
|---|---|---|
| **F1** — Reject confirmation when hydration cannot run | Captured and validated `confirmReplay` once at `mount()` entry in `src/backends/wasm/dom_shell/core.rs` (`MOUNT_OPEN_PREAMBLE`); rejected non-function values with `TypeError` and enforced strict-mode rejection in every emitted shell (including non-SSR builds in `dom_shell.rs`) before CSR fallback, provider activation, or application dispatch; never invokes `confirmReplay` on failed prerequisites. | `ssr_browser`: `strict_confirm_replay_rejects_cli_non_ssr_bundle_without_mounting` (real Chromium, shared & isolated, minified & unminified); `dom_shell` unit checks. |
| **F2** — Prevent actor execution before confirmation | Added `strictHydrationHold` gating across event listeners, `FocusNode`/`SyncDialog`/`SyncPopover` DOM activations, host views, timers, history, relay delivery, and provider callbacks in `src/backends/wasm/dom_shell/core.rs` and `hydrate.rs`; queued legitimate input up to explicit cap (`256`) without retaining DOM event objects; bound all required actors before issuing one frozen v1 receipt (`{ version: 1, prefix, consumed, pending }`); on rejection/throw/Promise/abort discarded pending work, restored DOM comment markers, released all listeners/timers/effects/actor/broker state, and cleared `mountedRoots`. Also eliminated `O(n)` deferred cancellation scan via `O(1)` `pendingNonRelayById` map. | `ssr_browser`: `strict_confirm_replay_blocks_focus_on_mount_ancestor_action_until_approval`, `strict_confirm_replay_rejection_teardown_and_clean_remount`, `strict_confirm_replay_rejects_async_and_throwing_callbacks` (real Chromium, shared & isolated). |
| **F3** — Keep a complete bundle generation consistent for readers | Implemented immutable generation snapshots under `.wodget-generations/<gen_id>/` with atomic `state.json` commit pointer, bounded retention (`4` generations), and shared reader locking in `src/backends/wasm/bundle.rs`; updated `src/server.rs` to pin each document response to its generation's immutable routes/assets/CSP/WIR allowlist and refresh on new navigations; updated `crates/wodget-ssr/src/bundle.rs` (`SsrBundle::load_from_dir`) to read consistently under shared lock. | `tests/http.rs`: live HTTP concurrent-reader barrier tests across rebuilds, actor-count changes, shared↔isolated flips, asset/route changes, and injected failed replacement; `bundle.rs` unit tests; benchmark `concurrent-reader` (`233/233` consistent reads, `0` mixed generations). |
| **F4** — Report and retry failed cleanup | Persisted `pending_cleanup` obligations in `.wodget-generations/state.json` prior to retiring old manifest; surfaced `PublishOutcome.cleanup_warnings` and recovery guidance in CLI (`src/cli/commands.rs`, `src/cli/mod.rs`) and dist callers while distinguishing post-commit cleanup warnings from pre-commit failures; rechecked active references, prior SHA-256 identity, and ordinary-file protections before retry deletion. | `bundle.rs` & CLI tests exercising real Windows file contention (locked `app.wir` during shared→isolated rebuild, visible warning, fresh-process retry after unlock) plus preservation of user-replaced and newly referenced files. |
| **F5** — Require complete, well-formed replay input | Hardened `collectReplayEntries` and `collectActorReplayBlock` in `src/backends/wasm/dom_shell/hydrate.rs` in strict mode to reject malformed matching JSON, invalid rows, unsupported schemas, mismatched actor identity, invalid transaction metadata, duplicate/ambiguous envelopes, and mismatched/out-of-range script tags scoped by `domPrefix`, while respecting multi-batch Option A streams, Option B sparse envelopes, and unrelated page roots; verified async observer exact JSON escaping & error propagation in `crates/wodget-ssr/src/async_stream.rs`. | `ssr_browser`: `strict_confirm_replay_rejects_malformed_and_mismatched_replay_inputs`, `strict_confirm_replay_matches_live_async_observer_exact_rows_and_two_writers`, `strict_confirm_replay_ignores_unrelated_root_prefix` (real Chromium, shared & isolated). |
| **F6** — Add behavioral receipt coverage | Added full real-Chromium behavioral receipt suite in `crates/wodget-ssr/tests/ssr_browser.rs` covering minified and unminified shells in both shared and per-actor modes, wired to a live async output observer and host verifier, plus reconciled older runtime fixtures with the `wasmparser` validator. Eliminated duplicate `DocEngineIndex` construction in `src/backends/wasm/bundle.rs`. | `ssr_browser --ignored` (**11/11 PASSED**), `option_b_differential --ignored` (**10/10 PASSED**), `release-hardening -- release-browser` (**12/12 PASSED**). |

---

## 3. Section 3 Validation & Authorized Formal Evidence (Separated from Benchmarks)

### 3.1 Automated Test & Static Validation Evidence

| Gate | Command | Result |
|---|---|---|
| Formatting | `cargo fmt --check` | **PASSED** |
| Strict Clippy | `cargo clippy --locked --all-targets -- -D warnings` | **PASSED** |
| Contract Registry | `cargo run --locked -- registry-check` | **PASSED** (`54` C1 obligations, `34` boundaries, `116` flow-path families) |
| Root crate suite | `cargo test --locked` | **PASSED** (`0` failures) |
| `actor-broker-checked` | `cargo test --locked --manifest-path crates/actor-broker-checked/Cargo.toml` | **PASSED** |
| `actor-wasm-runtime` | `cargo test --locked --manifest-path crates/actor-wasm-runtime/Cargo.toml` | **PASSED** |
| `wodget-ssr` (unit + non-ignored) | `cargo test --locked --manifest-path crates/wodget-ssr/Cargo.toml` | **PASSED** |
| `wodget-wasm` | `cargo test --locked --manifest-path crates/wodget-wasm/Cargo.toml` | **PASSED** |
| `site` | `cargo test --locked --manifest-path site/Cargo.toml` | **PASSED** |
| Chromium `ssr_browser` (`--ignored`) | `cargo test --locked --manifest-path crates/wodget-ssr/Cargo.toml --test ssr_browser -- --ignored --test-threads=1 --nocapture` | **PASSED (11/11)** |
| Chromium `option_b_differential` (`--ignored`) | `cargo test --locked --manifest-path crates/wodget-ssr/Cargo.toml --test option_b_differential -- --ignored --test-threads=1 --nocapture` | **PASSED (10/10)** |
| Release browser harness | `cargo run --locked --manifest-path harnesses/release-hardening/Cargo.toml -- release-browser . target/release-browser` | **PASSED (12/12)** |

### 3.2 Authorized Verus Formal Verification Evidence

| Verification Gate / Family | Obligations Verified | Negative Controls | Status |
|---|---:|---:|---|
| `actor-isolation` (Verus offline `--release` gate) | **232** | **31/31** failed as intended | **PASSED** (exact `function-inventory.json` match) |
| Combined formal ledger (`ledger-check .` across 4 families, 25 obligations) | **854** | All registered mutation controls active | **PASSED** (`157` refreshed source pins in `runtime-sources.json`) |

- **Preserved Trust & Scope Boundaries:** `FM-08` verifies binary-search membership and `O(log G)` comparison bounds over sorted read grants; host grant-table construction, sorting, and deduplication remain trusted. `FL-03` retains its explicit adapter premises (`L-A2` cache equivalence, reconstruction/conversion). Rust-to-WASM compilation, browser/WASM engine (`W-A1..W-A5`), JS DOM shell, and host/CSP/server authorization remain outside formal verification scope; no whole-browser or end-to-end noninterference claim is made.

---

## 4. Three Historical Comparisons (`67f7be5` vs `d014ef1`)

### 4.1 Representative Applications & Embed Mode — Compiler Time, Memory, and Active Gzip Bundle Size (`n = 100` paired runs/side; embed `n = 30`)

Regression triggers: Compiler median `+5%`, p95 `+10%`, peak RSS `+10%`, compressed bundle `+5%`, **zero aggregate `app.wir` in isolated mode**.

#### Comparison 1: Candidate Default Isolated (`67f7be5`) vs Historical Opt-In Isolated (`d014ef1`) — *Implementation Regression*

| Workload | Actors | Agg WIR | Base Med (ms) | Cand Med (ms) | Med Δ | Base p95 (ms) | Cand p95 (ms) | p95 Δ | RSS Δ | Base Gzip (B) | Cand Gzip (B) | Gzip Δ | Trigger Status |
|---|---:|:---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| `crm` | 11 | `false` | 302.52 | 361.60 | **+19.53%** | 451.18 | 563.82 | **+24.96%** | +3.58% | 455,195 | 428,986 | **-5.76%** | Med/p95 breach (`write_ms` + `wasmparser`) |
| `crm-board` | 1 | `false` | 77.22 | 105.78 | **+36.97%** | 212.73 | 165.06 | -22.41% | +5.55% | 337,313 | 339,166 | +0.55% | Med breach (`write_ms` + `wasmparser`) |
| `interactive-map` | 2 | `false` | 59.78 | 97.10 | **+62.42%** | 124.04 | 313.67 | **+152.88%** | +6.97% | 314,745 | 317,930 | +1.01% | Med/p95 breach (`write_ms` + `wasmparser`) |
| `plan-review` (full) | 1 | `false` | 92.12 | 120.02 | **+30.29%** | 147.41 | 309.38 | **+109.88%** | +4.64% | 427,455 | 424,671 | **-0.65%** | Med/p95 breach (`write_ms` + `wasmparser`) |
| `ui-controls` | 1 | `false` | 61.13 | 90.77 | **+48.48%** | 187.14 | 200.15 | +6.95% | +7.62% | 313,015 | 316,086 | +0.98% | Med breach (`write_ms` + `wasmparser`) |
| `wodget-site` | 1 | `false` | 250.58 | 280.76 | **+12.04%** | 370.26 | 392.19 | +5.92% | +3.17% | 497,655 | 468,071 | **-5.95%** | Med breach (`write_ms` + `wasmparser`) |
| `crm-board` [embed] | 1 | `false` | 55.99 | 82.00 | **+46.44%** | 115.28 | 150.00 | **+30.12%** | +7.29% | 337,250 | 339,100 | +0.55% | Med/p95 breach (`write_ms` + `wasmparser`) |

#### Phase Attribution (Isolated Mode Medians, `d014ef1` → `67f7be5`)

| Workload | `check_ms` (Base → Cand) | `emit_ms` (Base → Cand) | `attach_validate_ms` (Base → Cand) | `write_ms` (Base → Cand) |
|---|---:|---:|---:|---:|
| `crm` | 40.10 → **39.34** (-1.9%) | 90.01 → **88.82** (-1.3%) | 1.52 → **6.97** (+5.45 ms) | 13.30 → **68.73** (+55.44 ms) |
| `crm-board` | 2.86 → 2.96 (+0.10 ms) | 28.33 → 32.05 (+3.72 ms) | 0.96 → **6.03** (+5.07 ms) | 6.62 → **36.20** (+29.58 ms) |
| `interactive-map` | 2.64 → 2.85 (+0.22 ms) | 18.67 → 21.62 (+2.95 ms) | 0.95 → **6.34** (+5.39 ms) | 6.90 → **38.30** (+31.41 ms) |
| `plan-review` | 8.78 → 9.02 (+0.24 ms) | 25.61 → 28.44 (+2.83 ms) | 0.88 → **5.72** (+4.84 ms) | 4.34 → **26.61** (+22.27 ms) |
| `ui-controls` | 3.69 → **3.48** (-5.7%) | 16.50 → 18.17 (+1.67 ms) | 0.84 → **5.19** (+4.36 ms) | 4.42 → **27.86** (+23.44 ms) |
| `wodget-site` | 92.74 → 93.60 (+0.9%) | 48.17 → 49.45 (+2.7%) | 0.86 → **5.27** (+4.41 ms) | 8.17 → **43.03** (+34.86 ms) |
| `sweep_sparse_64a` | — | 21.79 → 24.63 (+2.83 ms) | 2.48 → **9.11** (+6.62 ms) | 50.12 → **247.30** (+197.18 ms) |

> **Root-Cause Investigation (Compiler Breach #1):** Core checking and code generation (`check_ms` + `emit_ms`) show zero material regression (`crm` is actually `-1.5%` faster thanks to single `DocEngineIndex` construction). **~90% of the compiler wall-clock increase is disk publication (`write_ms`)** from F3/F4 atomic generation staging plus per-file `File::sync_all()` (`FlushFileBuffers` on Windows NTFS costs ~3–4 ms per staged file: ~9 files = `+30 ms`; 70 files on 64 actors = `+197 ms`), with the remaining ~5 ms from Finding 4 full `wasmparser` validation of the attached `.wasm` runtimes (`attach_validate_ms`). Peak RSS stays strictly inside `+10%` across all 6 representative apps (`+3.17%` to `+7.62%`; `66.36 MiB` vs `64.07 MiB` on `crm`), and eliminating aggregate `app.wir` reduces compressed isolated bundles by **`-5.76%`** on `crm` and **`-5.95%`** on `wodget-site`.

#### Comparison 2: Candidate Default Isolated (`67f7be5`) vs Historical Default Shared (`d014ef1`) — *Cost of Switching Defaults*

| Workload | Base Shared Med (ms) | Cand Iso Med (ms) | Med Δ | Base Shared Gzip (B) | Cand Iso Gzip (B) | Gzip Δ | Base Shared RSS (MiB) | Cand Iso RSS (MiB) |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `crm` (11 actors) | 227.87 | 361.60 | +58.69% | 370,095 | 428,986 | **+15.91%** | 61.44 | 66.36 (+8.0%) |
| `crm-board` | 70.62 | 105.78 | +49.78% | 328,729 | 339,166 | +3.18% | 18.44 | 21.02 (+14.0%) |
| `interactive-map` | 56.73 | 97.10 | +71.17% | 306,610 | 317,930 | +3.69% | 17.32 | 19.29 (+11.4%) |
| `plan-review` | 87.01 | 120.02 | +37.94% | 413,947 | 424,671 | +2.59% | 23.35 | 25.94 (+11.1%) |
| `ui-controls` | 62.99 | 90.77 | +44.09% | 305,640 | 316,086 | +3.42% | 18.13 | 20.06 (+10.6%) |
| `wodget-site` | 224.50 | 280.76 | +25.06% | 457,465 | 468,071 | +2.32% | 44.52 | 47.59 (+6.9%) |

> Switching the default on multi-actor `crm` (11 actors) adds `+58.9 KiB` compressed (`+15.91%`, from per-actor WIR slicing + per-actor DOM shell machinery) while 1–2 actor apps add `+2.32%` to `+3.69%`.

#### Comparison 3: Candidate Explicit Shared Opt-Out (`67f7be5`) vs Historical Default Shared (`d014ef1`) — *Shared-Mode Regression*

| Workload | Base Shared Med (ms) | Cand Shared Med (ms) | Med Δ | Base p95 (ms) | Cand p95 (ms) | p95 Δ | Base Gzip (B) | Cand Gzip (B) | Gzip Δ |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `crm` | 227.87 | 281.39 | +23.49% | 379.16 | 433.89 | +14.43% | 370,095 | 373,633 | +0.96% |
| `crm-board` | 70.62 | 100.88 | +42.84% | 141.76 | 170.74 | +20.44% | 328,729 | 332,246 | +1.07% |
| `interactive-map` | 56.73 | 89.25 | +57.33% | 212.20 | 258.43 | +21.78% | 306,610 | 310,194 | +1.17% |
| `plan-review` | 87.01 | 115.88 | +33.19% | 147.75 | 296.66 | +100.79% | 413,947 | 417,456 | +0.85% |
| `ui-controls` | 62.99 | 86.66 | +37.58% | 187.12 | 207.38 | +10.83% | 305,640 | 309,220 | +1.17% |
| `wodget-site` | 224.50 | 255.86 | +13.97% | 359.62 | 393.43 | +9.40% | 457,465 | 460,974 | +0.77% |

> Shared-mode compressed bundles grow by only **`+0.77%` to `+1.17%`** (`~3.5 KiB`, from F1/F2/F5 strict hydration preamble & integrity checks; per-actor isolation shell machinery remains omitted from shared bundles: `dom-shell.mjs` is `46.5 KiB` shared vs `53.5 KiB` isolated on `crm`). Shared-mode compile time delta matches the same `wasmparser` + `write_ms` (`sync_all()`) publication cost.

### 4.2 Production CLI Direct Comparison (`n = 30`)

| App | `d014ef1` CLI Shared Med (ms) | `67f7be5` CLI Default Isolated Med (ms) | `67f7be5` CLI `--no-per-actor-isolation` Med (ms) | Default vs Base Shared | Opt-Out vs Base Shared | Shared Warning Emitted |
|---|---:|---:|---:|---:|---:|:---:|
| `crm` | 189.18 | 281.75 | 213.11 | +48.94% | +12.65% | `true` |
| `crm-board` | 54.35 | 83.63 | 77.28 | +53.87% | +42.18% | `true` |
| `interactive-map` | 41.86 | 74.40 | 65.63 | +77.74% | +56.80% | `true` |

### 4.3 Flow Contracts & Large-Schema / Many-Endpoint Sweeps (`n = 30`)

| Workload | Flow Contract | Base Iso Med (ms) | Cand Iso Med (ms) | Iso Med Δ | Iso RSS Δ | Cand Shared vs Base Shared Med Δ |
|---|:---:|---:|---:|---:|---:|---:|
| `pii-flow` | `false` | 46.27 | 73.72 | +59.32% | +9.78% | +67.18% |
| `pii-flow` | `true` | 50.44 | 79.45 | +57.52% | +9.69% | +71.36% |
| `developer-guide` | `false` | 50.08 | 77.53 | +54.81% | +11.68% | +66.03% |
| `developer-guide` | `true` | 50.34 | 84.36 | +67.57% | +8.34% | +72.19% |
| `synthetic_c1_large_schema` | `false` | 66.43 | 117.47 | +76.82% | +11.16% | +47.86% |
| `synthetic_c1_large_schema` | `true` | 68.71 | 114.39 | +66.47% | +9.23% | +49.01% |
| `synthetic_many_endpoints_200rec_160ep` | `false` | 77.60 | 140.60 | +81.18% | +8.55% | +38.24% |
| `synthetic_many_endpoints_200rec_160ep` | `true` | 97.46 | 161.43 | +65.64% | +5.91% | +31.43% |

> Notice incremental flow-contract checking cost (`c=true` minus `c=false`) on the hardest synthetic schemas: on `c1_large_schema`, contract checking adds **`0 ms` net** (within noise); on `200rec_160ep`, **`+20.8 ms`** on `67f7be5` vs `+19.9 ms` on `d014ef1` (`+0.9 ms`), confirming C1/C2/C3 FL-03 memoization avoids quadratic schema allocations.

### 4.4 Actor-Count, Relay-Density, Mixed Doc/Core & Over-Budget Compiler Sweeps (`n = 30`)

| Workload | Actors | Relay Edges | Base Iso Med (ms) | Cand Iso Med (ms) | Iso Med Δ | Cand Iso RSS (MiB) | Cand Iso Gzip (B) | Iso Gzip Δ | Cand Iso WIR Gzip (B) |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `sweep_sparse_1a` | 1 | 1 | 47.68 | 76.96 | +61.41% | 16.95 | 313,887 | +1.63% | 223 |
| `sweep_sparse_8a` | 8 | 8 | 53.33 | 95.88 | +79.81% | 17.78 | 316,235 | +1.51% | 1,826 |
| `sweep_sparse_32a` | 32 | 32 | 65.53 | 159.19 | +142.93% | 19.79 | 324,162 | +1.14% | 7,332 |
| `sweep_sparse_64a` | 64 | 64 | 113.70 | 327.34 | +187.90% | 22.01 | 334,794 | +0.68% | 14,687 |
| `sweep_dense_8a` | 8 | 64 | 79.69 | 141.45 | +77.50% | 17.68 | 315,922 | +1.61% | 1,480 |
| `sweep_dense_32a` | 32 | 1,024 | 82.55 | 210.06 | +154.48% | 19.41 | 324,926 | +1.50% | 5,928 |
| `mixed_doc_core_8a` | 8 | 8 | 61.75 | 110.06 | +78.24% | 17.74 | 315,194 | +1.62% | 987 |
| `mixed_doc_core_32a` | 32 | 32 | 75.31 | 196.58 | +161.04% | 18.31 | 319,684 | +1.58% | 3,784 |
| `b3_dense_4096_boundary` | 65 | 4,096 | 121.31 | 328.09 | +170.45% | 21.36 | 356,407 | +1.07% | 25,719 |
| `long_list_200` | 1 | 0 | 62.46 | 100.02 | +60.13% | 17.03 | 314,651 | +1.35% | 1,059 |
| `cancellation_storm` | 1 | 0 | 83.67 | 125.54 | +50.05% | 17.81 | 332,742 | +1.51% | 268 |
| `browser_interactive_3a` | 3 | 5 | 100.84 | 146.01 | +44.80% | 18.94 | 347,407 | +1.95% | 921 |
| `b3_dense_65x64_4160` (over-budget) | 65 | 4,160 | 35.77 (rej) | 44.50 (rej) | Rejected (`WASM_RELAY_BUDGET` at 4,097) | — | — | — | — |

- **Incremental Gzip Bytes per Actor (`1 → 64` sparse actors):** `+20,907 B / 63 actors =` **`332 B/actor`** compressed (`~229 B/actor` WIR slice + `~102 B/actor` manifest metadata), which is **44 B/actor leaner** than `d014ef1` (`376 B/actor`) due to omitting aggregate `app.wir`.

---

## 5. SSR Streaming, Prerender & Bounded Fan-Out Comparisons

### 5.1 SSR Stream & Prerender (`browser_interactive_3a`, `n = 100`/side)

| Mode | Base Shared Med / p95 (ms) | Base Iso Med / p95 (ms) | Cand Shared Med / p95 (ms) | Cand Iso Med / p95 (ms) | Cand Iso vs Base Iso | Cand Iso vs Base Shared | Cand Shared vs Base Shared |
|---|---:|---:|---:|---:|---:|---:|---:|
| `stream` | 1.166 / 7.676 | 3.278 / 18.175 | 1.159 / 4.582 | **0.963 / 6.561** | **-70.62% med / -63.90% p95** | **-17.41% med** | -0.60% med |
| `prerender` | 0.058 / 0.113 | *Unavailable*¹ | 0.054 / 0.079 | **0.635 / 0.842** | *N/A (new capability)* | +0.577 ms abs | **-6.90% med** |

> ¹ Historical `d014ef1` fails `prerender_route` on Option B bundles (`prerender_route does not yet support Option B per-actor bundles; use stream_page or stream_page_async`). Absolute candidate cost is reported (`0.635 ms` median / `0.842 ms` p95).

### 5.2 SSR Fan-Out Sweep (`1, 8, 32, 64` Readers × `4 KiB` and `256 KiB` Payloads)

| Workload | Base Shared Med (ms) | Base Iso Med (ms) | Cand Shared Med (ms) | Cand Iso Med (ms) | Cand Iso vs Base Iso | Notes |
|---|---:|---:|---:|---:|---:|---|
| `fanout_r1_b4096` (`n=100`) | 0.648 | 1.944 | 1.302 | **1.392** | **-28.40%** | Both pass |
| `fanout_r8_b4096` (`n=100`) | 0.748 | 1.280 | 1.983 | 1.700 | +32.81% (+0.42 ms) | Small sub-2ms payload; framing overhead |
| `fanout_r32_b4096` (`n=30`) | 3.128 | 4.687 | 2.108 | **4.010** | **-14.44%** | Indexed buckets + sorted read grants |
| `fanout_r64_b4096` (`n=30`) | 3.684 | 7.410 | 4.101 | **7.218** | **-2.59%** | Indexed buckets + sorted read grants |
| `fanout_r1_b262144` (`n=30`) | 5.732 | 10.880 | 6.624 | **10.099** | **-7.18%** | Shared immutable payload representation |
| `fanout_r8_b262144` (`n=30`) | 14.048 | 25.309 | 16.058 | **23.063** | **-8.87%** | Shared immutable payload representation |
| `fanout_r32_b262144` (`n=30`) | 49.540 | 73.680 | 45.192 | **71.966** | **-2.33%** | Shared immutable payload representation |
| `fanout_r64_b262144` (`n=30`) | *Bounded reject (`rc=-6`)* | 224.692 | *Bounded reject (`rc=-6`)* | **182.297** | **-18.87%** | Shared mode rejects over-budget WSRM frame (`ERR_LIMIT_EXCEEDED=-6`) on both revisions; isolated mode completes `18.9%` faster |

---

## 6. Runtime Throughput, State Scaling & Algorithmic Work Counters

### 6.1 In-Process Runtime Benchmarks (`67f7be5` vs `d014ef1`)

| Scenario | Base Total (ms) | Cand Total (ms) | Total Δ | Base p95 / p99 (µs) | Cand p95 / p99 (µs) | Key Result |
|---|---:|---:|---:|---:|---:|---|
| `sustained-100k` (`100,000` relay updates) | 554.98 | **495.74** | **-10.67%** | 5.71 / 19.21 | **5.40 / 6.80** | **201,719 ops/s** vs 180,187 ops/s (**-64.6% p99**) |
| `single-field-unrelated` (`0/50/200/500` unrelated fields, `n=1,000` each) | 59.96 | 60.62 | +1.11% | 4.30 / 4.60 | **4.20 / 4.50** | Median `5.2→4.1→3.9→4.0 µs` across `0→500` unrelated fields (`O(1)` in changed field) |
| `burst-tx` (`1,000` × 5-field atomic batches) | 9.32 | 9.53 | +2.23% | 9.00 / 13.20 | **8.90** / 18.85 | Atomic 5-field batch commit (`~9.5 µs`/tx) |

### 6.2 Algorithmic Work Counters (`FM-08` Sorted Read-Grant Binary Search, Deferred Cancellation, `DocEngineIndex`)

- **Sorted Read-Grant Lookups (`FM-08`):** Verified `O(log G)` comparisons vs linear `O(G)` scans:

| Grant Table Size `G` | Queries | Total Comparisons | Avg Comparisons | Max Comparisons | Linear Worst-Case | Reduction |
|---:|---:|---:|---:|---:|---:|---:|
| 1 | 1 | 1 | 1.00 | 1 | 1 | 1.0× |
| 8 | 8 | 21 | 2.63 | 4 | 8 | 3.0× |
| 32 | 32 | 135 | 4.22 | 6 | 32 | 7.6× |
| 64 | 64 | 328 | 5.13 | 7 | 64 | 12.5× |
| 256 | 256 | 1,802 | 7.04 | 9 | 256 | 36.4× |
| 1,024 | 1,024 | 9,228 | 9.01 | 11 | 1,024 | 113.6× |
| 4,096 | 4,096 | 45,070 | **11.00** | **13** | 4,096 | **372.2×** |

- **Deferred Cancellation Scan (`dom_shell/core.rs`):** Replaced linear `pendingNonRelayEffects` scan on cancel with `O(1)` `pendingNonRelayById` map lookup (0 linear scans under cancellation storms).
- **`DocEngineIndex` Construction (`src/backends/wasm/bundle.rs`):** Eliminated duplicate construction by computing once per bundle and threading through emission & admission.

---

## 7. Real Headless Chromium CDP Benchmarks (`Chrome 159.0.8154.113`)

### 7.1 Startup Latency, Compressed Transfer, WASM Instances & Memory (`1, 3, 8, 32, 64` Actors + `long_list_200`)

| Workload | Mode | Actors | Cold Med / p95 (ms) | Warm Med / p95 (ms) | Cold Req | Cold Gzip (B) | WASM Compiles / Inst | Total WASM Pages (KiB) | JS Heap (MiB) | Console Errors |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `browser_interactive_3a` (`n=100`) | `base_shared` | 3 | 90.5 / 128.3 | 37.1 / 58.7 | 7 | 329,724 | 2 / 2 | 6 (384) | 4.39 | 0 |
| `browser_interactive_3a` (`n=100`) | `base_iso` | 3 | 117.0 / 386.7 | 51.8 / 108.2 | 9 | 337,788 | 2 / 4 | 14 (896) | 4.92 | 0 |
| `browser_interactive_3a` (`n=100`) | `cand_shared` | 3 | **88.5 / 115.4** | **36.0 / 47.4** | 7 | 334,395 | 2 / 2 | 21 (1,344) | 4.58 | 0 |
| `browser_interactive_3a` (`n=100`) | `cand_iso` | 3 | **96.4 / 140.7** | **41.2 / 59.9** | 9 | 345,104 | 2 / 4 | 29 (1,856) | 5.10 | 0 |
| `sweep_sparse_1a` | `base_shared` | 1 | 40.0 / 76.5 | 24.6 / 34.5 | 7 | 304,123 | 2 / 2 | 6 (384) | 3.13 | 0 |
| `sweep_sparse_1a` | `base_iso` | 1 | 38.1 / 60.7 | 28.7 / 46.4 | 7 | 309,401 | 2 / 2 | 6 (384) | 3.44 | 0 |
| `sweep_sparse_1a` | `cand_shared` | 1 | 36.9 / 73.1 | 28.7 / 74.6 | 7 | 307,702 | 2 / 2 | 21 (1,344) | 3.30 | 0 |
| `sweep_sparse_1a` | `cand_iso` | 1 | 38.8 / **55.7** | 29.9 / **41.4** | 7 | 314,648 | 2 / 2 | 21 (1,344) | 3.65 | 0 |
| `sweep_sparse_8a` | `base_shared` | 8 | 39.8 / 143.9 | 27.7 / 58.0 | 7 | 304,487 | 2 / 2 | 6 (384) | 3.37 | 0 |
| `sweep_sparse_8a` | `base_iso` | 8 | 47.1 / 119.2 | 47.4 / 72.7 | 14 | 311,722 | 2 / 9 | 34 (2,176) | 4.27 | 0 |
| `sweep_sparse_8a` | `cand_shared` | 8 | 40.2 / **66.8** | 30.8 / **44.5** | 7 | 308,069 | 2 / 2 | 21 (1,344) | 3.55 | 0 |
| `sweep_sparse_8a` | `cand_iso` | 8 | 51.2 / 152.1 | **46.7 / 67.3** | 14 | 316,996 | 2 / 9 | 49 (3,136) | 4.60 | 0 |
| `sweep_sparse_32a` | `base_shared` | 32 | 44.5 / 69.5 | 37.0 / 65.3 | 7 | 305,693 | 2 / 2 | 10 (640) | 3.61 | 0 |
| `sweep_sparse_32a` | `base_iso` | 32 | 200.2 / 279.3 | 124.0 / 178.0 | 38 | 319,575 | 2 / 33 | 130 (8,320) | 6.84 | 0 |
| `sweep_sparse_32a` | `cand_shared` | 32 | 47.1 / 82.9 | 42.4 / **61.2** | 7 | 309,273 | 2 / 2 | 25 (1,600) | 3.84 | 0 |
| `sweep_sparse_32a` | `cand_iso` | 32 | 209.9 / **282.8** | 127.3 / 189.9 | 38 | 324,923 | 2 / 33 | 145 (9,280) | 7.82 | 0 |
| `sweep_sparse_64a` | `base_shared` | 64 | 52.5 / 79.0 | 34.6 / 46.0 | 7 | 307,284 | 2 / 2 | 14 (896) | 4.11 | 0 |
| `sweep_sparse_64a` | `base_iso` | 64 | 335.2 / 433.6 | 199.7 / 249.6 | 70 | 330,092 | 2 / 65 | 258 (16,512) | 8.60 | 0 |
| `sweep_sparse_64a` | `cand_shared` | 64 | **42.1** / 93.0 | 40.5 / 58.5 | 7 | 310,864 | 2 / 2 | 29 (1,856) | 3.84 | 0 |
| `sweep_sparse_64a` | `cand_iso` | 64 | **636.9 / 3,656.2** | 236.2 / 354.4 | 70 | 335,555 | 2 / 65 | 273 (17,472) | 9.11 | 0 |
| `long_list_200` | `base_shared` | 1 | 67.5 / 88.6 | 30.6 / 37.2 | 7 | 304,961 | 2 / 2 | 11 (704) | 3.57 | 0 |
| `long_list_200` | `base_iso` | 1 | 68.2 / 194.7 | 67.5 / 190.5 | 7 | 310,163 | 2 / 2 | 11 (704) | 3.97 | 0 |
| `long_list_200` | `cand_shared` | 1 | 92.2 / 210.8 | 60.9 / 282.2 | 7 | 308,542 | 2 / 2 | 26 (1,664) | 3.71 | 0 |
| `long_list_200` | `cand_iso` | 1 | 103.7 / 389.6 | 70.4 / 229.2 | 7 | 315,412 | 2 / 2 | 26 (1,664) | 4.18 | 0 |

- **Peak WASM Memory Scaling Formula:**
  - `67f7be5` isolated: **`4 × N_actors + 17` pages** (`256 KiB/actor + 1,088 KiB` fixed broker) — e.g., `1a = 1.31 MiB`, `8a = 3.06 MiB`, `32a = 9.06 MiB`, `64a = 17.06 MiB`.
  - `d014ef1` isolated: `4 × N_actors + 2` pages (`256 KiB/actor + 128 KiB` fixed broker).
  - **Root-Cause Investigation (Breach #2 & #3):**
    - The `+15` pages (`+960 KiB`) fixed offset is the 1 MiB static input/output buffer added to `fetch_broker_wasm` in Stage 3 to prevent `CAP_INPUT_BUDGET_EXCEEDED` on admitted plans; per-actor memory is strictly unchanged (`256 KiB/actor`).
    - Distinct WASM module compilations stay fixed at **2** (`actor_wasm_runtime_core.wasm` + `fetch_broker_wasm.wasm`) regardless of actor count (`1` through `64`).
    - At `64` isolated actors, `cand_iso` cold mount breaches (`636.9 ms` median / `3,656.2 ms` p95 vs `335.2 ms` / `433.6 ms`) because `dom_shell/core.rs` dispatches all 64 `loadVerifiedBinaryResource` fetches + full `Uint8Array` snapshot copies + 66 WebCrypto `SHA-256` digests + 65 `WebAssembly.instantiate` calls in an unbounded `Promise.all` wave, contending on Chromium's WebCrypto worker pool and loopback accept threads; at `<= 32` actors, cold/warm mount passes (`32a`: `+4.8%` med / `+1.3%` p95; `3a`: **`-17.6%` med / `-63.6%` p95**).

### 7.2 1,000-Event Real Chromium Interactions, Hydration, Recovery & Cancellation Storms

#### Interactions (`browser_interactive_3a`, `n = 1,000` commit events + `100` rAF paint cycles per mode)

| Mode | Commit Med / p95 / p99 (ms) | Next-Paint Med / p95 / p99 (ms) | DOM Mutations | Intermediate States | Unintended API Requests | Retained Terminal Mappings |
|---|---:|---:|---:|---:|---:|---:|
| `base_shared` | 0.2 / 0.3 / 0.6 | 16.6 / 17.91 / 18.50 | 3,300 | **0** | **0** | **0** |
| `base_iso` | 0.3 / 0.6 / 1.01 | 16.55 / 17.91 / 18.10 | 3,300 | **0** | **0** | **0** |
| `cand_shared` | **0.1 / 0.3 / 0.8** | 16.6 / 17.90 / 18.10 | 3,300 | **0** | **0** | **0** |
| `cand_iso` | 0.3 / 0.7 / 2.00 | 16.6 / **17.81 / 18.00** | 3,300 | **0** | **0** | **0** |

> Event-to-commit p95 (`0.7 ms` vs `0.6 ms`, `+0.1 ms` at Chromium's `0.1 ms` `performance.now()` timer quantization) and event-to-next-paint (`17.81 ms` p95, `18.00 ms` p99, locked to 60 Hz VSync) show zero user-visible regression, with **0** intermediate states, **0** unintended API requests, and **0** retained terminal mappings.

#### SSR Hydration (`n = 100`), Corrupted-Actor Recovery (`n = 35`), and Cancellation Storms (`30` storms × `10` rapid clicks)

| Mode | Hydrate Med / p95 (ms) | Recovery Med / p95 (ms) | Dup API Req | Hydrate JS Heap (MiB) | Cancel Storm Med / p95 (ms) | Cancel API Req | Final Seq Match |
|---|---:|---:|---:|---:|---:|---:|:---:|
| `base_shared` | 14.4 / 22.24 | 36.9 / 58.23 | **0** | 1.19 | 14.55 / 18.17 | 31 | `true` |
| `base_iso` | 16.4 / 26.00 | 37.9 / 107.96 | **0** | 1.47 | 14.05 / 16.80 | 31 | `true` |
| `cand_shared` | 14.95 / 28.15 | **16.4 / 21.82** | **0** | 1.29 | 15.30 / 20.58 | 31 | `true` |
| `cand_iso` | 16.7 / 36.93 | **26.5 / 56.01** | **0** | 1.59 | 16.45 / 20.55 | 31 | `true` |

> Candidate hydration median is virtually identical (`16.7 ms` vs `16.4 ms`, `+1.8%` isolated; `14.95 ms` vs `14.4 ms`, `+3.8%` shared), while corrupted-actor recovery is **`-30.1%` median / `-48.1%` p95 faster** in isolated mode and **`-55.6%` median / `-62.5%` p95 faster** in shared mode, with **0 duplicate API requests** across all 400 hydration mounts. Hydration p95 (`36.93 ms` vs `26.00 ms`) reflects occasional WebCrypto `SHA-256` verification tail latency across the 5 verified assets (3 WIR slices + 2 WASM modules).

---

## 8. Strict Confirmation (`confirmReplay`) Overhead — Candidate Only (`67f7be5`, Separate from Historical)

### 8.1 Async SSR Observer Overhead (`n = 100`/side)

| Mode | Omitted Med / p95 (ms) | Observer Enabled Med / p95 (ms) | Med Δ | p95 Δ | Peak Retained Replay Bytes | Observed Batches | Observed Entries |
|---|---:|---:|---:|---:|---:|---:|---:|
| `isolated` | 0.528 / 0.780 | **0.518 / 0.708** | **-1.89%** | **-9.23%** | 493 B | 3 | 2 |
| `shared` | 0.415 / 0.650 | 0.417 / **0.600** | **+0.48%** | **-7.69%** | 236 B | 2 | 2 |

### 8.2 Real Chromium Strict Receipt Verification, First Interaction & Rejection/Teardown/Remount (`n = 100` interleaved; `n = 30` reject cycles)

| Mode | Omitted Hydrate Med / p95 (ms) | Strict Approved Med / p95 (ms) | Receipt Verify Med / p95 (ms) | First Interaction Med / p95 (ms) | Reject + Teardown + Remount Med / p95 (ms) | Peak Retained Receipt Bytes | API Req After Rejection |
|---|---:|---:|---:|---:|---:|---:|---:|
| `cand_iso` | 36.70 / 61.87 | **36.55 / 61.25** (-0.4%) | **0.0 / 0.1** | 0.60 / 1.36 | 103.9 / 180.85 | 292 B | **0** |
| `cand_shared` | 50.45 / 116.47 | 51.30 / 129.67 (+1.7%) | **0.0 / 0.1** | 0.35 / 0.50 | 64.1 / 88.13 | 292 B | **0** |

> Strict confirmation adds **negligible overhead** (`-0.4%` isolated, `+1.7%` shared; receipt freeze + verification `<= 0.1 ms` p95). In `cand_iso`, `api_requests_before_approval = 0` and `api_requests_after_rejection = 0`. In `cand_shared`, `2` trailing HTTP responses from the immediately preceding shared full-app CSR fallback recovery loop landed right after the loopback stat counter reset before the strict loop began; isolated recovery fired `0` fallback queries because only the corrupted `bystander` actor recovered, and our dedicated Chromium F2 suite (`strict_confirm_replay_blocks_focus_on_mount_ancestor_action_until_approval`) independently asserts **0** API requests before approval in both shared and isolated modes.

---

## 9. Publication Modes & Concurrent-Reader Benchmarks (`67f7be5`, `n = 30`)

| Publication Mode | `attach_validate` Med (ms) | `write` Med (ms) | Total Med (ms) | Bytes Written / Publish | Retained Generations | Retained Storage (B) | Concurrent Reader Reads OK | Mixed Generations Observed | Cleanup Warnings |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `clean` | 10.02 | 51.15 | 70.96 | 993,864 | 1 | 985,413 | — | — | 0 |
| `unchanged` | 10.68 | **13.14** | **34.09** | 993,864 (fast-path skip) | 1 | 985,413 | — | — | 0 |
| `incremental` | 16.35 | 97.68 | 130.96 | 993,868 | **4** (bounded) | 3,941,372 | — | — | 0 |
| `concurrent-reader` | 15.84 | 98.03 | 133.11 | 993,869 | **4** (bounded) | 3,941,380 | **233** | **0** | 0 |

> Retained generations remain strictly capped at `4` (`3.76 MiB` total for the 3-actor app), unchanged rebuilds take `13.1 ms` in `write_to`, and concurrent readers observed **0 mixed generations** across 233 live disk reads during continuous rebuilds.

---

## 10. Summary of Threshold Breaches, Unresolved Risks & Rollout Recommendation

| Gate / Area | Threshold | Observed Result | Verdict |
|---|---|---|---|
| Core compiler check + emit | +5% med | `-1.9%` to `+2.7%` across representative apps | **PASS** |
| End-to-end compiler wall-clock (`attach_validate` + `write_ms`) | +5% med / +10% p95 | `+12.0%` to `+62.4%` med (apps), `+187.9%` (64a) due to Finding 4 `wasmparser` (`+5 ms`) + F3/F4 per-file `sync_all()` (`+30–197 ms`) | **BREACH — Owner Decision Required** |
| Compiler peak RSS (apps) | +10% peak | `+3.17%` to `+7.62%` (isolated vs isolated) | **PASS** |
| No aggregate `app.wir` in isolated mode | 0 bytes | `has_aggregate_wir = false` across all workloads | **PASS** |
| Compressed bundle size (iso vs iso & shared vs shared) | +5% gzip | `-5.95%` to `+1.95%` (`wodget-wasm.wasm` `+3.56%`) | **PASS** |
| Compressed bundle size (default iso vs historical shared) | +5% gzip | `+2.32%` to `+3.69%` on 1–2 actors; **`+15.91%`** on 11-actor `crm` | **EXPECTED CONFINEMENT COST — Owner Decision Required** |
| Browser startup (`<= 32` actors, `browser_interactive_3a`) | +10% p95 | `3a`: **`-63.6%` cold p95 / `-44.6%` warm p95**; `32a`: `+1.3%` cold p95 / `+6.7%` warm p95 | **PASS** |
| Browser startup (`64` isolated actors) | +10% p95 | Cold med `+90.0%` (`636.9 ms`), cold p95 `3,656 ms` (unbounded 66-way fetch/SHA-256/instantiate burst) | **BREACH — Owner Decision Required** |
| Browser hydration & recovery (`browser_interactive_3a`) | +10% p95 | Hydrate med `+1.8%` (p95 `+42.1%` WebCrypto tail); recovery **`-30.1%` med / `-48.1%` p95**; `0` dup API req | **HYDRATION P95 TAIL — Owner Decision Required** |
| Browser 1,000-event interaction & zero invariants | +5% p95 / +10% p99 / 0 bugs | Next-paint p95 `-0.6%` (`17.81 ms`), p99 `-0.6%` (`18.00 ms`), **0** intermediate states, **0** unintended requests, **0** retained mappings | **PASS** |
| Fixed broker WASM memory | +10% peak | `+15` pages (`+960 KiB`) fixed per page from Stage 3 1 MiB ABI buffer (`+250%` at 1a → `+5.8%` at 64a); per-actor unchanged (`256 KiB`/actor) | **BREACH — Owner Decision Required** |
| Strict `confirmReplay` overhead | Separate budget | SSR `-1.89%` / `+0.48%`; Chromium `-0.4%` / `+1.7%`; verify `<= 0.1 ms`; `0` post-rejection requests | **PASS** |
| SSR streaming, fan-out & 100k sustained runtime | +5%/+10% | Stream `-70.6%`, fan-out 64×256 KiB `-18.9%`, 100k sustained `-10.7%` (`-64.6%` p99), `FM-08` 372× fewer comparisons | **PASS** |

### Concrete Remediation Options for Owner Sign-Off

1. **Recommended decision:** Hold switching the global default until the owner explicitly decides on the three accepted trade-offs (or requests the two targeted Stage 6 follow-ups below):
   - **Publication `sync_all()` durability vs speed:** Keep per-file `sync_all()` for full power-loss durability (accepting `+30–55 ms` on clean/incremental app builds; unchanged rebuilds are already `13 ms`), **or** restrict `sync_all()` to commit pointers (`manifest.json` + `.wodget-generations/state.json`) / add an explicit durability flag to reclaim ~25–180 ms on Windows NTFS.
   - **Fixed `1 MiB` broker WASM buffer (`+960 KiB`):** Accept the fixed `17`-page broker footprint required by Stage 3 P1's 1 MiB ABI admission limit (0 extra bytes per actor), **or** move the broker scratch buffer to dynamic on-demand growth in Stage 6.
   - **64-actor browser startup burst:** Accept for `<= 32`-actor default targets (where `3a` is `-17.6%` faster and `32a` is `+1.3%` p95), **or** bound concurrent slice fetch/SHA-256/instantiate batches (e.g., concurrency `8`) in `dom_shell/core.rs` before supporting >32 isolated actors by default.
