# Prototype: Thin Synchronous JS DOM Shell + Verified WASM Security Broker

> **Scope & Claim Hygiene**: This document records an exploratory prototype on branch `proto/wasm-security-broker` and its measured test evidence. `crates/fetch-broker-wasm` compiles the unmodified Verus-verified `crates/fetch-boundary-checked` crate (`FM-01..03`) to WebAssembly, while runtime security in the browser remains conditional on the unproved `F-A1..F-A6` host/JS premises. Browser tests and telemetry are test evidence, not a JavaScript refinement proof, whole-compiler proof, or production acceptance claim.

## 1. Architectural Cut-Line

Wodget's browser runtime naturally separates into two distinct execution planes with opposite performance and assurance requirements:

```
┌─────────────────────────────────────────────────────────────────────────┐
│  1. Thin Synchronous JS DOM Shell  (examples/.../web/shell.js)          │
│     • Policy-free, zero WebAssembly imports, zero fetch() calls         │
│     • Controlled inputs (IME composition, caret preservation, undo)     │
│     • Synchronous preventDefault() (shortcuts, forms, keyboard nav)     │
│     • Native <dialog>.showModal(), popover="manual", focus restoration  │
│     • 60fps pointer capture / drag / reorder / getBoundingClientRect()  │
│     • Local DOM patching & derived UI state                             │
│                        │                                                │
│                        │ Explicit effect intent ONLY                    │
│                        ▼ (0 WASM calls during typing/UI interactions)   │
├─────────────────────────────────────────────────────────────────────────┤
│  2. Verified WASM Security Broker  (crates/fetch-broker-wasm -> .wasm)  │
│     • Runs unmodified Verus-verified `crates/fetch-boundary-checked`    │
│     • Synchronous main-thread calls via zero-dependency binary C-ABI    │
│     • Mediates effect plans (`check_plan`), invocation lifecycle        │
│       (`Enter`/`Call`/`Issue`/`Return`/`Cancel`/`Dispose`/              │
│       `ReplaceGeneration`), request shape (`dispatch::admit_dispatch`), │
│       and data-only return/argument admission (`authority::check_data`) │
│                        │                                                │
│                        │ Native fetch() ONLY on Observation::Dispatch   │
│                        ▼                                                │
│  3. Snapshotted Host Transport  (native globalThis.fetch)               │
└─────────────────────────────────────────────────────────────────────────┘
```

### Three Load-Bearing Invariants

Auditing all 12 reusable `libraries/ui/` components, all `examples/` apps, all 26 host adapters (`src/backends/web/host_adapters.rs`), and boundaries B01–B34 (`docs/actor-capability-boundary-inventory.md`) confirms this architecture supports every Wodget UI component pattern **if and only if** three invariants hold:

1. **Zero WASM calls on the UI hot path**: Typing, IME composition, caret preservation (`el.value === text` guard), synchronous `preventDefault()`, focus/modal/popover synchronization, 60fps pointer capture / drag / resize, and local DOM patching stay 100% synchronous in JS.
2. **Synchronous main-thread WASM mediation**: Invoking WASM synchronously on the main thread (rather than across an async Web Worker `postMessage` hop) preserves transient browser `navigator.userActivation.isActive` and single-turn event invariants when gating activation-sensitive effects (`clipboard_write`, `print_page`) and synchronous `beforeunload`/`history` checks.
3. **Opaque handle-indexed large payloads**: `doc_text` / document snapshots (`src/runtime/documents.rs`), `element_ref`s, and anchors stay handle-indexed in JS host memory so WASM brokers grants, lifetimes, and generations without copying large UTF-8↔UTF-16 document text on every keystroke.

---

## 2. Measured Prototype Numbers

All measurements were collected from real headless Chromium (`chrome.exe --headless=new`, CDP over loopback) loading the compiled `fetch_broker_wasm.wasm` via native `WebAssembly.instantiate` (zero Node/TypeScript/JS glue dependencies) against a local Rust loopback HTTP server (`tests/wasm_broker_prototype.rs`).

### 2.1 Binary Size (`crates/fetch-broker-wasm`, `--release`, `opt-level = "z"`, LTO, `panic = "abort"`, stripped)

| Target & Toolchain | Raw Size | Gzip Size | Imports | Exports |
|---|---:|---:|---:|---:|
| `wasm32-wasip1` (repo-pinned Rust `1.99.1`, matching `crates/wodget-wasm`) | **65,635 B** (64.1 KiB) | **24,845 B** (24.3 KiB) | 4 trivial WASI stubs | 13 |
| `wasm32-unknown-unknown` (`+stable --ignore-rust-version`) | **42,725 B** (41.7 KiB) | **15,973 B** (15.6 KiB) | 0 | 13 |

### 2.2 Latency & Zero-Chatter Telemetry (Real Chromium V8)

| Metric | Measured Value | Notes |
|---|---:|---|
| DOM / UI events handled (Phase A) | **34 events** | Mid-string typing, IME, `Escape`, tabs, listbox, reorder board, `<dialog>`, `popover="manual"` |
| Synchronous `preventDefault()` calls (Phase A) | **8 calls** | Keyboard nav, `Escape` clear/cancel, shortcut handling |
| Controlled input DOM writes during typing | **0 writes** | Native caret preserved mid-string (`"staxyztus"`, caret `6:6`); 1 write only on explicit `Escape` reset |
| **WASM broker calls during typing / UI updates** | **0 calls** | Asserted live via `isInUiTurn()` guard and post-phase counter |
| WASM broker calls on effect boundary (Phase B) | **37 calls** | Across 3 authorized flows + 11 adversarial attacks |
| `broker_check_plan` amortized latency (`n = 500`) | **6.60 µs / call** | Static effect-plan admission (3 effects) |
| Full 5-step verified lifecycle (`n = 500`) | **44.40 µs / lifecycle** | `broker_init` + `Enter` + `Call` + `Issue->Dispatch` + `Return` (**8.88 µs / step avg**) |
| Single-sample `broker_step` latency (37 samples) | **0.0–200.0 µs** (median 0.0 µs) | Below Chrome's 100 µs non-COI `performance.now()` coarsening quantum |
| Loopback HTTP `fetch()` latency (`n = 4`) | **3,900 µs median** (1,600–11,600 µs) | Verified WASM mediation is **~0.23%** of a local loopback `fetch()` |
| Authorized HTTP requests hitting loopback server | **4 / 4** | Query, mutation, fresh retry, one-shot setup |
| Unauthorized HTTP requests hitting loopback server | **0 / 11** | Server-side ground-truth assertion |

### 2.3 Effect Boundary & Adversarial Security Matrix

Every case below executed against the real `fetch_broker_wasm.wasm` binary in headless Chromium:

| Scenario | Triggered Command(s) | WASM Observation | Native `fetch()`? | Server Hit? |
|---|---|---|---:|---:|
| Authorized query (GET) | `Call` → `Issue` → `Return(Data)` | `Dispatch` → `Returned` | Yes | Yes (HTTP 200) |
| Authorized mutation (POST + body) | `Call` → `Issue` → `Return(Data)` | `Dispatch` → `Returned` | Yes | Yes (HTTP 200) |
| Authorized retry (fresh invocation) | `Call` → `Issue` → `Return(Data)` | `Dispatch` → `Returned` | Yes | Yes (HTTP 200) |
| Forged invocation (`inv = 999`) | `Issue` (non-existent invocation) | `Denied` | No | **0** |
| Wrong grant / actor mismatch | `Call` (`actor = 2` grant from `actor = 1`) | `Denied` | No | **0** |
| Post-cancel reuse | `Call` → `Cancel` → `Issue` | `Denied` | No | **0** |
| One-shot replay | `Call` → `Issue` (ok) → 2nd `Issue` | `Denied` | No (2nd shot) | **0** (2nd shot) |
| Post-dispose | `Call` → `Dispose` → `Issue` | `Denied` | No | **0** |
| Generation replacement | `Call` (gen 0) → `ReplaceGeneration` → `Issue` | `Denied` | No | **0** |
| GET with body | `Issue` (`method = GET`, `has_body = true`) | `Denied` | No | **0** |
| Disallowed path traversal | `Issue` (`path = "../admin"`) | `Denied` | No | **0** |
| Disallowed header / CRLF injection | `Issue` (`header = "evil\r\nx-injected: 1"`) | `Denied` | No | **0** |
| Ambient fetch acquisition | `Ambient` | `Denied` | No | **0** |
| Callable handle in Return payload | `Return([Data, Callable(Transport)])` + `check_data` | `Denied` (`0`) | No | **0** |

---

## 3. Mapping to `src/runtime/provider.rs` & `src/runtime/provider_transport.rs`

Today, Wodget's provider-neutral runtime enforces grant checks, invocation lifecycle, one-shot transport custody, and request validation in emitted JavaScript (`src/runtime/provider.rs` and `src/runtime/provider_transport.rs`), paired with offline correspondence tests against `crates/fetch-boundary-checked`. Replacing the JS policy/state-machine logic with `fetch-broker-wasm` maps cleanly along existing seams:

| Production Runtime Site | Current JS Logic | Target Split with WASM Broker |
|---|---|---|
| `provider.rs` — `pnAdmit()` (lines 34–115) | Snapshots `globalThis.fetch`; validates digests, plans, credentials, session snapshot. | **JS shell**: snapshots `globalThis.fetch`, computes SHA-256 (`crypto.subtle.digest`), validates JS object shapes (`pnObject`).<br>**WASM broker**: `broker_init(instance, generation, policy, plans)` + `broker_check_plan(effects)` installs canonical policy/plans inside WASM linear memory. |
| `provider.rs` — `pnDispose()` & `pnActivateSession()` (lines 136–179) | Flips `pnRetired = true`, cancels active `pnInvocations`, clears actors on session change. | **JS shell**: aborts `AbortController`, clears timers/DOM/storage.<br>**WASM broker**: `broker_step(Host, Dispose)` or `broker_step(Host, ReplaceGeneration)` permanently retires old invocations/generations inside the verified state machine. |
| `provider.rs` — `operation()` & `request()` (lines 188–300) | Checks `uses`, invocation budgets, opens invocation, calls `instance.invoke`, checks completion tag and `codec.decode` on return. | **JS shell**: creates per-invocation `AbortSignal`, runs `pnCodec` wire decode.<br>**WASM broker**: `broker_step(Actor, Call)` opens invocation + returns opaque handle slot; `broker_step(Adapter, Return/Deliver)` enforces `data_only` and retires invocation; `broker_step(Host, Cancel)` retires on abort. |
| `provider_transport.rs` — `pnTransport()` `request()` & `perform()` (lines 25–88) | Enforces `attempted` one-shot flag, `live()`/`disposed`, path/query/header rules, GET-without-body, request byte limit, then calls `transportFetch(url, options)`. | **WASM broker**: `broker_step(Adapter, Issue { handle, invocation, request })` executes verified `admit_dispatch` (one-shot `!call.issued`, `alive`, `live`, generation match, grant recheck, canonical field/method/body/byte-budget checks).<br>**JS shell**: constructs `URL`/`Headers` only after `Observation::Dispatch`, injects host `credentials` headers (channel 3), invokes snapshotted `transportFetch`, reads bounded stream chunks, seals SHA-256 receipt. |
| `src/backends/web/controls.rs` | `controlStates` WeakMap, `c.draft`/`c.echoes`, `compositionstart`/`compositionend`, `el.value === text` guard. | **100% unchanged in thin JS DOM shell** — zero WASM calls during typing, IME, validation, or local rendering. |

---

## 4. Example Component & App Compatibility Matrix

Derived from a read-only audit of all 12 `libraries/ui/` components, `examples/components/`, `site/app/`, all `examples/` apps (`crm`, `crm-app`, `crm-board`, `plan-review`, `p6-workspace`, `uix-document-editor`, `uix-document-reader`, `document-interaction`, `uix-native`, `map`, `chat`, `ui-*`, `uix-presentation`, `uix-references`), all 26 host adapters (`src/backends/web/host_adapters.rs`), and B01–B34 (`docs/actor-capability-boundary-inventory.md`):

| # | Component Family & Wodget Examples | 100% Sync Thin JS DOM Shell (0 WASM calls) & Why | Crosses Verified WASM Broker (Now & Future) | Boundary Mitigations |
|---|---|---|---|---|
| 1 | **Controlled Inputs, Forms, Validation, IME & Caret**<br>`FormField`, `CommentComposer`, `uix-native`, `crm`, `p6-workspace` (`controls.rs`) | `compositionstart`/`compositionend` + `e.isComposing`; `c.draft`/`c.echoes` + `el.value === text` caret guard; UTF-8 byte vs UTF-16 `maxLength` check; `<form>` `submit` `preventDefault`; ARIA validity sync. | **Now**: Form submission triggering capability `query`/`mutation` (`fetch`).<br>**Future**: Cross-actor shared store writes (B06) & invalidation relays (B07). | Never round-trip controlled keystrokes through WASM; only validated submission args cross the boundary. |
| 2 | **Select, Listbox, Combobox, Radio, Checkbox, Range & SelectionToolbar**<br>`Listbox`, `Combobox`, `SelectionToolbar`, `ui-listbox`, `ui-combobox` | Sync `keydown` `preventDefault` (`Arrow`/`Home`/`End`/`Space`/`Escape`/`Ctrl+A`); `pointerdown` `preventDefault` (preserves text selection); typeahead; `aria-activedescendant`; `<select>` key map & range snapping. | **Now**: Async option search queries (`Combobox`) & mutation actions.<br>**Future**: Actor-scoped query cache/invalidation (B07). | `preventDefault` executes synchronously in DOM listener; WASM gates only resulting fetches. |
| 3 | **Modal `<dialog>` & Anchored `popover`**<br>`AnchoredPopover`, `crm`, `p6-workspace`, `plan-review`, `document-interaction` (`dialogs.rs`, `anchors.rs`) | Native `<dialog>.showModal()`/`.close()`, `cancel` `preventDefault`, backdrop hit-test (`getBoundingClientRect()`); `popover="manual"` `showPopover()`/`hidePopover()`, `Escape` close, live `scroll`/`resize` repositioning. | **Now**: None for open/close/position.<br>**Future**: Top-layer coordination limits & cross-actor modal-suppression policy (B17). | Top-layer sync stays post-commit in JS (`dialogSyncing`/`nativeFocusDepth`). Anchor geometry never enters WASM. |
| 4 | **Tabs, MenuButton & Disclosure**<br>`Tabs`, `MenuButton`, `Disclosure`, `ui-tabs`, `ui-menu`, `ui-controls` (`focus_runtime.rs`) | Roving `tabindex`, `inert`/`hidden` panels, `on:focuswithin`, `focus-fallback`, sync Arrow/Home/End/Escape `preventDefault`, `<details>` toggle. | **Now**: None (pure local state).<br>**Future**: Cross-actor focus/navigation handoff if a tab triggers a route or fetch. | All 12 `libraries/ui/` components own zero capabilities; 100% JS-shell local. |
| 5 | **Drag-and-Drop, Pointer Capture, SplitPane & Keyboard Reorder**<br>`crm-board`, `SplitPane`, `drag` (`src/backends/web/drag/`) | `setPointerCapture`, `pointermove` hit-testing (`getBoundingClientRect()`), `requestAnimationFrame` ghost/resize preview, `Alt+Arrow` / `Space` keyboard reorder with `preventDefault`. | **Now**: Commit-on-drop `mutation` fetch (e.g., persisting board column/order).<br>**Future**: Safe drag-clone asset admission (B14). | Zero WASM calls during 60fps pointermove/drag; broker runs only once on drop commit. |
| 6 | **Document Editor & Document Reader (`doc_text`, anchors)**<br>`uix-document-editor`, `uix-document-reader`, `document-interaction` (`document_editor*.rs`, `document_reader*.rs`) | `contenteditable` / native selection, cursor/anchor geometry, local text buffer edits, outline scroll sync, markdown/block DOM rendering. | **Now**: Save/load document capability fetches.<br>**Future**: Document retention ledger & cross-actor handle admission (B21/B23). | Keep large `doc_text` buffers handle-indexed in JS host memory; pass opaque handle IDs/metadata to WASM (never copy full text per keystroke). |
| 7 | **Shortcuts, Focus, Scroll & Visibility**<br>`focus-on-mount`, `focus-fallback`, `scroll_to`, `visibility`, `shortcut` (`focus_*.rs`, `observations.rs`) | Focus restoration, `IntersectionObserver` / `scrollIntoView`, global `keydown` shortcut matching + sync `preventDefault`. | **Now**: None for local focus/scroll.<br>**Future**: Shortcut-triggered capability/navigation effects (B15/B16/B20). | Keep focus/scroll observations in JS; broker mediates only capability/external sinks triggered by shortcuts. |
| 8 | **User-Activation Effects (`clipboard_write`, `print_page`)**<br>`uix-presentation`, `plan-review` (`activation.rs`, `services.rs`) | Synchronous check of `navigator.userActivation.isActive` inside the user gesture turn before calling browser API. | **Future**: Synchronous main-thread WASM grant/policy check before `navigator.clipboard.writeText()` or `window.print()` (B24). | Requires **synchronous main-thread WASM** (no async Worker hop that would expire transient user activation). |
| 9 | **Canvas & Host Views (`canvas_points`)**<br>`map` (`host_adapters.rs`) | 2D canvas draw loops, hit-testing, pan/zoom pointer events. | **Now**: None for local rendering.<br>**Future**: Bounded host-view grant/lifecycle (B19) & any tile/data fetch via WASM fetch broker. | Keep all pixel/draw loops in JS; typed point selections stay actor-local unless invoking a capability. |
| 10 | **Navigation, History & Guards (`history_*`, `navigation_guard`, `external_open`)**<br>`crm`, `p6-workspace`, `uix-document-editor` (`navigation_runtime.rs`) | `popstate` cursor sync, synchronous `beforeunload` (`e.preventDefault(); e.returnValue = ''`), virtual `pnHistory` in embeds. | **Future**: Route publication (`history_push`/`replace`), route allowlist/canonicalization, `external_open` HTTPS allowlist, cross-actor dirty-guard coordination (B25/B26). | `beforeunload` reads a cached JS dirty flag synchronously; WASM validates `history_push`/`external_open` synchronously before navigation. |
| 11 | **Preferences, Session & Scoped Lifetimes (`preference_*`, `session_*`, `behavior-scope`)**<br>`crm`, `p6-workspace` (`services.rs`, `view_services.rs`) | Local `behavior-scope` state/DOM teardown on unmount. | **Now**: Session change calls `Dispose`/`ReplaceGeneration` on WASM broker.<br>**Future**: `preference_read`/`write` namespace/scope/quota/relay mediation (B08) & `session_info`/`session_end` (B09/B10). | Application-scoped preferences are a cross-actor relay; `behavior-scope` teardown must also cancel/dispose in-flight WASM invocations. |
| 12 | **Timers, Countdowns & Relative Clock (`timer_once`, `timer_countdown`, `relative_clock`)**<br>`Notices`, `ui-notices`, `crm`, `p6-workspace` (`timers.rs`, `countdown.rs`) | `setTimeout`/`setInterval`, hover/focus pause on `Notices`, `Date.now()` UI ticks. | **Now**: None for pure UI countdowns.<br>**Future**: Timer admission/token bounds & post-retirement suppression (B27/B29). | Timer cleanup stays in JS; broker rejects any late timer-triggered fetch after `ReplaceGeneration`/`Dispose`. |
| 13 | **Motion, CSS Animations & Typed Styles**<br>`uix-presentation`, `intent-playground`, `site/app`, `SplitPane` (`styles/animations.rs`) | Compiler-admitted CSS `@keyframes`/`transition`, CSS custom properties (`--ui-pane-width`), `prefers-reduced-motion`. | **None at runtime** (statically checked at compile time; B13/B28). | Zero WASM involvement; media query reads stay in JS. |
| 14 | **Bundled Assets & Images (`image`, `font`)**<br>`uix-presentation`, `plan-review`, `document-interaction` (`assets.rs`) | `<img src>` assignment, `decode()` callbacks, inline data-URLs, static font preloads. | **Future**: `asset_request` grant & descriptor admission (B14), including cloned drag previews. | Broker can admit asset IDs synchronously before JS assigns `img.src`. |

---

## 5. Remaining Trust Premises, Risks & Next Steps

1. **Unproved Runtime/Host Premises (`F-A1..F-A6`)**: Compiling `fetch-boundary-checked` to WebAssembly eliminates hand-maintained JS duplication of the policy/state-machine logic, but `FM-JS` remains conditional on:
   - `F-A1`/`F-A2`: Accurate injective interning and serialization from JS requests/plans into canonical wire atoms (and URL/Header encoding fidelity in JS after `Dispatch`).
   - `F-A3`: Physical caller identity supplied by the trusted JS runtime scheduler (never actor-controlled objects) and snapshotted `globalThis.fetch` custody (preventing ambient `fetch` acquisition via globals or prototypes).
   - `F-A4..F-A6`: Soundness of the WASM engine, `crates/fetch-broker-wasm` wire codec (`src/wire.rs`, `src/lib.rs`), and server-side authorization.
2. **Trace Replay Scaling (`O(N^2)` per session)**: To apply `mediation::execute`'s exact `FM-03` theorem without modifying `crates/fetch-boundary-checked`, `fetch-broker-wasm`'s `broker_step` currently appends each frame and replays the session trace via `execute()`. For long-lived sessions with thousands of effect calls, `fetch-boundary-checked` should expose a verified incremental transition entry point (or bounded epoch/session rotation) so per-step cost stays `O(1)` while retaining the identical Verus trace invariant.
3. **WASM Target & CSP**: Under repo-pinned Rust `1.99.1` (`wasm32-wasip1`), the binary is 65.6 KiB raw / 24.8 KiB gzip and requires 4 trivial WASI stubs. Installing the `wasm32-unknown-unknown` target on the pinned toolchain cuts size by ~35% (42.7 KiB raw / 16.0 KiB gzip) with 0 imports. Production CSP requires `'wasm-unsafe-eval'` in `script-src` (note: `'wasm-unsafe-eval'` permits WebAssembly compilation only, *not* JS `eval()` or `new Function()`).
4. **Next Integration Steps**:
   - Wire `fetch_broker_wasm.wasm` behind an opt-in prototype feature in `src/backends/web/embed.rs` / `src/runtime/provider.rs` (updating `docs/contracts.md`, `docs/systems.json`, and `verification/actor-fetch/runtime-sources.json` only when promoted from prototype).
   - Extend the verified broker ABI beyond fetch to cover B06/B07 (shared store & invalidation relays), B08 (application-scoped preferences), B24 (`userActivation`-gated clipboard/print), and B25/B26 (route publication & `external_open`).

---

## 6. Running the Prototype & Tests

```powershell
# 1. Build the verified WASM security broker (repo-pinned Rust 1.99.1)
cargo build --locked --release --target wasm32-wasip1 --manifest-path crates/fetch-broker-wasm/Cargo.toml

# 2. Run deterministic Rust unit & oracle checks (no browser/network required)
cargo test --locked --test wasm_broker_prototype

# 3. Run the real headless Chromium CDP + loopback HTTP verification suite
#    (asserts 0 WASM calls during 34 UI events + 0 unauthorized HTTP server hits across 11 attacks)
cargo test --locked --test wasm_broker_prototype -- --ignored --nocapture

# 4. Launch the interactive local demo server in your browser
cargo run --locked --example wasm_broker_prototype -- 8088
```
