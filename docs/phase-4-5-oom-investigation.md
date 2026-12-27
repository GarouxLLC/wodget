# Phase 4.5 WASM allocation failure & lifecycle teardown remediation

Investigation on 2026-12-27 of candidate `72a4971` / `dd06127` on `feat/phase4-5-integrated` and subsequent targeted lifecycle remediation. These are local synthetic diagnostics, separate from Phase 4.5 benchmark scoring and Verus formal verification.

## Finding

One mounted isolated 64-actor app needs 65 independent linear memories (64 actor memories plus 1 broker memory). In this Windows Chrome 159.0.8154.113 renderer a standalone probe could keep 125 memories live. A second full mount needs 130 if the prior mount is still reachable. Retaining a single disposed handle reproduced the campaign error on mount two. Releasing it and collecting garbage restored the ability to mount in the same page.

The campaign recorded a failure allocating a new actor memory in `diag sweep_sparse_64a cand_iso (loopback_http)`, at `dom-shell.mjs:1:43143`. It did not record the iteration, live memory count, result of the GC request, or a heap retaining path. The report's 1,105 figure is the **planned cumulative allocation count** across 15 samples and two warmups. It cannot establish how many were live. The original trigger remains unresolved. In particular, the diagnostic page uses a local handle and does not run the auto-boot code.

## Original Investigation Evidence (`72a4971`)

The original archive in `harnesses/phase-4-5-bench/results/phase-4-5-raw-samples.json` records 100 cold and 100 warm startup samples for this candidate fixture, with no console errors. A single initialized mount totals 258 WASM pages (64 × 4 actor pages plus 2 broker pages), or 16.125 MiB of linear memory. That figure excludes virtual reservations and other process memory.

The focused Rust driver used the campaign's synthetic sparse fixture and loopback server, a disposable Chrome 159.0.8154.113 profile, and the campaign's actor core (SHA-256 `ef4e6929c82d95202fa6a2bfbe6d34ef95e7cf1810cfbffeb13ef7ea74ee70e6`). The rebuilt broker had the same two-page memory but differed in bytes (103,292 vs 102,636). The regenerated shell matched the archived failure location. The broker difference prevents claiming a bit-identical replay.

| Experiment in one page | Result |
| --- | --- |
| Retain separate one-page memories with maximum one page each | 125 succeeded, the 126th failed (7.8125 MiB live). Repeated after the actor probe with the same result. |
| Retain exported memory from fresh instances of the actor core without mounting an app | 125 succeeded, the 126th failed (23.4375 MiB live). |
| Original 17-cycle loop without memory tracing | Completed. |
| 100 cycles, weak references and a GC request after each unmount | Completed. Samples sometimes still saw one disposed handle and 65 memories. Two final collections left zero. |
| 300 cycles with GC requests and weak references, no intermediate live-count reads | Completed 19,500 instantiations. Two final collections left zero handles, instances or memories. |
| 60 cycles, no forced GC between mounts | Completed. Samples saw one generation of 65 memories. Final collection left zero. |
| Keep the first disposed handle across GC and the next mount | 65 memories after unmount. Mount two failed at the same actor call site. 124 successful instances were observable at the error. Dropping the handle and collecting twice left zero. Mounts three and four succeeded. |
| Retain every disposed handle via a diagnostic wrapper that drops its inner handle | 17 cycles completed. At the last sample all 17 wrappers survived, with zero live WASM instances or memories after GC. |

The standalone probe allocated synchronously. The shell starts several operations concurrently, so the number of fulfilled instantiations observed at rejection can differ. The counts are measurements for this renderer. They are unsuitable as portable limits.

[V8's allocator](https://github.com/v8/v8/blob/main/src/objects/backing-store.cc#L30-L92) uses an 8 GiB virtual reservation for guarded WASM32 memories. [V8's sandbox configuration](https://github.com/v8/v8/blob/main/include/v8-internal.h#L197-L230) gives a 1 TiB default on relevant desktop builds. That gives about 128 reservations before other allocations. The measured ceiling and its independence from initial page count strongly support reservation pressure. [The error site](https://github.com/v8/v8/blob/main/src/wasm/module-instantiate.cc#L2256-L2272) alone cannot identify which [allocation step](https://github.com/v8/v8/blob/main/src/objects/backing-store.cc#L313-L366) failed. These upstream sources describe the mechanism. The probes did not inspect the failing renderer's native allocator.

---

## Confirmed Retaining Paths (Pre-Fix `dd06127`)

A complete audit of `src/backends/wasm/dom_shell/{core,hydrate,caps,drag,history,timers,services}.rs` and `src/backends/wasm/dom_shell.rs` identified four concrete retention and lifecycle-cleanup gaps in the emitted `dom-shell.mjs`:

1. **Public application handle closures captured `mount()`'s lexical environment (`core.rs`):** `mount()` returned `Object.freeze({ unmount, getStats: () => (...), testUnauthorizedFetch, testCrossActorCall, testReplayAttack, testAmbientAttack })` where every method was defined inside `mount()`. Retaining the handle indefinitely kept `mount()`'s entire V8 lexical `Context` alive—including `actorSlots` (every `slot.ex`, `slot.mem`, `slot.mod`), `aInst`, `bInst`, `instList`, `actorEx`, `aMem`, `brokerEx`, `bMem`, `actorLoaded`, `brokerLoaded`, `config`, `hostEnv`, `rootEl`, and telemetry/effect maps.
2. **Incomplete internal teardown in `unmount()` (`core.rs`, `dom_shell.rs`, `hydrate.rs`):** `unmount()` disposed WASM actor/broker state and cleared DOM/effect maps, but left `actorSlots` populated with live `slot.ex`/`slot.mem`/`slot.mod`, never nulled `actorEx`/`aMem`/`brokerEx`/`bMem`/`actorLoaded`/`brokerLoaded`/`lastDisp`, never cleared `actorTelemetryByIdx`/`preloadedWasmCaps`/`compiledWasmCaps`, and `getStats()` read `s.mem.buffer.byteLength` and `bMem.buffer.byteLength` live on every call. In hydration fallback (`resetActorInstance` / `resetActorSlot`), replaced instances were not explicitly disposed prior to re-instantiation.
3. **Standalone auto-boot and `disableAmbientFetch` global retention (`core.rs`):**
   - Standalone auto-boot assigned `globalThis.__WODGET_WASM__ = handle` and never cleared it on `unmount()`.
   - When `hostEnv.disableAmbientFetch` was enabled (including in standalone auto-boot), `globalThis.fetch = () => Promise.reject(...)` installed an arrow closure created *inside* `mount()`, pinning `mount()`'s V8 lexical `Context` on `globalThis.fetch` even after disposal and handle release.
4. **Partial initialization and concurrent instantiation cleanup (`core.rs`):** `disposeOnMountError` was only installed after `WebAssembly.instantiate` and `broker_init` completed. A mid-mount allocation or instantiation failure left already-instantiated actor/broker instances undisposed and allowed concurrent in-flight `WebAssembly.instantiate` promises to settle without disposal.

---

## Implemented Remediation

Implemented in `src/backends/wasm/dom_shell/core.rs`, `src/backends/wasm/dom_shell/hydrate.rs`, `src/backends/wasm/dom_shell.rs`, and regenerated `src/backends/wasm/dom_shell/precomputed.rs` (preserving per-actor WASM memory isolation and `compiledWasmModuleCache` immutable `WebAssembly.Module` reuse):

- **Top-level detached forwarding handle (`createDetachedAppHandle`):** Constructed strictly outside `mount()`'s lexical scope. Holds a single forwarding parameter `live` (cleared to `null` inside `unmount()`'s `finally` block) and snapshots only plain detached data (`cloneDetachedStats`, copying primitive fields plus cloned `telemetry` and `lastErrors` arrays) for post-disposal `getStats()`. `unmount()` is idempotent and reentrancy-safe; post-disposal security probes (`testUnauthorizedFetch`, `testCrossActorCall`, `testReplayAttack`, `testAmbientAttack`) return `{ denied: true, observation: 'Denied', brokerUs: 0 }` (plus `path` for `testUnauthorizedFetch`) without touching retired broker/WASM state or incrementing `brokerSteps`.
- **Deterministic teardown order & reference clearing (`unmount` + `clearMountReferences`):** Completes actor disposal (`actor_dispose`), broker retirement (`brokerRetireActor`), broker cancellation/disposal (`brokerDispose`), host-view disposal, timer/controller abort, DOM listener removal, and `mountedRoots.delete(rootEl)` (each wrapped in `try/catch` so one failing step cannot block subsequent cleanup), snapshots final detached statistics, and then nulls all actor/broker exports, memories, modules, WIR slices, and auxiliary maps (`actorSlots.length = 0`, `actorEx = null`, `aMem = null`, `brokerEx = null`, `bMem = null`, `actorLoaded = null`, `brokerLoaded = null`, `preloadedWasmCaps.clear()`, `compiledWasmCaps.clear()`, etc.). `unmountStarted` and `finalDisposedStats` are declared in `mount()`'s entry preamble to avoid TDZ errors during early mount-error rollback (such as strict SSR confirmation rejection).
- **Identity-sensitive standalone auto-boot & top-level `ambientFetchDisabled`:** `unmount()` clears `globalThis.__WODGET_WASM__ = null` strictly when `globalThis.__WODGET_WASM__ === handle`, preventing an older handle from disturbing a newer mount. `ambientFetchDisabled()` is hoisted to module top level so `globalThis.fetch = ambientFetchDisabled` captures zero `mount()` closure state.
- **Partial initialization, late async completion & `WASM_MEMORY_ALLOCATION_FAILED` diagnostics:** Early `disposeOnMountError` is registered before `WebAssembly.instantiate`; concurrent actor and broker instantiations coordinate via `mountAborted` and `Promise.allSettled`, immediately disposing any late-resolving `WebAssembly.Instance` after an abort. Memory allocation `RangeError`s during actor or broker instantiation are classified into a stable `WASM_MEMORY_ALLOCATION_FAILED` error preserving original `cause`, `role` (`"actor"` or `"broker"`), `requestedActors`, `instantiatedActors`, and actionable guidance without hardcoding 125 or misclassifying `CompileError`, `LinkError`, `TypeError`, or unrelated `RangeError`s.

### Retained-Handle Post-Disposal Statistics Semantics

- `actorMemoryBytes` and `brokerMemoryBytes` report **currently live WASM linear-memory bytes referenced by the handle** (`> 0` while mounted, **`0` after `unmount()`** once all memory references are released).
- `vdomNodesLive`, `activeEffectMappings`, `localToShellMappings`, `persistentEffectMappings`, `terminalEffectMappings`, `orphanedLocalMappings`, `liveBrokerCalls`, `inFlightRequests`, `activeTimers`, `inFlight`, `strictPendingEvents`, and `strictPendingBytes` are `0` post-disposal.
- Historical cumulative totals (`actorWasmBytes`, `brokerWasmBytes`, `wirBytes`, `actorInstanceCount`, `actionsTotal`, `rendersTotal`, `stateCommitsTotal`, `domCommitCount`, `brokerSteps`, `brokerCancelledCount`, `dispatches`, `blockedAttacks`, `lastErrors`) remain available as detached plain data copies.

---

## Verification & Before/After Evidence

All browser evidence below was collected on the same Windows workstation using Chrome `159.0.8154.113`, release binaries (`wodget-prefix-dd06127.exe` vs post-fix `target/release/wodget.exe`), and the synthetic `sweep_sparse_*` / `browser_interactive_3a` workloads. Raw observations are archived in `harnesses/phase-4-5-bench/results/phase-4-5-lifecycle-remediation-bench.json`.

### 1. Positive Control (Pre-Fix `dd06127`) vs Post-Fix Retained-Handle Remount

| Test | Pre-Fix (`dd06127`) | Post-Fix |
| --- | --- | --- |
| 64-actor retained handle after mount 1 `unmount()` + CDP GC | **65** live WASM instances & **65** live memories | **0** live WASM instances & **0** live memories |
| Mount 2 into same root with handle 1 retained | **Failed:** `RangeError: WebAssembly.instantiate(): Out of memory: Cannot allocate Wasm memory for new instance` (125 live instances/memories observable at failure) | **Succeeded** |
| Drop retained handle + 2× CDP GC + mount 3 (pre-fix recovery) | 0 live instances/memories; mount 3 succeeded | N/A (not needed) |
| **Group A:** 100 consecutive 64-actor cycles retaining all 100 handles + CDP GC (`wasm_lifecycle_retention`) | Fails at cycle 2 | **100/100 passed** (6,500 tracked instances; **`0` live instances / `0` live memories** on every sampled cycle 1, 10, …, 100 and at final collection; all 100 handles reachable & `getStats()` safe; root reusable) |
| **Group B:** 100 consecutive 64-actor cycles retaining all 100 handles, **no forced GC between mounts** | Fails at cycle 2 | **100/100 passed, `0` failures** (6,500 tracked instances; natural-GC trend stayed flat at 1 generation / 65 memories and ~5.0–5.3 MiB JS heap across cycles 10–100; **`0` live instances / `0` live memories** after quiescence + final diagnostic GC) |
| **Group C:** Standard lifecycle, multi-root, repeated unmount, detached stats, identity-sensitive `__WODGET_WASM__`, standalone auto-boot (`disableAmbientFetch`), partial init + late concurrent settle, pending fetch/timer, strict SSR rollback + remount, shared mode | Auto-boot & retained handles leaked memories | **Passed** (`0` live instances & `0` live memories after GC across every scenario) |
| **Group D:** Controlled actor/broker allocation failure injection + unrelated error preservation | Raw `RangeError`, undisposed partial instances | **Passed** (`WASM_MEMORY_ALLOCATION_FAILED`, exact `role`/`requestedActors`/`instantiatedActors`/`cause`, partial cleanup to `0` live memories, clean remount; `CompileError`/`LinkError`/unrelated `RangeError` preserved) |

### 2. Focused Before/After Performance Measurements (Uncontended, Same Machine & Chrome)

*(Note on memory units: WASM linear-memory bytes = `4*N + 2` 64 KiB pages per live mount; JS heap = `performance.memory.usedJSHeapSize` after disposal + GC; virtual address-space reservation pressure ≈ 8 GiB guard region per live `WebAssembly.Memory` on 64-bit V8; compiler RSS = Windows `PeakWorkingSetSize`.)*

| Isolated Actors | Cold Mount med / p95 (`before` → `after`, Δ med) | Warm Mount med / p95 (`before` → `after`, Δ med) | Unmount med / p95 (`before` → `after`) | Repeated Unretained Mount med (`before` → `after`, Δ) | Repeated Retained Mount / Unmount med (`after`) | Live WASM Memories After Retained Disposal (`before` → `after`) | JS Heap After Disposal + GC (`before` → `after`) |
| ---: | --- | --- | --- | --- | --- | ---: | --- |
| 1 | 9.90 / 17.45 → **9.20 / 11.73 ms** (-7.1%) | 7.80 / 27.07 → **7.75 / 9.41 ms** (-0.6%) | 0.15 / 0.33 → **0.20 / 0.30 ms** | 7.70 → **7.90 ms** (+2.6%) | 7.50 / 0.10 ms | 2 → **0** | 1.15 → **1.07 MiB** (-6.9%) |
| 8 | 15.10 / 22.69 → **15.35 / 23.40 ms** (+1.7%) | 13.40 / 16.42 → **13.40 / 20.17 ms** (0.0%) | 0.30 / 1.00 → **0.30 / 0.63 ms** | 13.85 → **13.20 ms** (-4.7%) | 12.60 / 0.25 ms | 9 → **0** | 1.64 → **1.15 MiB** (-29.7%) |
| 32 | 38.00 / 45.99 → **37.80 / 54.41 ms** (-0.5%) | 35.35 / 40.62 → **37.15 / 43.89 ms** (+5.1%) | 0.60 / 0.91 → **0.70 / 1.10 ms** | 35.15 → **35.40 ms** (+0.7%) | 36.25 / 0.55 ms | 33 → **0** | 2.92 → **1.25 MiB** (-57.2%) |
| 64 | 72.65 / 78.88 → **70.75 / 79.02 ms** (-2.6%) | 176.30 / 236.15 → **181.70 / 234.29 ms** (+3.1%) | 1.15 / 1.50 → **1.20 / 1.52 ms** | 64.85 → **61.15 ms** (-5.7%) | 65.45 / 1.50 ms | 65 → **0** | 5.12 → **1.22 MiB** (-76.1%) |

- **Representative Interaction (`browser_interactive_3a`, `n = 50` clicks):** `event_to_commit` median `0.20 ms` (p95 `0.655 ms`) → **`0.30 ms` (p95 `0.500 ms`)** (within 0.1 ms `performance.now()` timer coarsening).
- **Emitted Minified `dom-shell.mjs` Size:**
  - `sweep_sparse_64a` / `ui-controls`: `108,289 → 113,103 B` raw (`+4,814 B`), `31,188 → 32,618 B` gzip (`+1,430 B`, `+4.6%`).
  - `browser_interactive_3a`: `187,307 → 192,161 B` raw (`+4,854 B`), `49,746 → 51,195 B` gzip (`+1,449 B`, `+2.9%`).
  - `crm-board`: `194,847 → 199,702 B` raw (`+4,855 B`), `52,287 → 53,704 B` gzip (`+1,417 B`, `+2.7%`).
  - `plan-review`: `215,922 → 220,777 B` raw (`+4,855 B`), `58,053 → 59,484 B` gzip (`+1,431 B`, `+2.5%`).
- **Compiler Wall Time & Peak RSS (`n = 15` interleaved CLI runs):**
  - `crm-board`: `93.01 → 98.73 ms` median (`+6.1%`, prior run `-4.5%`), Peak RSS `23.21 → 23.30 MiB` (`+0.4%`).
  - `sweep_sparse_64a`: `139.50 → 134.04 ms` median (`-3.9%`), Peak RSS `23.56 → 24.07 MiB` (`+2.2%`).

---

## Final Lifecycle Cleanup Addendum (Post-`14faacd` Review Findings 1–6)

Six targeted follow-up findings from the review of `14faacd` were remediated on `feat/phase4-5-integrated` without altering the execution architecture, formal proof scope, or historical Phase 4.5 campaign archives:

| Finding | Implemented Correction | Executable Verification |
| --- | --- | --- |
| **1 — Concurrent init failure tracking** | Routed every successful `WebAssembly.instantiate` result (direct and intercepted, both result shapes, deduplicated via `WeakSet`, ignoring rejections) through common `WeakRef` registration in `crates/wodget-ssr/tests/wasm_lifecycle_retention.rs`. | Group E (`real_chromium_concurrent_init_failure_tracking_and_exactly_once_disposal`): test-only positive control confirms a deliberately retained delayed instance fails the check (`liveInstances >= 1`, `liveMemories >= 1`) and clears to `0/0` when released; delayed sibling actor on actor failure and delayed actors on broker failure settle after rejection, are tracked, and reclaim to `0/0`; root remains reusable. |
| **2 — Primary actor alias release during hydration fallback** | Updated `resetActorSlot(slot)` in `src/backends/wasm/dom_shell/hydrate.rs` to dispose `slot.ex`, clear mount-level `actorEx`/`aMem` when `slot.idx === 0 || actorEx === slot.ex`, and clear `slot.ex`/`slot.mem` before `await WebAssembly.instantiate(...)` (holding no local reference across the `await`). Additionally eliminated a V8 suspended-frame retaining path discovered by the paused `WeakRef` test: `instSlot`, `instActor`, and `instBroker` in `src/backends/wasm/dom_shell/core.rs` now return `null` instead of `ex` and `settled` is cleared to `null` immediately after inspection so `mount()`'s async frame cannot retain initial actor exports across `await hydrateSsrPerActor()`. | Group F (`real_chromium_hydration_fallback_primary_alias_release_and_alloc_failure`): pauses primary `a0` replacement before allocation and confirms `origA0Disposes === 1`, `origA0InstLive === false`, and `origA0MemLive === false` **before** the replacement allocates; covers non-primary `a1` fallback, replacement `WASM_MEMORY_ALLOCATION_FAILED` + clean remount, and strict SSR fail-closed behavior. |
| **3 — Single-owner partial-init disposal** | Removed redundant `partialActorExports`, `partialActorEx`, and `partialBrokerEx` from `src/backends/wasm/dom_shell/core.rs`, establishing `actorSlots[i].ex` (isolated), `actorEx` (shared/legacy), and `brokerEx` (broker) as the sole disposal owners (clearing each owner before calling `actor_dispose()` inside `try/catch`). Regenerated `src/backends/wasm/dom_shell/precomputed.rs` (`-32 B` raw / `-24` to `-27 B` gzip across all workloads). | Group E (`real_chromium_concurrent_init_failure_tracking_and_exactly_once_disposal`): instance-identity disposal counter confirms every instantiated actor receives **exactly 1** `actor_dispose()` call across delayed actor failure, broker failure, export validation failure with throwing disposal, normal mount/unmount with throwing disposal, and shared-mode partial init failure. |
| **4 — Pending-operation async preconditions** | Strengthened Group C Part 1 in `crates/wodget-ssr/tests/wasm_lifecycle_retention.rs` to assert explicit preconditions before unmount (`fetchStarted`, `fetchOutstanding`, `inFlightRequests >= 1`, `liveBrokerCalls >= 1`, host `timer_once` registered and pending, `actorReady`), immediately mount replacement App B into the **same `#root-a`** before delivering A's delayed response (`echo: 999`) and letting A's timer deadline pass, and assert zero effect on App B's DOM, state, action/render/commit/broker counters, and zero errors. | Group C (`real_chromium_standard_lifecycle_and_autoboot_and_hydration`): passed in real Chromium (`hostTimerCancelledForA >= 1`, `hostTimerFiredForA === 0`, `fetchAResolved === true`, App B DOM and counters unchanged, App B remains interactive, `0/0` live instances/memories after teardown). |
| **5 — CI execution & canonical WASM runtime builds** | Registered `wasm_lifecycle_retention` in `.github/workflows/ci.yml`'s `browser` job (installing `wasm32-wasip1`, running `-- --ignored --test-threads=1 --nocapture`, asserting `>= 6` tests passed and `0` failed, and uploading `target/ci-wasm-lifecycle/`). Replaced opportunistic prebuilt/root-CWD reuse in `wasm_lifecycle_retention.rs` with locked canonical builds from each crate's own CWD (`crates/actor-wasm-runtime` and `crates/fetch-broker-wasm`), clearing inherited `RUSTFLAGS`/`CARGO_ENCODED_RUSTFLAGS` so crate-local `.cargo/config.toml` stack limits apply, using separate target directories for core (`--no-default-features`) vs full builds, and validating declared memory pages (broker `== 2`, actor core/full `<= 4`) and required exports. | Verified locally: all **6/6** real-Chromium tests in `wasm_lifecycle_retention` passed in `41.03 s` using the freshly built canonical runtimes. |
| **6 — Interaction benchmark state validation** | Updated `harnesses/phase-4-5-bench/src/lifecycle_bench.rs` to target `#btn-bump` explicitly, assert initial DOM state (`writer-count=0`, `writer-clicks=0`, `reader-count=0`, `reader-theme=light`, `bystander-val=0`), verify warmup clicks and every measured click strictly **outside** the `t0..dt` timer interval, verify `actionsTotal`/`domCommitCount`/`stateCommitsTotal` deltas and `0` runtime errors, and label the metric `synchronous_dispatch_to_dom_commit_ms (distinct from browser paint/presentation)`. Added unit and real-Chromium negative controls rejecting missing `#btn-bump` and no-op clicks with `INTERACTION_VALIDATION_FAILED`. | `cargo test --locked --manifest-path harnesses/phase-4-5-bench/Cargo.toml`: **8/8 passed** (including `interaction_negative_controls_reject_missing_button_and_noop_click_in_chromium`). |

### Focused Sanity Observations (`14faacd` vs Post-Cleanup, No Full Campaign Rerun)

Archived in `harnesses/phase-4-5-bench/results/phase-4-5-lifecycle-cleanup-sanity.json` (`--sanity-only`, Chrome `159.0.8154.113`, leaving historical Phase 4.5 archives untouched):

- **Validated interaction (`browser_interactive_3a`, `n = 50` clicks + `5` warmup):** `synchronous_dispatch_to_dom_commit_ms` median `0.20 ms` (`14faacd`, p95 `0.355 ms`) → **`0.20 ms`** (post-cleanup, p95 `0.455 ms`, `0.0%` median delta); verified `writer-count: 0 → 55`, `writer-clicks: 0 → 55`, `reader-count: 0 → 55`, `reader-theme: light → dark`, `bystander-val: 0`, `actions_delta: 50`, `dom_commits_delta: 100`, `state_commits_delta: 250`, `runtime_errors: 0`. Both interaction negative controls failed with `INTERACTION_VALIDATION_FAILED` as required.
- **64-actor mount/unmount/retained-memory sanity (`sweep_sparse_64a`, `n = 20`):** `0` live WASM memories after both unretained and retained disposal on both builds; cold mount median `51.55 → 57.45 ms` (unmount median `0.90 → 1.00 ms`, sequential single-run machine noise — samples 0–9 were `51.7–56.1 ms` before a mid-run scheduler burst).
- **Emitted minified `dom-shell.mjs` size:** **`-32 B` raw** and **`-24` to `-27 B` gzip** across all five workloads (`sweep_sparse_64a`, `browser_interactive_3a`, `ui-controls`, `crm-board`, `plan-review`).

---

## Remaining Browser-Dependent Limitations

Three distinct factors govern WebAssembly linear-memory behavior in production browsers and must not be conflated:

1. **Avoidable retention of disposed runtime resources (remediated):** Strong references from disposed handles, partial-initialization error paths, standalone auto-boot globals, and hydration fallback replacement aliases are deterministically cleared so retired `WebAssembly.Instance` and `WebAssembly.Memory` objects become immediately eligible for collection.
2. **Browser-controlled garbage collection timing (non-deterministic):** JavaScript cannot force synchronous physical memory reclamation in production. Removing strong references makes disposed memories eligible for collection, but actual reclamation timing under rapid unforced remounts remains governed by the browser engine's garbage collector.
3. **Required memory for simultaneously active isolated actors (architectural / renderer ceiling):** Eliminating post-disposal retention does not reduce the number of linear memories required by *simultaneously live* isolated actors (`N` actors + `1` broker per active mount). A single renderer tab still has a browser- and platform-dependent virtual-address-space ceiling on simultaneously live `WebAssembly.Memory` objects (observed at ~125 on this Windows Chrome build). Two simultaneously active 64-actor mounts in the same renderer tab (130 live memories) will still exceed that renderer ceiling and fail cleanly with `WASM_MEMORY_ALLOCATION_FAILED`.
4. **Unresolved original `72a4971` benchmark trigger:** While the demonstrated disposed-handle retention path is eliminated, the original `72a4971` `diag sweep_sparse_64a cand_iso (loopback_http)` failure did not capture a heap retaining path or GC command result, so its exact trigger is not retroactively attributed solely to handle retention.
