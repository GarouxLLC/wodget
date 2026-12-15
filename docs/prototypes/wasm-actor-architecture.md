# Prototype: Two-WASM-Module Microkernel (WASM-Compiled Actors + Verified `O(1)` Fetch Broker)

> **Scope & Claim Hygiene**: This document records an exploratory prototype on branch `proto/wasm-security-broker` and its measured test evidence. Verus formal verification (`56` obligations, `0` errors, `13/13` negative controls rejected) applies strictly to `crates/fetch-boundary-checked` (`FM-01..03`), compiled unmodified into `fetch_broker_wasm.wasm`. `crates/actor-wasm-runtime` is C1 safe Rust (`#[forbid(unsafe_code)]` in all core modules) structured to be Verus-amenable, **not** formally proved. Runtime security in the browser remains conditional on the explicit, unproved `F-A1..F-A6` host/JS premises. Browser tests and telemetry are test evidence, not a whole-compiler proof, JavaScript-refinement proof, noninterference proof, or production-security claim.

---

## 1. Two-WASM-Module Microkernel Architecture

Traditional Wodget web bundles ship ~250–285 KiB of compiled actor JavaScript (`app.js`) plus `237.7 KiB` of `ses.js` (~500 KiB JS total per app) inside the browser's JS heap. This prototype eliminates **100% of compiled actor JS (`0 B`)** and **100% of `ses.js` (`0 B`)** by splitting execution into two isolated WebAssembly linear-memory instances mediated by an ultra-thin JS DOM patcher:

```
┌─────────────────────────────────────────────────────────────────────────────┐
│  Plane 1: Compiled Actor WASM Instance  (`actor_wasm_runtime.wasm`)         │
│  • Loads real Wodget compiler checked IR encoded as `WIR1` binary (`.wir`)  │
│  • Executes actor state, derived values, `$fn`, actions, resumable `Await`, │
│    resource families/cursors/invalidations, and keyed VDOM diffing in WASM  │
│  • Imports: 4 no-op WASI shims ONLY — ZERO `fetch`, DOM, `window`, or eval  │
│  • Outputs flat binary `WFRM` frame: `[DOM patches, effect intents, stats]` │
└──────────────────────────┬─────────────────────────┬────────────────────────┘
                           │ Binary DOM patches      │ Effect Intents (Fetch/Cancel/Timer)
                           │ (13 opcodes)            ▼
                           │     ┌────────────────────────────────────────────┐
                           │     │  Plane 2: Verified O(1) Security Monitor   │
                           │     │  (`fetch_broker_wasm.wasm`, isolated WASM) │
                           │     │  • Unmodified Verus-verified `Machine::step`│
                           │     │    (`crates/fetch-boundary-checked`, 56    │
                           │     │    obligations, Ghost<Seq<Observation>>)   │
                           │     │  • Constant-time O(1) per-step mediation   │
                           │     │  • Admits ONLY `Observation::Dispatch`     │
                           │     └───────────────────┬────────────────────────┘
                           │                         │ Only on Observation::Dispatch (tag 4)
                           ▼                         ▼
┌─────────────────────────────────────────────────────────────────────────────┐
│  Plane 3: Ultra-Thin JS DOM Shell  (`dom-shell.js` — 344 lines / 8.4 KiB gz)│
│  • Dumb binary DOM patch applier (`nodes: Map<u32, Node>`)                  │
│  • Controlled-input caret/IME guard (`!el._comp && el.value !== text`)      │
│  • Synchronous `preventDefault()`/`stopPropagation()` from policy flags     │
│  • Native `<dialog>`/`popover`, pointer+keyboard drag ID forwarding         │
│  • Snapshotted `nativeFetch` strictly gated behind `Dispatch`; locks down   │
│    ambient `globalThis.fetch` immediately after WASM bootstrap              │
└─────────────────────────────────────────────────────────────────────────────┘
```

### Why Two Isolated WASM Modules?

1. **Microkernel privilege separation**: `actor_wasm_runtime.wasm` executes complex application IR, expressions, and VDOM diffing (~417 KiB), while `fetch_broker_wasm.wasm` is a small (~64 KiB), Verus-verified security kernel with its own isolated linear memory. Even a bug in the actor VM or an arbitrary compiled `.wir` program cannot forge an `Observation::Dispatch` or tamper with broker grant/invocation tables.
2. **Zero `ses.js` needed for actors**: Because compiled Wodget actors execute in isolated WASM linear memory with zero JS object graph access and zero `fetch`/`DOM`/`window` imports, Secure ECMAScript (`ses.js`, `237,664 B`) is no longer required to sandbox actor code.
3. **Real compiler pipeline**: `examples/wasm-actor-prototype/compiler.rs` runs Wodget's real front-end (`source_files::load`, `Policy::from_json`, `compile_profile_at`), extracts the real checked `ir.json` and `app.css`, encodes `ir.json` into compact `WIR1` binary IR (`ir_encoder.rs`), and discards `app.js` and `ses.js` completely (the loopback server rejects `/app.js` and `/ses.js` with `403 Forbidden`).

---

## 2. Before vs. After JS TCB Reduction

All measurements compare traditional Wodget web bundles against the Two-WASM-Module showcase across three real unmodified example apps from `examples/`:

| App (Real Source in `examples/`) | Traditional `app.js` | Traditional `ses.js` | Traditional Total JS | New Compiled Actor JS | New `ses.js` | New `.wir` Binary IR | Per-App JS Eliminated |
|---|---:|---:|---:|---:|---:|---:|---:|
| **`crm-board`** (`examples/crm-board/app.wodget`) | 282,700 B | 237,664 B | **520,364 B** (508.2 KiB) | **0 B** | **0 B** | 11,560 B (11.3 KiB) | **520,364 B** (100% actor+SES) |
| **`p5-company`** (`examples/p5-company.wodget`) | 258,073 B | 237,664 B | **495,737 B** (484.1 KiB) | **0 B** | **0 B** | 8,464 B (8.3 KiB) | **495,737 B** (100% actor+SES) |
| **`ui-controls`** (`examples/ui-controls/app.wodget`) | 281,852 B | 237,664 B | **519,516 B** (507.3 KiB) | **0 B** | **0 B** | 10,619 B (10.4 KiB) | **519,516 B** (100% actor+SES) |

### Shared Runtime Artifacts (Cacheable Once Across All Apps)

| Artifact | Role | Raw Size | Gzip Size | Lines / Notes |
|---|---|---:|---:|---|
| `dom-shell.js` | Sole JS file loaded on page | **27,007 B** | **8,407 B** | **344 total lines** (325 non-empty; includes optional telemetry HUD & attack panel; 0 actor logic, 0 `eval`/`Function`/`innerHTML`) |
| `actor_wasm_runtime.wasm` (`wasm32-wasip1 --release`) | Isolated Wodget Actor VM + VDOM differ | **427,434 B** | **142,082 B** | 4 no-op WASI shims, 11 `extern "C"` exports, `#[forbid(unsafe_code)]` core |
| `fetch_broker_wasm.wasm` (`wasm32-wasip1 --release`) | Verus-verified `O(1)` fetch security monitor | **65,078 B** | **24,749 B** | 4 no-op WASI shims, 12 `extern "C"` exports, ABI v1 100% compatible |

---

## 3. Verified `O(1)` Incremental Broker Upgrade (`@verus-step`)

Upgrading `crates/fetch-boundary-checked` from full-trace replay (`execute`, `O(N^2)` per session) to a formally verified incremental `Machine::step` (`O(1)` per step with `Ghost<Seq<Observation>>` history and zero runtime replay) improved both verification coverage and runtime performance:

| Metric | Before (`O(N^2)` trace replay) | After (Verified `O(1)` `Machine::step`) | Delta |
|---|---:|---:|---:|
| Verus obligations (`crates/fetch-boundary-checked`) | 46 verified, 0 errors | **56 verified, 0 errors** | +10 obligations (`Machine` + `FM-01..03` bridges) |
| `fetch-formal` negative controls rejected | 13 / 13 | **13 / 13** | All mutations & trust-escapes still rejected |
| `fetch_broker_wasm.wasm` size (`wasm32-wasip1`) | 65,635 B raw / 24,845 B gz | **65,078 B raw / 24,749 B gz** | -557 B raw / -96 B gz |
| 500-step scaling benchmark (502 steps) | Quadratic growth (`O(N^2)`) | **2.39–2.94 ms total** (late50/early50 ratio **0.55–0.81**) | Constant-time `O(1)` |
| Real Chromium `crm` avg broker step (`tests/wasm_broker_apps.rs`) | 47.46 µs | **16.95 µs** | **2.80× faster** |
| Real Chromium `crm-board` avg broker step (`tests/wasm_broker_apps.rs`) | 23.40 µs | **4.26 µs** | **5.49× faster** |

---

## 4. Real Headless Chromium End-to-End Measurements

Collected via `cargo test --locked --test wasm_actor_prototype -- --ignored --nocapture` against real headless Chromium (`1280×860`), real `actor_wasm_runtime.wasm`, real `O(1)` `fetch_broker_wasm.wasm`, and Wodget's real local synthetic `Fixture` HTTP server:

| App | JS Files Loaded (`performance.getEntriesByType('resource')`) | Live VDOM Nodes | Binary Patches Applied | Avg Actor Event/Mount→Patch | Avg `O(1)` Broker Step | Real Fixture Dispatches | Blocked Attacks | Unauthorized Server Hits |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| **`crm-board`** | `["/dom-shell.js"]` ONLY (0 `app.js`, 0 `ses.js`) | 214 | 2,301 | 2,693.75 µs *(incl. initial 6-column mount + `p8_move` refresh)* | **16.67 µs** | **28** (`p8_page`, `p8_label`, `p8_move`) | **3** (`/admin/secret`, replay, ambient) | **0** |
| **`p5-company`** | `["/dom-shell.js"]` ONLY (0 `app.js`, 0 `ses.js`) | 194 | 514 | **712.50 µs** | **13.21 µs** | **15** (all 7 `/demo-api/p5_*` routes) | **3** (`/admin/secret`, cross-app `/demo-api/p8_move`, replay) | **0** |
| **`ui-controls`** | `["/dom-shell.js"]` ONLY (0 `app.js`, 0 `ses.js`) | 67 | 251 | **425.00 µs** | **0.00 µs** *(below 100 µs non-COI quantum)* | **0** (0 declared HTTP routes) | **2** (`/admin/secret`, ambient) | **0** |

### Interactive & Security Invariants Verified Live in Chromium

1. **Zero compiled actor JS & zero `ses.js`**: `performance.getEntriesByType('resource')` confirms `/dom-shell.js` is the **sole** `.js` resource loaded across all three apps; requesting `/apps/crm-board/app.js` or `/apps/crm-board/ses.js` from the server returns `403 Forbidden`.
2. **Real mutations via two WASM planes**: In `crm-board`, keyboard drag-and-drop (`Space` → `ArrowDown` → `Enter`) triggers synchronous `preventDefault()` in `dom-shell.js`, dispatches `DRAG_DROP(sourceId, targetId)` to `actor_wasm_runtime.wasm`, evaluates `interaction movement.accept` + `relocate` (`await settled move(...)`) inside WASM, admits `POST /demo-api/p8_move` through `fetch_broker_wasm.wasm`, persists to `Fixture`, and patches `"Stage saved. Refreshing lists..."` into the DOM.
3. **Controlled-input caret preservation across WASM round-trip**: In `ui-controls`, placing the caret at index `2` inside `"Alpha"` and typing `"XY"` via real CDP key events produces `"AlXYpha"` with caret preserved at `4:4`, `0` DOM value clobbers on the focused input (`el.value === text` guard), while the second `<FormField>` sharing `first_value` syncs live to `"AlXYpha"` (`Edits: 2`) and `"A name is required"` toggles cleanly.
4. **Zero unauthorized HTTP hits**: Unauthorized paths (`/admin/secret`), cross-app least-privilege probes (`/demo-api/p8_move` from `p5-company`), one-shot invocation replays, `Command::Ambient`, and direct `globalThis.fetch('/admin/secret')` calls are all denied with **0 unauthorized requests** reaching the Rust server.

---

## 5. Honest Assurance Boundary

| Layer | Current Assurance Status | What It Proves / Does Not Prove |
|---|---|---|
| `crates/fetch-boundary-checked` inside `fetch_broker_wasm.wasm` | **Formally verified (Verus)** — 56 obligations, 0 errors, `13/13` negative controls rejected (`FM-01..03`) | Proves `O(1)` incremental `Machine::step` preserves grant admission, one-shot custody, lifetime/generation retirement, request shape, and data-only return invariants over `Ghost<Seq<Observation>>`. |
| `crates/actor-wasm-runtime` (`actor_wasm_runtime.wasm`) | **C1 safe Rust** (`#[forbid(unsafe_code)]` core, bounded decoding, 8/8 unit tests) | **Not formally verified**. Structured with pure state transitions and explicit bounds so core IR decoding / VM stepping / VDOM diffing are Verus-amenable in future work. |
| `examples/wasm-actor-prototype/web/dom-shell.js` (344 lines) | **Audited thin JS TCB** + deterministic & real-Chromium tests | Subject to unproved `F-A1..F-A6` runtime/host premises (accurate wire encoding, snapshotted `nativeFetch` custody, browser/WASM engine soundness, and server-side authorization). |
| Compiler front-end & `ir_encoder.rs` | **C1 Rust tests** (3 real apps compiled & tested in Chromium) | No whole-compiler, IR-lowering, or JavaScript-refinement proof. |

---

## 6. Running the Prototype & Tests

```powershell
# 1. Build both isolated WASM modules (repo-pinned Rust 1.99.1)
cargo build --locked --release --target wasm32-wasip1 --manifest-path crates/actor-wasm-runtime/Cargo.toml
cargo build --locked --release --target wasm32-wasip1 --manifest-path crates/fetch-broker-wasm/Cargo.toml

# 2. Run deterministic Rust unit tests (no browser required)
cargo test --locked --test wasm_actor_prototype

# 3. Run the full real-Chromium CDP verification across all 3 real apps
cargo test --locked --test wasm_actor_prototype -- --ignored --nocapture

# 4. Launch the interactive local showcase server
cargo run --locked --example wasm_actor_prototype -- 8089
```
