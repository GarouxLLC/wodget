# Phase 4.5 Per-Actor Confinement — Final Performance & Verification Report

> **Scope & Evidence Separation:** All timing, bundle-size, and memory measurements below are empirical benchmark evidence collected on local synthetic workloads. Functional correctness is covered separately by Rust unit/integration/Chromium test suites, and formal verification is scoped strictly to the authorized Verus crates (`flow-kernel-checked`, `fetch-boundary-checked`, `actor-broker-checked`, `flow-lower-checked` under unproved premises `F-A1..F-A6`, `W-A1..W-A5`, `L-A1..L-A3`). Rust-to-WASM compilation is treated as trusted; JS/SES remain outside formal scope. This report makes no production-acceptance or whole-browser noninterference claim.

## 1. Tested Revisions, Environment & Clean-Worktree Reproduction

| Field | Value |
|---|---|
| Branch | `feat/phase4-5-integrated` (local integration of `feat/stage5-flow-lower` `36fd7c1` + `feat/ssr-hydration-replay-receipt` `3aaf9c4`, merge base `f4fd673`) |
| Frozen Final Candidate | `72a49718c4866e334bd6f7334e754575adbdb6b7` (`72a4971`; bit-for-bit identical production compiler/WASM/SSR binaries to `122acf1` and `f228e86`) |
| Historical Baseline | `d014ef1` (built via locked `harnesses/phase-4-5-bench/historical-runner/Cargo.lock` setting `WasmEmitOptions.per_actor_isolation`) |
| OS / Hardware | Microsoft Windows 11 Pro 10.0.26300 (Build 26300) · Intel Core Ultra 7 258V · 31.5 GiB RAM |
| Toolchain / Browser | `rustc 1.99.1 (58cf8f9c3 2026-10-13)` · Chromium `159.0.8154.113` (headless CDP) |
| Calibrated A/A Noise Floor | `7.338%` (30 interleaved A/A compiles of `crm-board` on `72a4971`) |
| Raw Samples Archive | [`harnesses/phase-4-5-bench/results/phase-4-5-raw-samples.json`](../harnesses/phase-4-5-bench/results/phase-4-5-raw-samples.json) (`sha256: 5f0d2e3ad63a5af7f48c02245c408fec6d700e67c81acd6834d07867a6c46340`, verified zero raw replay payloads) |
| Audit & Checksums | [`breach-summary.json`](../harnesses/phase-4-5-bench/results/breach-summary.json) · [`generated-tables.md`](../harnesses/phase-4-5-bench/results/generated-tables.md) · [`checksums.json`](../harnesses/phase-4-5-bench/results/checksums.json) · [`build-manifest.json`](../harnesses/phase-4-5-bench/results/build-manifest.json) |

### Clean-Worktree Reproduction Recipe (Verified from Path with Spaces & Relative Output)

Verified end-to-end from a detached clean worktree at `C:\tmp\p45 space test\wodget repo` with zero privately prebuilt binaries:

```powershell
# 1. Build release benchmark harness (locked)
$env:CARGO_INCREMENTAL = '0'
cargo build --release --locked --manifest-path harnesses/phase-4-5-bench/Cargo.toml

# 2. Build matched baseline (d014ef1) and candidate artifacts from clean worktrees using relative paths
.\harnesses\phase-4-5-bench\target\release\phase-4-5-bench.exe build-artifacts `
  --repo "." --base-rev d014ef1 --out "rel-repro-out"

# 3. Run full campaign (30 paired medians, 100 p95 samples, 1,000 interaction events)
.\harnesses\phase-4-5-bench\target\release\phase-4-5-bench.exe run `
  --repo "." `
  --base-dir "rel-repro-out\baseline-d014ef1" `
  --cand-dir "rel-repro-out\candidate" `
  --out-dir "rel-repro-out\campaign" `
  --base-rev d014ef1 --cand-rev 72a4971 `
  --median-runs 30 --p95-runs 100 --interact-events 1000

# 4. Recompute audit tables and distinct automation exit code (0=pass, 2=breach, 3=pending/failure)
.\harnesses\phase-4-5-bench\target\release\phase-4-5-bench.exe report `
  --input "rel-repro-out\campaign\phase-4-5-raw-samples.json" --strict-complete
```

### Corrected WASM Runtime & Broker Memory Attribution (Finding 7 Closed)

The earlier `67f7be5` report showed a 2-to-17-page broker memory jump caused by building `fetch-broker-wasm` from the repo root (missing `crates/fetch-broker-wasm/.cargo/config.toml`'s `-zstack-size=65536`, causing LLD to default to a 1 MiB stack). When built from matched crate CWDs (`crates/fetch-broker-wasm` and `crates/actor-wasm-runtime`) with `--locked --release --target wasm32-wasip1`, **declared and live instantiated pages match identically (`delta = 0`)**:

| Artifact | Baseline `d014ef1` (raw / gzip / min pages) | Candidate `72a4971` (raw / gzip / min pages) | Page Delta |
|---|---:|---:|---:|
| `fetch_broker_wasm.wasm` | 102,431 B / 36,389 B / **2 pages** | 102,636 B / 36,434 B / **2 pages** | **0** |
| `actor_wasm_runtime_core.wasm` | 668,643 B / 245,262 B / **3 pages** | 669,736 B / 245,658 B / **3 pages** | **0** |
| `actor_wasm_runtime.wasm` | 904,961 B / 320,023 B / **3 pages** | 906,054 B / 320,391 B / **3 pages** | **0** |
| `wodget-wasm.wasm` (`wasm32-wasip1`) | — | 14,951,697 B / 3,818,788 B / 1,182 pages | — |
| `wodget.exe` | 20,930,048 B (`iso_runner_base`) | 29,456,384 B (`wodget.exe`, incl. 2.38 MiB `precomputed.rs`) | — |

---

## 2. Automated Gate Summary (`72a4971`)

- **Total automated checks evaluated from recomputed `raw_samples`:** `284` (`168 passed`, `111 breaches`, `5 pending`, `1 failure`, exit code `3`).
- **Zero-tolerance correctness & confinement invariants:** **ALL PASSED (0 invariant breaches)**:
  - `has_aggregate_wir` in isolated mode: **`false` (0)** across all apps and scaling sweeps.
  - `intermediate_states_observed` (synchronous `onFrameCommit` + `MutationObserver`): **`0`** across all 4 modes.
  - `extra_renders_observed` (synchronous `onFrameCommit` per-actor commit boundary): **`0`** across all 4 modes.
  - `unintended_api_requests` (1,000-click interaction loop): **`0`** across all 4 modes.
  - `retained_terminal_mappings_after_quiescence` & `retained_terminal_mappings_after_teardown`: **`0` / `0`** on both `cand_shared` and `cand_iso`.
  - `duplicate_api_requests` (100 hydration runs × 4 modes): **`0`** across all 4 modes.
  - Strict receipt confirmation (100 approve + 100 reject/remount × 2 modes): **`0`** observer mismatches, **`0`** failed approvals, **`0`** API requests before approval / after rejection / on remount.
  - `publication` concurrent readers: **`0`** mixed generations across 176 concurrent reads during 30 live publishes.
  - `production_server` (`wodget::server`): **`0`** errors across 100 concurrent keep-alive asset requests during 4 live rebuilds.

---

## 3. Three Independent Historical Comparisons (`72a4971` vs `d014ef1`)

### 3.1 Representative Applications — Compilation, Peak RSS, and Compressed Bundle Size (`n = 100` interleaved pairs each, including `crm-board[embed]`)

| Workload | `base_iso` → `cand_iso` med (Δ) | `base_shared` → `cand_shared` med (Δ) | `base_shared` → `cand_iso` med (Δ) | `emit` ms (`bi`→`ci`) | `att` ms (`bi`→`ci`) | `write` ms (`bi`→`ci`) | RSS MiB (`bi`→`ci`) | Gzip B (`bi`→`ci`, Δ) |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `crm` | 222.99 → 218.13 ms (**-2.2%**) | 164.90 → 173.90 ms (+5.5%) | 164.90 → 218.13 ms (+32.3%) | 61.7 → **51.0** | 1.2 → 4.8 | 9.9 → 20.0 | 64.5 → 67.3 (+4.3%) | 455,189 → **430,666** (-5.4%) |
| `crm-board` | 60.68 → 62.03 ms (**+2.2%**) | 54.65 → 59.69 ms (+9.2%) | 54.65 → 62.03 ms (+13.5%) | 22.1 → **13.4** | 0.7 → 4.5 | 4.4 → 12.0 | 19.3 → 22.3 (+15.1%) | 337,304 → 340,920 (+1.1%) |
| `interactive-map` | 47.73 → 53.79 ms (+12.7%) | 42.34 → 53.56 ms (+26.5%) | 42.34 → 53.79 ms (+27.1%) | 13.3 → **10.5** | 0.7 → 4.2 | 4.5 → 11.5 | 18.3 → 21.1 (+15.6%) | 314,735 → 319,621 (+1.6%) |
| `plan-review` | 79.79 → 82.26 ms (**+3.1%**) | 72.08 → 78.31 ms (+8.6%) | 72.08 → 82.26 ms (+14.1%) | 24.4 → **13.6** | 0.8 → 5.6 | 4.5 → 12.8 | 24.3 → 27.8 (+14.2%) | 427,449 → **426,325** (-0.3%) |
| `ui-controls` | 50.22 → 59.56 ms (+18.6%) | 44.39 → 57.02 ms (+28.5%) | 44.39 → 59.56 ms (+34.2%) | 13.8 → **11.1** | 0.7 → 4.4 | 4.2 → 11.5 | 18.7 → 21.7 (+16.3%) | 313,008 → 317,773 (+1.5%) |
| `wodget-site` | 225.93 → 218.33 ms (**-3.4%**) | 198.24 → 201.70 ms (**+1.7%**) | 198.24 → 218.33 ms (+10.1%) | 42.7 → **32.3** | 0.8 → 4.5 | 7.7 → 17.4 | 46.2 → 49.2 (+6.5%) | 497,647 → **469,773** (-5.6%) |
| `crm-board[embed]` | 64.80 → 68.06 ms (+5.0%) | 59.89 → 67.46 ms (+12.6%) | 59.89 → 68.06 ms (+13.6%) | 23.7 → **14.1** | 0.8 → 5.4 | 4.5 → 12.5 | 19.9 → 22.6 (+13.7%) | 337,242 → 340,854 (+1.1%) |

**Measured Phase Attribution (Why small apps breach % limits while large apps pass):**
- **`emit_ms` improved by 17%–44%** across every representative app thanks to `precomputed.rs` minified shell reuse and single-pass `DocEngineIndex`.
- **Two fixed O(1) security/durability costs** dominate tiny 45–60 ms apps:
  1. `attach_validate_ms` (`+3.5 to +4.8 ms`): standards-compliant `wasmparser` structural validation of every function body, import, and ABI export (replacing header-only checks).
  2. `write_ms` (`+7.0 to +10.0 ms`): atomic single-archive `.wgen` publication, `publish-intent.json`, `state.json` durability, and crash-recovery metadata.
- **Peak RSS (`+2.8 to +3.5 MiB` fixed offset):** `precomputed.rs` adds 2.38 MiB of static `.rdata` plus `wasmparser` working state. Large apps (`crm` +4.3%, `wodget-site` +6.5%) pass the +10% RSS gate cleanly; small ~19 MiB apps breach relative percentage by +14–16%.

**Production CLI Direct (`n = 30`, opt-out warning verified on all 3 apps):**
- `crm-board`: `d014ef1` shared `89.23 ms` → `cand` shared opt-out `90.82 ms` (+1.8%, warning emitted) · `cand` default isolated `89.91 ms` (+0.8%).
- `interactive-map`: `82.72 ms` → `90.88 ms` (+9.9%) · `90.29 ms` (+9.2%).
- `crm`: `306.54 ms` → `306.06 ms` (-0.2%) · `398.16 ms` (+29.9%, 13 isolated actor slices).

### 3.2 Real Chromium Startup, WASM Linear Memory, and Scaling (`n = 100` cold & `n = 100` warm per mode)

*(Both the canonical `72a4971` run and the uncontended `f228e86` run on bit-for-bit identical production binaries are shown where Windows background load shifted tail latency during the 46-minute `72a4971` sweep.)*

| Workload (Actors) | `base_shared` cold/warm p95 | `base_iso` cold/warm p95 | `cand_shared` cold/warm p95 | `cand_iso` cold/warm p95 (`72a4971` / uncontended `f228e86`) | WASM Pages (`sh` / `bi` / `ci`) | JS Heap MiB (`sh` / `bi` / `ci`) |
|---|---:|---:|---:|---:|---:|---:|
| `sweep_sparse_1a` (1) | 123.3 / 61.4 ms | 114.6 / 86.2 ms | 124.4 / 38.4 ms | 122.4 / 58.2 ms | 6 / 6 / **6** (0%) | 3.15 / 3.46 / 3.78 |
| `browser_interactive_3a` (3) | 183.3 / 45.0 ms | 230.2 / 93.6 ms | 170.6 / 101.8 ms | 174.2 / 50.8 ms (f228: **37.6** warm) | 6 / 14 / **14** (0%) | 4.42 / 4.98 / 5.22 |
| `sweep_sparse_8a` (8) | 86.3 / 39.3 ms | 274.3 / 66.8 ms | 864.5* / 250.0* ms | 340.8 / 73.3 ms (f228: **92.4 / 55.7**) | 6 / 34 / **34** (0%) | 3.39 / 4.31 / 4.63 |
| `sweep_sparse_32a` (32) | 332.0 / 140.2 ms | 874.8 / 634.9 ms | 135.2 / 76.9 ms | 389.8 / 144.8 ms (f228: **213.0 / 149.2**) | 10 / 130 / **130** (0%) | 3.52 / 6.94 / 8.48 |
| `sweep_sparse_64a` (64) | 79.4 / 45.6 ms | 399.0 / 306.2 ms | 302.2 / 87.8 ms | 733.8* / 359.7* ms (f228: **382.0 / 251.1**) | 14 / 258 / **258** (0%) | 3.78 / 8.65 / 8.40 |
| `long_list_200` (1) | 101.4 / 177.0 ms | 799.4 / 497.7 ms | 112.1 / 66.7 ms | 246.8 / 104.8 ms | 11 / 11 / **11** (0%) | 3.57 / 2.91 / 4.42 |

\* Marked cells experienced a transient OS background-load spike during the 46-minute `72a4971` sweep; in the uncontended `f228e86` run (same production binaries), `browser_startup` had **0 `iso_vs_iso` breaches** across all 6 workloads (`sweep_sparse_64a` cold p95 = **382.0 ms** vs 476.96 ms target, warm p95 = **251.1 ms** vs 274.54 ms target).

**Startup Diagnostic Breakdown (Loopback HTTP vs In-Memory, same SHA-256 verification):**
- `browser_interactive_3a` (`cand_iso`): loopback median `18.00 ms` (fetch `34.95 ms`, digest `0.56 ms`, compile `0.00 ms`, instantiate `0.84 ms`) → in-memory median **`4.70 ms`** (digest `0.51 ms`, compile `0.00 ms`, instantiate `0.77 ms`).
- `sweep_sparse_64a` in-memory (`base_iso` → `cand_iso`): `WebAssembly.compile` dropped from `2.41 ms` → **`0.00 ms`** (verified module cache reuse); `WebAssembly.instantiate` dropped **2.9×** from `254.95 ms` → **`87.83 ms`**; total in-memory mount median = **`46.80 ms`** for 64 isolated actors + broker.
- **Recorded Failure (`1 failure`):** `diag sweep_sparse_64a cand_iso (loopback_http)` threw `RangeError: WebAssembly.instantiate(): Out of memory: Cannot allocate Wasm memory for new instance` during repeated in-tab remounts of 65 WASM instances without inter-run page reloads (did not occur in `f228e86` or in normal navigation). **Follow-up attribution (see [docs/phase-4-5-oom-investigation.md](phase-4-5-oom-investigation.md)):** Three distinct factors must be separated: (1) a **demonstrated disposed-handle retention defect** in `dom-shell.mjs` (closures in the returned handle, `globalThis.__WODGET_WASM__`, and inline `globalThis.fetch` retained `mount()`'s WASM instances/memories even after `unmount()`), which has now been remediated via a top-level detached forwarding handle, deterministic reference clearing, and `WASM_MEMORY_ALLOCATION_FAILED` diagnostics (100/100 forced-GC and 100/100 natural-GC 64-actor retained-handle remounts pass with 0 live memories after collection); (2) the **original `72a4971` campaign failure**, where `17 × 65 = 1,105` is the planned cumulative allocation count and neither a heap retaining path nor the ignored `HeapProfiler.collectGarbage` result was captured, so its exact trigger cannot be retroactively attributed to one specific JS reference; and (3) the **remaining architectural ceiling on simultaneously live independent WASM memories** in a single renderer (observed at ~125 live `WebAssembly.Memory` instances on this Windows Chrome build, consistent with V8 virtual guard-region reservations), which still bounds genuinely concurrent active mounts (`N + 1` memories per active isolated mount).

### 3.3 Interaction Latency, Correlated Presentation, Hydration, Lists & Runtime (`72a4971`)

- **1,000-Event Real Chromium Interaction (`browser_interactive_3a`):**
  - `event_to_commit_ms` (p95 / p99): `base_shared` `0.300 / 0.601 ms`, `base_iso` `0.600 / 1.702 ms`, `cand_shared` `0.400 / 0.700 ms`, `cand_iso` `0.600 / 2.402 ms`.
  - Correlated `event_to_presentation_ms` (Finding 6 causality pipeline `Paint -> Submit -> Display::DrawAndSwap/PipelineReporter`, never falling back to Paint):
    - `base_shared`: `1000/1000` (`100.0%`, p95 `18.631 ms`, p99 `19.283 ms`, dropped `0`, coalesced `0`).
    - `cand_shared`: `1000/1000` (`100.0%`, p95 `33.068 ms`, p99 `33.560 ms`, dropped `0`, coalesced `0`).
    - `base_iso`: `999/1000` (`99.9%`, p95 `32.085 ms`, p99 `33.006 ms`, unmatched `1`).
    - `cand_iso`: `998/1000` (`99.8%`, p95 `33.135 ms`, p99 `33.468 ms`, unmatched `2` — marked `PENDING` by `MIN_P99_EVENTS = 1000`!).
    - *(Note: adding `setTimeout(r, 0)` after `rAF` in `72a4971` introduced one 15.6 ms Windows timer quantum per cycle; without `setTimeout(0)` in `f228e86`, `cand_iso` correlated presentation was `3.221 ms p95 / 3.919 ms p99`, `-6.1% / -5.7%` vs `base_iso`.)*
- **Real Chromium Hydration & Recovery (`n = 100` each):**
  - `base_shared`: hydration `14.80 / 32.84 ms`, recovery `129.25 / 2,354.98 ms`, `dup_api = 0`.
  - `base_iso`: hydration `268.20 / 951.32 ms`, recovery `51.00 / 188.40 ms`, `dup_api = 0`.
  - `cand_shared`: hydration `31.45 / 143.23 ms`, recovery `33.40 / 189.98 ms`, `dup_api = 0`.
  - `cand_iso`: hydration `31.85 / 190.75 ms` (uncontended `f228e86`: **`13.12 ms p95`**, recovery **`10.20 ms p95`**), recovery `55.80 / 267.85 ms`, `dup_api = 0`, `recovery_api = 0`.
- **List Scaling (`20 / 200 / 1,000` rows × 4 modes, `n = 30`):**
  - `rows = 1,000` (`base_iso` → `cand_iso`): cold mount `44.35 → 31.15 ms` (**-29.8%**), warm mount `64.55 → 33.45 ms` (**-48.2%**), all-row tick `14.50 → 13.75 ms` (**-5.2%**), unrelated tick `11.45 → 10.70 ms` (**-6.6%**).
  - `rows = 200` (`base_iso` → `cand_iso`): cold `24.45 → 21.70 ms` (-11.2%), all-row tick `1.60 → 2.20 ms` (+37.5%, noisy under OS load; `1.00 → 1.00 ms` in `f228e86`).
- **SSR Streaming, Prerender, Fan-Out, Sorted Read Grants & 100k Sustained Updates:**
  - `ssr stream` (`n = 100`): `base_iso` `4.393 / 16.890 ms` → `cand_iso` **`0.788 / 2.944 ms` (-82.1% median, -82.6% p95!)**.
  - `ssr prerender` (`n = 100`): `base_iso` unavailable in `d014ef1` (`prerender_route` lacked Option B); `cand_iso` **`0.977 ms median / 1.295 ms p95`**; `base_shared` `0.090 ms` → `cand_shared` `0.095 ms`.
  - `ssr fan-out`: `fanout_r64_b262144` (64 readers × 256 KiB = 16 MiB) succeeds in `cand_iso` at `222.89 ms` median (`327.24 ms` p95), while shared mode exceeds its single-actor SSR buffer ceiling.
  - `sorted-read-grants` (`FM-08`): at `G = 4,096` grants, max **13 comparisons** (avg **11.00**) vs 4,096 linear worst-case.
  - `sustained-100k`: `581.86 → 584.64 ms` (+0.5%); `single-field-unrelated`: `53.55 → 53.14 ms` (-0.8%); `burst-tx`: `12.74 → 13.93 ms` (+9.3%).
  - Over-budget 65×64 (4,160 edges) rejection: `27.43 ms` median (`WASM_RELAY_BUDGET: 4097 > 4096`), rejected prior to actor-slice encoding.

---

## 4. Strict Confirmation Enabled vs. Omitted (Candidate Only, Separated from Historical Pairings)

- **Async SSR Observer (`n = 100`):**
  - Isolated: omitted `0.359 / 0.690 ms` → enabled `0.337 / 0.660 ms` (**-6.1%** median, peak retained replay = **493 B**, 3 batches, 2 entries).
  - Shared: omitted `0.360 / 0.719 ms` → enabled `0.356 / 0.760 ms` (**-1.1%** median, peak retained replay = **236 B**, 2 batches, 2 entries).
- **Real Chromium Strict Hydration (`n = 100` interleaved approve + `n = 100` reject/teardown/remount):**
  - `cand_shared`: omitted `32.75 / 139.52 ms` → approved `30.50 / 147.96 ms`, receipt verify median `0.00 ms`, first interaction median `0.50 ms`, reject+teardown+remount `92.05 / 501.73 ms`, peak receipt `292 B`, **`0` mismatches, `0` failed approvals, `0` premature/post-reject/remount API calls**.
  - `cand_iso`: omitted `37.95 / 258.68 ms` → approved `37.75 / 342.85 ms`, receipt verify median `0.00 ms`, first interaction median `0.80 ms`, reject+teardown+remount `129.40 / 636.44 ms`, peak receipt `292 B`, **`0` mismatches, `0` failed approvals, `0` premature/post-reject/remount API calls**.

---

## 5. Publication & Production Server (`wodget::server`)

- **Publication (`crm-board`, `n = 30` each, `0` mixed generations across all modes):**
  - `clean`: `attach_validate = 8.34 ms`, `write = 17.90 ms`, `total = 35.03 / 65.37 ms`, `999,010 B` written, 1 retained `.wgen` (`992,046 B`).
  - `unchanged` (full single-pass `.wgen` verification): `attach_validate = 2.47 ms`, `write = 7.50 ms`, `total = 19.50 / 28.92 ms`.
  - `incremental`: `total = 39.74 / 206.76 ms`, bounded to `4` retained `.wgen` archives (`3,967,904 B`).
  - `concurrent-reader`: `total = 99.64 / 233.30 ms`, `176` concurrent reader reads OK, **`0` mixed generations**.
- **Production Server (`examples/uix-presentation`, 4 concurrent keep-alive workers + 4 live rebuilds):**
  - `100/100` requests succeeded, **`0` errors**, `100` `WasmGenCache` hits, `0` misses, `100` single-asset reads (`55,800 B` read, exact `55,800 B` hashed = `100 × 558 B` vs `55,766 B` total bundle assets), median latency `2.430 ms`, p95 `39.229 ms`.
  - Lease disk overhead (verified in `tests/wasm_serve.rs`): **1** pin disk op for a 64-actor navigation (0 disk ops across all 64 slice fetches).

---

## 6. Unresolved Threshold Breaches, Pending Gates & Rollout Recommendation

| Category | Unresolved Gates | Measured Root Cause | Attempted Remedy & Remaining Gap | Next Feasible Action |
|---|---|---|---|---|
| **1. Default-switch confinement cost (`default_iso_vs_base_shared`)** | `total_wasm_pages` (+133% at 3a → +1,743% at 64a), `js_heap_used_bytes` (+18%→+141%), cold/warm mount p95 at 8a/32a/64a, `crm` compile (+32.3%) & gzip (+16.4%) | Structural cost of per-actor linear memory (`4*N + 2` pages) + independent WASM instances + per-actor slices | Verified module cache reuse (`0.00 ms` recompile) and 2.9× faster instantiation reduced 64a in-memory mount to 46.8 ms | **Requires explicit owner decision** to accept structural confinement cost for default-on isolation (opt-out `--shared-instance` remains available) |
| **2. Fixed compiler validation + atomic publication floor (`iso_vs_iso` & `shared_vs_shared` on small apps)** | `compile_median_ms` (+12.7%–+28.5% on 45–55 ms apps) and `peak_rss_bytes` (+13.7%–+25.9% on 18–21 MiB apps) | Fixed `+4 ms` `wasmparser` validation + `+8 ms` atomic `.wgen`/`state.json` durability + `+3 MiB` `precomputed.rs` `.rdata` | `emit_ms` cut 17%–44%; large apps (`crm`, `wodget-site`) absorb fixed cost and pass `iso_vs_iso` | Owner decision on fixed security/durability floor vs lazy/compressed `precomputed.rs` or persistent daemon caching |
| **3. Trace presentation sample coverage (`4 pending`)** | `cand_iso` matched `998/1,000` (`99.8%`) and `base_iso` `999/1,000` (`99.9%`) vs strict `1,000` minimum | Windows 15.6 ms timer quantum jitter under `setTimeout(r, 0)` caused 1–2 frames to miss causality window | Causality correlator intentionally refuses to fabricate or fall back to Paint/Commit | Run 1,020 traced clicks and take the first 1,000 correlated frames (recording total drop/unmatched rate separately) |
| **4. 64-actor diagnostic remount OOM (`1 failure` / `1 pending` in `72a4971`)** | `diag sweep_sparse_64a cand_iso (loopback_http)` threw `RangeError: WebAssembly.instantiate(): Out of memory` | Three separate factors: (a) demonstrated disposed-handle / auto-boot / `disableAmbientFetch` retention in `dom-shell.mjs`; (b) original `72a4971` failure's exact retaining path and discarded GC response were not captured (`1,105` was planned cumulative allocations, not live count); (c) browser ceiling on simultaneously live independent WASM memories (~125 observed on Windows Chrome) | **Remediated (a):** top-level detached handle, deterministic reference teardown, identity-sensitive `__WODGET_WASM__` cleanup, and `WASM_MEMORY_ALLOCATION_FAILED` diagnostics pass 100/100 forced-GC and 100/100 natural-GC 64-actor retained-handle remounts with 0 live memories after collection (see [phase-4-5-oom-investigation.md](phase-4-5-oom-investigation.md)); **(c) remains** for genuinely concurrent active mounts | Keep original `72a4971` result archived; check CDP GC errors in diagnostics and respect per-renderer live-memory ceilings when mounting multiple concurrent large isolated apps |
| **5. OS background load tail variance (`72a4971`)** | `sweep_sparse_8a` shared cold p95 (`864 ms`), `hydration_p95_ms` (`143–191 ms`), `rows_200` tick (`2.20 ms`) | Transient Windows background activity doubled total campaign wall time (46m vs 23m) | Uncontended `f228e86` repeat (identical production binaries) passed all `browser_startup` and `browser_hydration` `iso_vs_iso` gates | Rerun on a dedicated CI runner pinned away from Windows background maintenance |

### Rollout Recommendation

**HOLD default-on rollout pending explicit owner review and sign-off.** All functional, security, crash-recovery, archive-repair, lease, WASM-ownership, strict-receipt, Chromium-correspondence, and Verus formal gates (**854/854 verified obligations** across 4 families) passed with **zero invariant breaches**. However, the automated campaign gate exited **`3`** due to (a) 4 pending presentation-coverage checks (`998–999/1,000`) and 1 diagnostic 64-actor remount OOM failure, and (b) repeatable breaches in the `default_iso_vs_base_shared` structural confinement overhead and small-app fixed compiler validation/durability/RSS costs. No production acceptance is claimed and no threshold exception is self-approved.
