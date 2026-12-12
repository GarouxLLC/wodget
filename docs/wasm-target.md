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

1. **Actor Plane (`actor_wasm_runtime.wasm` + `app.wir`)**:
   - The compiler lowers checked Wodget programs (`crate::check::Checked`)
     directly into deterministic `WIR1` v3 binary IR (`app.wir`, no `ir.json`
     round-trip), including event activation metadata and stream EOF support.
   - `actor_wasm_runtime.wasm` (`wasm32-wasip1 --release`, `560,587 B` raw /
     `201,730 B` gzip, `#[forbid(unsafe_code)]` core) executes actor state,
     derived values, `$fn`, actions, resumable `await`, resource families,
     incremental streams, keyed VDOM diffing, and the pure-Rust in-WASM
     document engine (`crates/actor-wasm-runtime/src/doc_engine.rs` — Markdown
     and plain-text parsing, selection/block/inline/table editor sessions, and
     export) inside isolated WASM linear memory.
   - Imports only 4 no-op WASI preview1 shims (`environ_get`,
     `environ_sizes_get`, `fd_write`, `proc_exit`) — **zero** `fetch`, DOM,
     `window`, or `eval` imports.
2. **Verified Security Broker Plane (`fetch_broker_wasm.wasm`)**:
   - Compiles the unmodified Verus-verified `O(1)` incremental `Machine::step`
     from `crates/fetch-boundary-checked/` into a separate WASM instance.
   - Enforces declared/approved grants, one-shot invocation custody,
     lifetime/generation retirement, request shape/origin/method/field rules,
     and `broker_check_data` data-only return verification.
3. **Ultra-Thin DOM Shell (`dom-shell.mjs`)**:
   - Clean ES module exporting `mount(rootEl, hostEnv)` and
     `verifyWasmCapability(spec)` with **zero** `app.js`, **zero** `ses.js`, and
     **zero** `eval`/`Function`/`innerHTML`.
   - Implements **26/26 `HostAdapter` parity** with the Classic web target:
     binary `WFRM` DOM patching, controlled-input caret/IME preservation,
     synchronous `preventDefault()`/`stopPropagation()` policy flags,
     user-activation-gated `clipboard_write` and `print_page` (with
     `compile-wasm-embed` rejecting `print_page` under shared-document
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
| `app.wir` | Yes | Yes | Deterministic `WIR1` v3 binary IR |
| `app.css` | Yes | Yes | Compiled stylesheets (including drag/focus rules & `@font-face`) |
| `assets/*` | Optional (when declared) | Optional (when declared) | Bundled binary image and font assets, recorded with SHA-256 digests in `manifest.json` (`assets`) |
| `dom-shell.mjs` | Yes | Yes | Thin ES module DOM shell (`mount`, `verifyWasmCapability`, 26/26 host adapters, NDJSON streaming) |
| `manifest.json` | Yes | Yes | Schema v1 manifest: SHA-256 digests, bundled `assets`, `ses_required: false`, `fetch_profile` (`pn3.embed.wasm.confined.v1`), verified broker routes/plans (including `ndjson: true` stream routes), capability manifest, `op_to_binding`, `flow_contract` digest & status |
| `flow-contract.evidence.json` | Yes | Yes | Flow-contract canonical identity and `not_requested` / `checked` status |
| `index.html` | Yes | No | Minimal standalone host page with strict CSP and zero inline scripts |
| `actor_wasm_runtime.wasm`, `fetch_broker_wasm.wasm` | Optional (`--runtime-dir`) | Optional (`--runtime-dir`) | Prebuilt WASM runtime binaries copied into bundle & hashed in `manifest.json` |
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
    `crates/gateway-capability-wasm/` (`72,105 B` raw / `28,654 B` gzip on
    `wasm32-wasip1 --release`, zero external crate dependencies,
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
| **W-A1** | The browser WebAssembly engine isolates linear memory and enforces verified import tables (`WebAssembly.Module.imports` allowlist; zero ambient `fetch`/DOM/`window` imports) for `actor_wasm_runtime.wasm`, `fetch_broker_wasm.wasm`, and all `confined_wasm` capability modules. | Pre-instantiation digest & import-table checks (`verifyWasmCapability`) + Chromium negative tests; WASM engine is not proved. |
| **W-A2** | Compiler IR encoding (`WIR1` v3), `actor_wasm_runtime.wasm` (`#[forbid(unsafe_code)]` core, including `doc_engine.rs`), and broker policy/plan derivation faithfully implement the admitted program and policy without introducing ambient authority. | Deterministic compiler/runtime unit tests (`tests/wasm_parity.rs`, `LAB-048`) + `fetch-boundary-checked::effect_plan::check_plan`; IR lowering and actor VM remain unproved. |
| **W-A3** | `dom-shell.mjs` faithfully enforces digest/import checks, encodes wire requests for `fetch_broker_wasm.wasm`, gates snapshotted `fetch()` strictly behind `Observation::Dispatch`, enforces one-shot transport handles and `broker_check_data` on JS returns, and introduces no `eval`/`Function`/`innerHTML`. | Static/unit/Chromium CDP tests including tamper/import/replay/unauthorized negative controls; JS shell refinement remains unproved. |
| **W-A4** | The host authenticates the complete admitted bundle (`manifest.json` digests and independent approval), enforces strict CSP (`script-src 'self' 'wasm-unsafe-eval'`), supplies conforming transport/capabilities, and relies on browser/Rust/Verus/SMT platform soundness; backends retain server-side authorization. | Artifact digests and host contract tests; a malicious host or unverified platform is excluded. |

---

## 5. Verified Compiler & Browser Runtime Benchmarks

Independently measured against release `wodget.exe` and real headless Chromium
CDP across `crm`, `wodget-site` (`web-uix-1`), `crm-board`, and
`interactive-map` (Wave 1 verification, C1 test evidence):

### Compiler Speed & Peak Memory (`release` `wodget.exe`, 1 warmup + 5 measured runs, Win32 `K32GetProcessMemoryInfo`)

| App | `compile-web` Mean (Median) | `compile-wasm` Mean (Median) | Speedup | `compile-web` Peak RSS (Commit) | `compile-wasm` Peak RSS (Commit) | Peak RSS Delta |
|---|---:|---:|---:|---:|---:|---:|
| `crm` | 604.0 ms (593.3 ms) | **256.4 ms (250.8 ms)** | **2.36x faster** | 175.23 MB (211.20 MB) | **82.81 MB (76.72 MB)** | **-52.7%** |
| `wodget-site` (`web-uix-1`) | 719.5 ms (734.5 ms) | **276.4 ms (276.1 ms)** | **2.60x faster** | 192.06 MB (249.88 MB) | **59.20 MB (52.61 MB)** | **-69.2%** |
| `crm-board` | 83.7 ms (81.7 ms) | **46.6 ms (47.0 ms)** | **1.80x faster** | 20.08 MB (13.99 MB) | **12.34 MB (5.00 MB)** | **-38.5%** |
| `interactive-map` | 94.7 ms (89.0 ms) | **54.8 ms (53.5 ms)** | **1.73x faster** | 16.71 MB (11.30 MB) | **11.32 MB (4.62 MB)** | **-32.3%** |

### Browser Runtime Memory (Real Headless Chromium CDP `Performance.getMetrics` + WASM Linear Memory, fresh profile per app/mode after ready render)

| App | Mode | JS Heap Used (Pre-GC -> Post-GC) | JS Heap Total (Pre-GC -> Post-GC) | Actor WASM Mem | Broker WASM Mem | Total Live (Post-GC JS + WASM) |
|---|---|---:|---:|---:|---:|---:|
| `crm` | Classic JS+SES | 7.92 -> 6.14 MB | 14.46 -> 6.96 MB | 0 MB | 0 MB | 6.14 MB |
| `crm` | **WASM-Actor** | **1.11 -> 0.96 MB (-84.4%)** | **3.00 -> 1.50 MB** | 3.94 MB (4,128,768 B) | 1.06 MB (1,114,112 B) | **5.96 MB (-2.9%)** |
| `wodget-site` | Classic JS+SES | 5.65 -> 3.84 MB | 9.93 -> 4.18 MB | 0 MB | 0 MB | 3.84 MB |
| `wodget-site` | **WASM-Actor** | **0.81 -> 0.79 MB (-79.4%)** | **2.50 -> 1.50 MB** | 2.62 MB (2,752,512 B) | 1.06 MB (1,114,112 B) | 4.48 MB |
| `crm-board` | Classic JS+SES | 4.52 -> 2.61 MB | 9.25 -> 3.75 MB | 0 MB | 0 MB | 2.61 MB |
| `crm-board` | **WASM-Actor** | **1.35 -> 0.80 MB (-69.3%)** | **2.50 -> 1.50 MB** | 1.44 MB (1,507,328 B) | 1.06 MB (1,114,112 B) | 3.30 MB |
| `interactive-map` | Classic JS+SES | 3.72 -> 2.24 MB | 5.75 -> 2.75 MB | 0 MB | 0 MB | 2.24 MB |
| `interactive-map` | **WASM-Actor** | **0.86 -> 0.84 MB (-62.5%)** | **2.75 -> 1.75 MB** | 1.38 MB (1,441,792 B) | 1.06 MB (1,114,112 B) | 3.27 MB |

Across all four apps, WASM-Actor cuts V8 JS heap usage by **62–86%**. Each Rust
`wasm32-wasip1` module carries a ~1.06 MB default stack floor
(`fetch_broker_wasm.wasm` = 17 pages), so on small single-actor apps post-GC
combined JS+WASM memory is +0.6–1.0 MB above Classic post-GC (still well below
Classic pre-GC total heap), while on the larger 11-actor `crm` app WASM-Actor
uses less live memory than Classic JS+SES even after GC (`5.96 MB` vs.
`6.14 MB`).

### Shared WASM Runtime Footprint (`wasm32-wasip1 --release`)

| Module | Raw Size | Gzip Size | Imports |
|---|---:|---:|---|
| `actor_wasm_runtime.wasm` | 560,587 B (547.45 KB) | 201,730 B (197.00 KB) | 4 WASI preview1 shims only (0 DOM/fetch/window; includes in-WASM `doc_engine`) |
| `fetch_broker_wasm.wasm` | 65,078 B (63.55 KB) | 24,749 B (24.17 KB) | 4 WASI preview1 shims only (0 DOM/fetch/window) |
| `gateway_capability_wasm.wasm` | 72,105 B (70.42 KB) | 28,654 B (27.98 KB) | 4 WASI preview1 shims only (0 DOM/fetch/window) |

### Parity Verification (`LAB-048`, C1 Test Evidence)

`tests/wasm_parity.rs` exercises deterministic 26/26 `HostAdapter` coverage,
bundled binary image/font asset emission and SHA-256 manifest digests,
`compile-wasm-embed` shared-document `print_page` rejection, and an ignored
real headless Chromium CDP suite covering `examples/plan-review`,
`examples/uix-presentation`, `examples/uix-document-editor` (in-WASM
`doc_engine` parse/editor/export), `visibility`, activation-gated
`clipboard_write` and `print_page`, `external_open`, `range` snapping, and
incremental NDJSON `Kind::Stream` delivery via `gateway_capability_wasm.wasm`.
