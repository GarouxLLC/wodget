# Wodget WebAssembly Compilation Target

> **Scope & Claim Hygiene**: This document describes Wodget's first-class
> WebAssembly compilation target (`compile-wasm`, `compile-wasm-embed`,
> `--target=wasm`) and its `pn3.embed.wasm.confined.v1` classification profile.
> Scoped Verus formal verification (`56` obligations, `0` errors, `13/13`
> negative controls rejected) applies strictly to `crates/fetch-boundary-checked/`
> (`FM-01..03`), compiled unmodified into `fetch_broker_wasm.wasm`.
> `crates/actor-wasm-runtime/`, `crates/gateway-capability-wasm/`, the Rust
> compiler emitter (`src/backends/wasm/`), and `dom-shell.mjs` are C1 test
> evidence only — **not** formally proved. No whole-compiler, IR-lowering,
> JavaScript-refinement, noninterference, or production-security claim follows
> from this target. Runtime claims remain conditional on the explicit, unproved
> **`W-A1..W-A4`** premises below (and **`F-A1..F-A6`** for classic SES
> bundles). External services always retain server-side authorization.

---

## 1. Architecture Overview

The WebAssembly target replaces compiled actor JavaScript (`app.js`) and Secure
ECMAScript (`ses.js`) with two isolated WebAssembly linear-memory planes plus an
ultra-thin ES module DOM shell (`dom-shell.mjs`):

1. **Actor Plane (`actor_wasm_runtime_core.wasm` / `actor_wasm_runtime.wasm` + `app.wir`)**:
   - The compiler lowers checked Wodget programs (`crate::check::Checked`)
     directly into deterministic `WIR1` v4 binary IR (`app.wir`, single encoder
     in `src/backends/wasm/ir_encode.rs`, no `ir.json` round-trip) with a
     deduplicated `StringTable` (`u32` string indices, backwards-compatible with
     v1/v2/v3), event activation metadata, and stream EOF support.
   - `crates/actor-wasm-runtime/` (`wasm32-wasip1 --release`,
     `#[forbid(unsafe_code)]` core, zero external crate dependencies,
     `-zstack-size=131072` -> `192 KiB` / 3-page initial linear memory) builds
     in two feature-gated profiles (`default = ["doc-engine"]`):
     - **`actor_wasm_runtime_core.wasm`** (`--no-default-features`,
       `395,490 B` raw / `145,480 B` gzip, `-29.5%` raw vs. full baseline) for
       apps that do not use document engine features (`runtime_profile: "core"`,
       `needs_doc_engine: false`).
     - **`actor_wasm_runtime.wasm`** (full, `611,379 B` raw / `216,524 B` gzip)
       for apps using the pure-Rust in-WASM document engine
       (`crates/actor-wasm-runtime/src/doc_engine.rs` — Markdown and plain-text
       parsing, selection/block/inline/table editor sessions, and export).
   - Executes actor state, derived values (with cross-commit memoization),
     `$fn`, actions, resumable `await`, resource families, incremental streams,
     and keyed VDOM diffing (`Arc<Program>` zero-clone view rendering, `O(log n)`
     `IndexedMap`/`IndexedSet` keyed-`{#each}`/listener indexing, and
     `Arc`-shared `Value::List`/`Value::Record`/`locals` snapshots) inside
     isolated WASM linear memory.
   - Imports only 4 no-op WASI preview1 shims (`environ_get`,
     `environ_sizes_get`, `fd_write`, `proc_exit`) — **zero** `fetch`, DOM,
     `window`, or `eval` imports.
2. **Verified Security Broker Plane (`fetch_broker_wasm.wasm`)**:
   - Compiles the unmodified Verus-verified `O(1)` incremental `Machine::step`
     from `crates/fetch-boundary-checked/` into a separate WASM instance
     (`65,107 B` raw / `24,761 B` gzip, `-zstack-size=65536` -> `128 KiB` /
     2-page initial linear memory, `-88.2%` vs. default 1,088 KiB stack floor).
   - Enforces declared/approved grants, one-shot invocation custody,
     lifetime/generation retirement, request shape/origin/method/field rules,
     and `broker_check_data` data-only return verification.
3. **Modular, Tree-Shaken DOM Shell (`dom-shell.mjs`)**:
   - Emitted per-app from 8 focused Rust submodules
     (`src/backends/wasm/dom_shell/{core,drag,canvas,timers,history,services,documents,caps}.rs`)
     guided by `DomShellFeatures::from_checked` (`dom_shell::emit_for`),
     omitting unused adapters (cutting `dom-shell.mjs` by **18–72% raw**, down
     to `42.4 KB` raw / `11.9 KB` gzip for `ui-controls`).
   - Clean ES module exporting `mount(rootEl, hostEnv)` and
     `verifyWasmCapability(spec)` with **zero** `app.js`, **zero** `ses.js`, and
     **zero** `eval`/`Function`/`innerHTML`.
   - Implements **26/26 `HostAdapter` parity** (`dom_shell::emit_all()`) with
     the Classic web target: binary `WFRM` DOM patching, controlled-input
     caret/IME preservation, synchronous `preventDefault()`/`stopPropagation()`
     policy flags, user-activation-gated `clipboard_write` and `print_page`
     (with `compile-wasm-embed` rejecting `print_page` under shared-document
     admission), `external_open`, `visibility`, `range` snapping, bundled binary
     image and `@font-face` asset resolution, document reader/editor DOM
     bridges, Classic-parity pointer & keyboard Kanban drag-and-drop
     (`data-dragging="true"`, `data-drag-over="true"`, floating
     `.lab-drag-overlay` clone in `.lab-drag-layer` shadow root), incremental
     NDJSON `Kind::Stream` delivery (`cap_on_chunk` + actor stream EOF), and
     snapshotted `fetch()` gated strictly behind `Observation::Dispatch`.

---

## 2. CLI Commands & Emitted Artifacts

```text
# Standalone WASM bundle (app.wir, app.css, dom-shell.mjs, index.html, manifest.json, flow-contract.evidence.json)
wodget [--root DIR] [--target-profile=web-legacy|web-uix-1] [--runtime-dir=DIR] [--flow-contract=FILE] [--application-base=/apps/name/] compile-wasm SOURCE POLICY OUT

# Equivalent flag form
wodget --target=wasm [--embed] [--runtime-dir=DIR] [--flow-contract=FILE] compile SOURCE POLICY OUT

# Embeddable module bundle (omits index.html; ready for host mount(rootEl, hostEnv))
wodget [--root DIR] [--target-profile=web-legacy|web-uix-1] [--runtime-dir=DIR] [--flow-contract=FILE] compile-wasm-embed SOURCE POLICY OUT
```

### Emitted Files

| Artifact | Standalone (`compile-wasm`) | Embed (`compile-wasm-embed`) | Purpose |
|---|---:|---:|---|
| `app.wir` | Yes | Yes | Deterministic `WIR1` v4 binary IR (`StringTable` deduplication) |
| `app.css` | Yes | Yes | Compiled stylesheets (including drag/focus rules & `@font-face`) |
| `assets/*` | Optional (when declared) | Optional (when declared) | Bundled binary image and font assets, recorded with SHA-256 digests in `manifest.json` (`assets`) |
| `dom-shell.mjs` | Yes | Yes | Modular, tree-shaken ES module DOM shell (`mount`, `verifyWasmCapability`, feature-gated adapters up to 26/26 parity, NDJSON streaming) |
| `manifest.json` | Yes | Yes | Schema v1 manifest: SHA-256 digests, `wir_version: 4`, `runtime_profile` (`"core" \| "full"`), `needs_doc_engine`, `dom_shell_features`, bundled `assets`, `ses_required: false`, `fetch_profile` (`pn3.embed.wasm.confined.v1`), verified broker routes/plans (including `ndjson: true` stream routes), capability manifest, `op_to_binding`, `flow_contract` digest & status |
| `flow-contract.evidence.json` | Yes | Yes | Flow-contract canonical identity and `not_requested` / `checked` status |
| `index.html` | Yes | No | Minimal standalone host page with strict CSP and zero inline scripts |
| `actor_wasm_runtime_core.wasm` / `actor_wasm_runtime.wasm`, `fetch_broker_wasm.wasm` | Optional (`--runtime-dir`) | Optional (`--runtime-dir`) | Prebuilt WASM runtime binaries copied into bundle & hashed in `manifest.json` (`--runtime-dir` selects `actor_wasm_runtime_core.wasm` automatically for `"core"` bundles when present) |
| `app.js`, `ses.js` | **Never (0 B)** | **Never (0 B)** | Completely eliminated |

### Standalone Content Security Policy (CSP)

`index.html` ships a strict meta CSP with zero inline scripts and zero JS
`unsafe-eval`:

```http
default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; connect-src 'self'; img-src 'self'; font-src 'none'|'self'; base-uri 'none'; form-action 'none'; object-src 'none'
```

`'wasm-unsafe-eval'` permits WebAssembly compilation without enabling JavaScript
`eval()` or `new Function()`.

---

## 3. Dual Injected Capabilities (WASM + JS, Zero SES)

Hosts mounting `dom-shell.mjs` via `mount(rootEl, hostEnv)` can inject
**intermixed** WASM capabilities and JS capabilities in the same application,
without loading `ses.js`:

### A. Injected WASM Capabilities (`Trust::ConfinedWasm`, `kind: "wasm"`)

- **Admission (`src/providers/neutral/`)**:
  - Binding manifests declare `"trust": "confined_wasm"`, a mandatory 64-hex
    `source_digest` pinning the exact `.wasm` module bytes, and an optional
    `allowed_imports` allowlist (defaults to `[]` / zero ambient imports;
    rejected on non-WASM bindings even if empty).
  - Admitted through the unmodified Verus-verified
    `fetch_boundary_checked::effect_plan::check_plan`.
- **Runtime Verification & State-Machine ABI v1 (`gateway-capability-wasm`)**:
  - Before instantiation, `verifyWasmCapability(spec)` computes SHA-256 over
    the `.wasm` bytes (rejecting mismatches with `CAP_DIGEST_MISMATCH`) and
    inspects `WebAssembly.Module.imports(mod)` against `allowedImports`
    (rejecting any undeclared/forbidden import such as `env.fetch` with
    `CAP_FORBIDDEN_IMPORT`).
  - Each invocation instantiates a **fresh** linear-memory WASM instance and
    drives the 9-export C-ABI v1 state machine (`cap_abi_version`,
    `cap_input_ptr`, `cap_output_ptr`, `cap_output_len`, `cap_init_plan`,
    `cap_start` -> `STATUS_NEED_TRANSPORT = 1` -> `O(1)`
    `fetch_broker_wasm.wasm` `broker_step(Issue)` -> host `fetch()` ->
    `cap_on_response` / `cap_on_chunk` -> `broker_step(Return)` ->
    `cap_dispose`).
  - Reference declarative REST/JSON gateway runtime:
    `crates/gateway-capability-wasm/` (`72,102 B` raw / `28,654 B` gzip on
    `wasm32-wasip1 --release`, `128 KiB` / 2-page initial linear memory via
    `-zstack-size=65536`, zero external crate dependencies,
    `#[forbid(unsafe_code)]` core, 4 WASI preview1 shims only, 0 DOM/fetch
    imports).

### B. Injected JS Capabilities (`Trust::TrustedHost`, `kind: "js"`)

- Receives deeply frozen data-only arguments (`deepFreeze`) and a one-shot
  `ctx.transport.fetch` mediated through `fetch_broker_wasm.wasm`.
- Return values are walked and verified via `broker_check_data` to reject
  functions, symbols, accessors, and non-plain objects before reaching the WASM
  actor.
- **Honest trust classification**: Injected JS capabilities execute as
  host-trusted JavaScript (not confined by SES).

---

## 4. `pn3.embed.wasm.confined.v1` Classification & `W-A1..W-A4` Premises

`src/providers/neutral/fetch_profile.rs` (`classify_wasm_trusts`,
`classify_wasm_checked`, `build_wasm_report`, and `WasmManifest.fetch_profile`)
classifies every WASM bundle deterministically:

| Bundle Configuration | Profile Scope | Status | Reasons |
|---|---|---|---|
| Exclusively `confined_wasm` bindings (or 0 external PN providers), fetch-free host adapters, no legacy transports, valid source pins | `pn3.embed.wasm.confined.v1` | `applicable_conditional` | `[]` |
| Mixed `confined_wasm` + `trusted_host` (injected JS capabilities) | `pn3.embed.wasm.confined.v1` | `ineligible` | `["trusted_provider"]` |
| Any `confined_adapter` (SES JS adapter) in a WASM bundle | `pn3.embed.wasm.confined.v1` | `ineligible` | `["incompatible_trust"]` |
| Legacy `wire`/`json`/`ndjson` standalone transport or unmapped host adapter | `pn3.embed.wasm.confined.v1` | `ineligible` | `["legacy_transport"]` / `["unmapped_host"]` |
| Stale/missing compiler source pin inventory (`runtime-sources.json`) | `pn3.embed.wasm.confined.v1` | `incomplete` | `["source_inventory"]` |

Conversely, supplying `confined_wasm` to an SES `pn2.embed.ses.confined.fetch.v1`
report fails closed as `ineligible` with `incompatible_trust`.

### Explicit Unproved Runtime/Host Premises (`W-A1..W-A4`)

An `applicable_conditional` classification under `pn3.embed.wasm.confined.v1`
is conditional on four explicit, unproved runtime/host premises (analogous to
`F-A1..F-A6` for SES):

| Premise | Statement | Evidence / Limitation |
|---|---|---|
| **W-A1** | The browser WebAssembly engine isolates linear memory and enforces verified import tables (`WebAssembly.Module.imports` allowlist; zero ambient `fetch`/DOM/`window` imports) for `actor_wasm_runtime_core.wasm`/`actor_wasm_runtime.wasm`, `fetch_broker_wasm.wasm`, and all `confined_wasm` capability modules. | Pre-instantiation digest & import-table checks (`verifyWasmCapability`) + Chromium negative tests; WASM engine is not proved. |
| **W-A2** | Compiler IR encoding (`WIR1` v4 `StringTable`), `actor_wasm_runtime_core.wasm`/`actor_wasm_runtime.wasm` (`#[forbid(unsafe_code)]` core, optional `doc-engine`), and broker policy/plan derivation faithfully implement the admitted program and policy without introducing ambient authority. | Deterministic compiler/runtime unit tests (`tests/wasm_parity.rs`, `LAB-048`) + `fetch-boundary-checked::effect_plan::check_plan`; IR lowering and actor VM remain unproved. |
| **W-A3** | `dom-shell.mjs` faithfully enforces digest/import checks, encodes wire requests for `fetch_broker_wasm.wasm`, gates snapshotted `fetch()` strictly behind `Observation::Dispatch`, enforces one-shot transport handles and `broker_check_data` on JS returns, and introduces no `eval`/`Function`/`innerHTML`. | Static/unit/Chromium CDP tests including tamper/import/replay/unauthorized negative controls; JS shell refinement remains unproved. |
| **W-A4** | The host authenticates the complete admitted bundle (`manifest.json` digests and independent approval), enforces strict CSP (`script-src 'self' 'wasm-unsafe-eval'`), supplies conforming transport/capabilities, and relies on browser/Rust/Verus/SMT platform soundness; backends retain server-side authorization. | Artifact digests and host contract tests; a malicious host or unverified platform is excluded. |

---

## 5. Verified Compiler & Browser Runtime Benchmarks

Independently measured against release `wodget.exe`, freshly built
`wasm32-wasip1 --release` modules, and real headless Chromium CDP across
`crm`, `crm-board`, `interactive-map`, `plan-review`, `ui-controls`, and
`wodget-site` (C1 test evidence only).

### Compiler Release Speed & Peak Memory (`dc2038d` -> `5fa6035`, interleaved A/B, 1 warmup + 5 pairs, Win32 `K32GetProcessMemoryInfo`)

Compact copy-on-write `DepMap`/`NameSet` IR metadata (`size_of::<ir::Expr>()`
`280 B -> 240 B`, `size_of::<ir::Dependency>()` `160 B -> 144 B`), frontend
clone elimination, and interned `flow_contract` lowering (`Sym(u32)` +
`PreparedGraph`) preserve **100% byte-for-byte `ir.json` SHA-256 identity**
across all five benchmark apps while reducing peak RSS up to **-34.6%** and
commit up to **-38.5%**:

| App | Mode | Median Time (Before -> After) | Peak RSS (Before -> After) | Peak Commit (Before -> After) |
|---|---|---:|---:|---:|
| `crm` | `compile-wasm` | 291.1 -> **264.6 ms (-9.1%)** | 82.60 -> **54.04 MB (-34.6%)** | 76.32 -> **46.91 MB (-38.5%)** |
| `crm` | `compile-web` | 876.8 -> **811.8 ms (-7.4%)** | 174.66 -> **146.07 MB (-16.4%)** | 210.75 -> **180.13 MB (-14.5%)** |
| `crm-board` | `compile-wasm` | 59.3 -> **53.2 ms (-10.2%)** | 12.57 -> **10.72 MB (-14.8%)** | 5.06 -> **3.18 MB (-37.2%)** |
| `crm-board` | `compile-web` | 106.1 -> **97.5 ms (-8.2%)** | 19.86 -> **17.30 MB (-12.9%)** | 13.71 -> **10.89 MB (-20.6%)** |
| `interactive-map` | `compile-wasm` | 41.5 -> **40.0 ms (-3.7%)** | 11.58 -> **10.55 MB (-8.9%)** | 4.69 -> **3.65 MB (-22.2%)** |
| `interactive-map` | `compile-web` | 123.1 -> **114.3 ms (-7.2%)** | 16.73 -> **15.86 MB (-5.2%)** | 11.30 -> **10.32 MB (-8.7%)** |
| `plan-review` | `compile-wasm` | 91.4 -> 98.3 ms (+7.6%) | 20.22 -> **15.65 MB (-22.6%)** | 12.40 -> **7.67 MB (-38.1%)** |
| `plan-review` | `compile-web` | 248.3 -> **219.7 ms (-11.5%)** | 41.02 -> **36.10 MB (-12.0%)** | 41.28 -> **35.64 MB (-13.7%)** |
| `ui-controls` | `compile-wasm` | 54.5 -> **51.8 ms (-5.0%)** | 11.50 -> **10.92 MB (-5.1%)** | 3.98 -> **3.37 MB (-15.3%)** |
| `ui-controls` | `compile-web` | 127.3 -> 129.9 ms (+2.0%) | 17.74 -> 17.91 MB (+0.9%) | 11.03 -> 11.21 MB (+1.7%) |

On the 11-actor `crm` app, `compile-wasm` is **3.07x faster** than `compile-web`
(`264.6 ms` vs. `811.8 ms` median) with **-63.0% lower peak RSS** (`54.04 MB`
vs. `146.07 MB`).

### Per-App `.wir` (`WIR1` v3 -> v4 `StringTable`) & Tree-Shaken `dom-shell.mjs`

| App | Runtime Profile | `.wir` Raw (Before -> After) | `.wir` Gz (Before -> After) | `dom-shell.mjs` Raw (Before -> After) | `dom-shell.mjs` Gz (Before -> After) |
|---|---|---:|---:|---:|---:|
| `ui-controls` | `core` | 10,660 -> **7,651 B (-28.2%)** | 2,004 -> 2,176 B | 149,987 -> **42,436 B (-71.7%)** | 36,000 -> **11,949 B (-66.8%)** |
| `interactive-map` | `core` | 12,856 -> **11,019 B (-14.3%)** | 3,307 -> 3,678 B | 149,987 -> **74,381 B (-50.4%)** | 36,000 -> **19,828 B (-44.9%)** |
| `crm-board` | `core` | 11,571 -> **9,225 B (-20.3%)** | 3,161 -> 3,363 B | 149,987 -> **82,146 B (-45.2%)** | 36,000 -> **21,561 B (-40.1%)** |
| `crm` | `core` | 380,758 -> **209,779 B (-44.9%)** | 57,394 -> **31,240 B (-45.6%)** | 149,987 -> **94,142 B (-37.2%)** | 36,000 -> **24,561 B (-31.8%)** |
| `plan-review` | `full` | 38,182 -> **25,784 B (-32.5%)** | 7,439 -> 7,968 B | 149,987 -> **123,018 B (-18.0%)** | 36,000 -> **29,428 B (-18.3%)** |
| `wodget-site` | `core` | 206,214 -> **139,885 B (-32.2%)** | 45,213 -> **43,753 B (-3.2%)**\* | *(prototype `dom-shell.js` 51,702 B)* | — |

\*`wodget-site` gzip measured via prototype fixed-Huffman `gzip.rs`; all other apps measured via standard Deflate.

### Browser Linear Memory & `Event->Patch` Latency (Real Headless Chromium CDP)

Stack-size tuning (`-zstack-size=65536` for `fetch-broker-wasm` and
`gateway-capability-wasm`; `-zstack-size=131072` for `actor-wasm-runtime`)
eliminates Rust's default 1 MiB WASM stack floor, while `Arc<Program>`,
`IndexedMap`/`IndexedSet`, `Arc`-shared values/locals, and cross-commit derived
memoization cut browser `Event->Patch` latency by **15–67%**:

- **Broker WASM linear memory** (`wasm_target` CDP): `1,114,112 B` (1.06 MB) -> **`131,072 B` (128 KiB, -88.2%)**
- **Actor WASM linear memory** (`wasm_target` CDP, `core` runtime): **`262,144 B` (256 KiB)**
- **V8 JS heap reduction vs. Classic JS+SES** (Wave 1 CDP baseline): **-62% to -84%** post-GC (`0.79–0.96 MB` vs. `2.24–6.14 MB` across `crm`, `wodget-site`, `crm-board`, `interactive-map`)
- **1,000-row keyed `{#each}` scaling** (`actor-wasm-runtime --release`): reorder + 1,000 text updates in **0.03 s** (`0` recreated rows, `999` in-place moves)
- **Browser `Event->Patch` avg latency** (`wasm_actor_prototype` CDP on `actor_wasm_runtime_core.wasm`):
  - `crm`: `795 -> 455 µs` (**-42.8%**; `wasm_ready` `121.1 ms` vs. Classic `248.6 ms`)
  - `wodget-site`: `1,183 -> 767 µs` (**-35.2%**; `wasm_ready` `60.8 ms` vs. Classic `158.9 ms`)
  - `crm-board`: `1,700 -> 563 µs` (**-66.9%**)
  - `interactive-map`: `571 -> 486 µs` (**-14.9%**)
  - `ui-controls`: `267 -> 217 µs` (**-18.7%**)

### Shared WASM Runtime Footprint (`wasm32-wasip1 --release`)

| Module | Raw Size | Gzip Size | Initial Linear Memory | Imports |
|---|---:|---:|---:|---|
| `actor_wasm_runtime_core.wasm` | 395,490 B (386.22 KiB) | 145,480 B (142.07 KiB) | 192 KiB (3 pages, `-zstack-size=131072`) | 4 WASI preview1 shims only (0 DOM/fetch/window; `--no-default-features`) |
| `actor_wasm_runtime.wasm` (full) | 611,379 B (597.05 KiB) | 216,524 B (211.45 KiB) | 192 KiB (3 pages, `-zstack-size=131072`) | 4 WASI preview1 shims only (0 DOM/fetch/window; includes in-WASM `doc_engine`) |
| `fetch_broker_wasm.wasm` | 65,107 B (63.58 KiB) | 24,761 B (24.18 KiB) | 128 KiB (2 pages, `-zstack-size=65536`) | 4 WASI preview1 shims only (0 DOM/fetch/window) |
| `gateway_capability_wasm.wasm` | 72,102 B (70.41 KiB) | 28,654 B (27.98 KiB) | 128 KiB (2 pages, `-zstack-size=65536`) | 4 WASI preview1 shims only (0 DOM/fetch/window) |

### Parity Verification (`LAB-048`, C1 Test Evidence)

`tests/wasm_parity.rs` exercises deterministic 26/26 `HostAdapter` coverage,
bundled binary image/font asset emission and SHA-256 manifest digests,
`compile-wasm-embed` shared-document `print_page` rejection, and an ignored
real headless Chromium CDP suite covering `examples/plan-review`,
`examples/uix-presentation`, `examples/uix-document-editor` (in-WASM
`doc_engine` parse/editor/export), `visibility`, activation-gated
`clipboard_write` and `print_page`, `external_open`, `range` snapping, and
incremental NDJSON `Kind::Stream` delivery via `gateway_capability_wasm.wasm`.
