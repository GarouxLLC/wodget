# Wodget WebAssembly Compilation Target

## Selecting the isolated runtime

CLI WASM builds, editor compilation and MCP preview use 6C (WHST v1) for
isolated actors. Web/SES remains available. Shared VM (`--no-per-actor-isolation`)
and actor-free bundles use the immediate broker. For an isolated rollback use
`--immediate-shell` and a complete immediate runtime pair on a fresh mount.
Rust callers can set `WasmEmitOptions { staged_isolation: true, ..Default::default() }`.
The Rust default retains compatibility with immediate embedders. An explicit
runtime catalog chooses its own ABI. Never mix the two broker builds.

For a local isolated build, run the following from the repository root.

```powershell
cargo build --locked --release --target wasm32-wasip1 --manifest-path crates/actor-wasm-runtime/Cargo.toml --target-dir target/runtime-6c
cargo build --locked --release --target wasm32-wasip1 --manifest-path crates/fetch-broker-wasm/Cargo.toml --features candidate-host --target-dir target/runtime-6c
$env:WODGET_WASM_RUNTIME_DIR = (Resolve-Path target/runtime-6c/wasm32-wasip1/release).Path
cargo run --locked -- --runtime-dir=$env:WODGET_WASM_RUNTIME_DIR compile-wasm examples/crm/app.wodget examples/crm/policy.json target/crm-6c
```

For immediate execution build the same two crates into a different directory,
omitting `--features candidate-host`. Pass the matching directory to the CLI.
The compiler validates the local exports and packages the exact bytes and
digests. Without a runtime directory, supply the catalog's exact binaries
when hosting. Build paths can change local binary digests. A digest mismatch
must abort mounting. MCP browser preview reads `WODGET_WASM_RUNTIME_DIR`.

The owner selected 6C to reduce JavaScript review scope with known performance
regressions. See the [comparison record](pre-stage-6c-benchmarks.md).
Safari, Firefox and Opera qualification, performance recovery and formal
work on sensitive decisions remain open. This selection carries no new proof
or production acceptance.

> **Scope & Claim Hygiene**: This document describes Wodget's first-class
> WebAssembly compilation target (`compile-wasm`, `compile-wasm-embed`,
> `--target=wasm`) and its `pn3.embed.wasm.confined.v1` classification profile.
> Scoped Verus formal verification (`56` obligations, `0` errors, `13/13`
> negative controls rejected) applies strictly to `crates/fetch-boundary-checked/`
> (`FM-01..03` for the fetch reference machine, with `effect_plan::check_plan`
> production-executed in the compiler and `Machine::step` compiled unmodified
> into `fetch_broker_wasm.wasm`). `crates/actor-wasm-runtime/`,
> `crates/gateway-capability-wasm/`, the Rust compiler emitter
> (`src/backends/wasm/`), and `dom-shell.mjs` are C1 test evidence only —
> **not** formally proved. Capability artifact loading is preloaded and
> authenticated during `mount()` before actor startup (`confined_wasm` requires
> a pinned 64-hex `source_digest`). No whole-compiler, IR-lowering,
> JavaScript-refinement, noninterference, or production-security claim follows
> from this target. Runtime claims remain conditional on the explicit, unproved
> **`W-A1..W-A5`** premises below (and **`F-A1..F-A6`** for classic SES
> bundles). External services always retain server-side authorization.

---

## 1. Architecture Overview

The WebAssembly target replaces compiled actor JavaScript (`app.js`) and Secure
ECMAScript (`ses.js`) with isolated WebAssembly linear-memory planes plus a
broker-gated ES module DOM shell (`dom-shell.mjs`):

1. **Actor Plane (single unified `actor_wasm_runtime.wasm` + per-actor `actor-{i}.wir` / `app.wir`)**:
   - The compiler lowers checked Wodget programs (`crate::check::Checked`)
     directly into deterministic `WIR1` v7 (bounded) / v8 (complete) / v9 (conversions) binary IR (single encoder
     in `src/backends/wasm/ir_encode.rs`, no `ir.json` round-trip) with a
     deduplicated `StringTable` (`u32` string indices), checked per-operation
     output and stream-item `TypeSpec` schemas, per-parameter `StyleParam` `[min, max]` bounds (backwards-compatible with
     v1..v6), event activation metadata, and stream EOF support.
   - **Isolation boundary & per-actor WASM linear memory**: Default Option B
     (`actor_isolation: "per_actor"`) instantiates one isolated
     `actor_wasm_runtime.wasm` linear-memory VM per actor, loading only that
     actor's own sliced `actor-{i}.wir` module (zero peer actor code, state, or
     capability tables), while explicit legacy `actor_isolation: "shared"` mode
     runs all actors in one VM with per-actor state/scope tables. The
     WebAssembly linear-memory isolation boundary separates
     **Actor VM(s) <-> Unified Broker WASM (`fetch_broker_wasm.wasm`) <->
     Confined Capability WASM** (each confined capability invocation
     instantiates a fresh linear-memory WASM instance), with **per-actor broker
     grants** (`actor_id = actor_idx + 1`, separating declared `uses` from
     operator-approved grants) and cross-actor store/invalidation relays
     mediated by the broker's verified `CheckedRelayRouter`.
   - `crates/actor-wasm-runtime/` (`wasm32-wasip1 --release`,
     `#[forbid(unsafe_code)]` core, `-zstack-size=131072` -> `192 KiB` / 3-page
     initial linear memory) builds as **one unified `actor_wasm_runtime.wasm`**
     (`682,969 B`, sharing `crates/wodget-dom-vocab/` ABI v1 with
     `fetch-broker-wasm`). Built-in `doc_engine` and opaque `Type::Document*`
     handles have been removed: pure Markdown/text parse, export, and command
     normalization run in standalone `local_only` Tier 1 `ConfinedWasm`
     capability `crates/doc-capabilities/markdown/` (`doc_markdown_v1.wasm`,
     `100,263 B`), while interactive rich editing runs in the Tier 2
     policy-bound opaque `OP_SYNC_HOST` `document_editor` host `view` adapter
     over ordinary typed records (explicitly distinct from `trusted_host` JS
     capabilities, which remain `ineligible` (`trusted_provider`) under
     `pn3.embed.wasm.confined.v1`).
   - Executes actor state, per-scope state/generations (cancelling scope-owned
     effects and blocking late responses when a scope unmounts while preserving
     `lifetime actor` work), derived values (with cross-commit memoization),
     `$fn`, actions, resumable `await`, resource families, incremental streams,
     checked JSON/schema validation (including exact 64-bit raw JSON integer
     tokens without `f64` rounding, isolated `actor_deliver_tagged_response`
     raw Wire v2 receipt decoding with duplicate-key and trailing-token
     rejection, pre-parse effect removal, and dispatched mutation
     `Outcome::Unknown` settlement on corrupt/wrong-schema success bodies),
     and keyed VDOM diffing (`Arc<Program>` zero-clone view rendering,
     `O(log n)` `IndexedMap`/`IndexedSet` keyed-`{#each}`/listener indexing,
     and `Arc`-shared `Value::List`/`Value::Record`/`locals` snapshots) inside
     isolated WASM linear memory.
   - Imports only 4 no-op WASI preview1 shims (`environ_get`,
     `environ_sizes_get`, `fd_write`, `proc_exit`) — **zero** `fetch`, DOM,
     `window`, or `eval` imports.
2. **Unified Security Broker Plane (`fetch_broker_wasm.wasm`)**:
   - Compiles the unmodified Verus-verified `fetch-boundary-checked` (`FM-01..05`)
     and `actor-broker-checked` (`FM-06..08`, `AI-02..06`) cores together with
     the C1 stateful `WFRM` patch broker (`dom_broker.rs`), SSR `adopt`
     verifier, `HydrationGate` (`hydration.rs`), Rust transport request/budget/header/stream-start
     lowering (`transport.rs`), and shared
     `crates/wodget-dom-vocab/` closed DOM/SVG/URL vocabulary into a separate
     WASM instance (`312,317 B` `wasm32-wasip1` / `292,050 B`
     `wasm32-unknown-unknown`, `-zstack-size=65536` -> `128 KiB` / 2-page
     initial linear memory). See
     [`docs/pre-stage-6-benchmarks.md`](pre-stage-6-benchmarks.md) and
     [`docs/pre-stage-6b-benchmarks.md`](pre-stage-6b-benchmarks.md) for
     comparative Chromium benchmarks.
   - Enforces independent declared vs. operator-approved per-actor grants
     (`actor_id = actor_idx + 1`), one-shot invocation custody,
     lifetime/generation retirement, distinct approved origin IDs
     (`ORIGIN_SAME = 1`, third-party `origin_id >= 2`, `ORIGIN_NONE = 0`
     fail-closed sentinel), zero-transport local-only grants
     (`unissuable_local_plan`), request shape/origin/method/field rules
     (including 2-field query-name + value binding on `CHANNEL_QUERY` and
     2-field lowercase header-name + value binding on `CHANNEL_HEADER`), exact
     operator `request_bytes` budgets, unlimited live broker sessions (bounded
     by `u32::MAX` `step_count`), `broker_check_data` data-only return
     verification, `broker_evaluate_neutral_response` (`FM-06`, with zero JS
     fallback in `dom-shell.mjs`), value-oblivious
     `broker_validate_credentials` (`FM-07`), `broker_admit_capability_pin`
     (`FM-08`), `broker_admit_host_op` (`AI-02`), `broker_validate_slot_table`
     (`AI-03`), stateful `CheckedRelayRouter` (`AI-05`/`AI-06`), per-frame
     `broker_validate_frame` (rejecting disallowed tags, `on*`/unsafe URL/
     `style`/reserved `data-wodget*` attrs, cross-actor mutations, and writes
     into opaque `OP_SYNC_HOST` subtrees before any DOM mutation),
     `broker_adopt_subtree` (validating SSR slot subtrees before ownership
     binding), and `HydrationGate` + `broker_admit_replay_entry` (blocking
     listeners/host-views/focus/dialog/popover/effects until every actor adopts
     and `confirmReplay === true`, and mediating every SSR replay row).
3. **Modular, Broker-Gated DOM Shell (`dom-shell.mjs`)**:
   - The [shell audit guide](../src/backends/wasm/dom_shell/ASSETS.md)
     maps JS, HTML and CSS inputs to their Rust selectors. The compiler
     embeds the sources with `include_str!`. Streaming page templates live
     under `crates/wodget-ssr/src/shell/`. `DomShellFeatures::from_checked`
     selects per-app fragments and lazy adapters through
     `dom_shell::emit_for` and `dom_shell::emit_adapter_modules`.
     `legacy.rs` assembles explicit `--no-per-actor-isolation` bundles.
     The [staged protocol](pre-stage-6c-dom-shell-spec.md)
     requires its own pinned broker, with replay routed through WHST.
   - The default shell fails
     closed whenever `fetch_broker_wasm.wasm` or any required broker export
     (including `broker_transport_abi_version`, `broker_lower_transport_request`,
     `broker_check_request_budget`, `broker_measure_response_headers`, and
     `broker_match_stream_start`) or ABI version (`dom_vocab_abi_version`,
     `wfrm_abi_version`, `transport_abi_version`) is missing or
     mismatched. Default per-actor `dom-shell.mjs` rejects
     `actor_isolation: "shared"` and `"not_applicable"` fail-closed with
     `ACTOR_ISOLATION_MISMATCH`. Rich host-view and drag adapters add 0 bytes
     to `dom-shell.mjs` and are loaded lazily from SHA-256-verified
     `adapters/*.mjs` modules recorded in `manifest.runtime.adapters` only when
     declared in `manifest.dom_shell_features` and mounted behind opaque
     `OP_SYNC_HOST` containers.
   - Clean ES module exporting `mount(rootEl, hostEnv)` and
     `verifyWasmCapability(spec)` (which takes a private `rawBytes.slice()`
     snapshot before async SHA-256 and `WebAssembly.compile` to eliminate
     TOCTOU buffer mutation) with **zero** `app.js`, **zero** `ses.js`, and
     **zero** `eval`/`Function`/`innerHTML`.
   - Preloads and authenticates all URL-backed and in-memory WASM capabilities
     (`preloadWasmCapabilities()`) during `mount()` **before** `actor_mount`
     runs (zero actor-triggered module fetches; unpreloaded URL-backed
     invocations fail closed with `CAP_NOT_PRELOADED`), preserves explicitly
     empty `broker_declared`/`broker_approved`/`actor_grants` arrays without
     falling back to `routes[].grant`, issues synchronous idempotent broker
     `Cancel` (`cancelBrokerEffect`) on `ef.k === 2` and `unmount()`, calls
     broker `Dispose` (`Owner::Host`, `CMD_DISPOSE = 7`) on `unmount()`, and
     guards every post-`await` `Issue`/`Deliver`/`Return` with `isEffectLive`.
   - Builds one canonical `{ wireReq, url, init }` request object per mediated
     call (deriving HTTP method strictly from broker-checked numeric method
     codes, resolving and validating one absolute `parsed.href` against the
     route's approved origin while rejecting scheme-relative `//` URLs,
     binding both `CHANNEL_QUERY` — deriving Wire query `required` from actual
     checked Wire input field types (`!matches!(field_ty, Type::Option(_))`),
     using `-`/`=` optional presence tags only for `option<T>` fields and
     `required: true` for non-optional Wire and neutral query keys — and
     `CHANNEL_HEADER` as 2-field name+value pairs, setting `redirect: 'error'`
     on every fetch path, enforcing transport-accurate request/response budgets
     before `fetch` (`checkRequestByteBudget`: neutral charges serialized
     absolute URL + headers + body with the 65,536-byte URL ceiling and
     supports revision-2 buffered uncapped `request_bytes: 0` /
     `response_bytes: 0` with broker `Plan.request_bytes = u32::MAX`, while
     Wire charges relative `pathname + search` + body against
     `route.request_bytes` with the 8,192-byte URL ceiling and adds only
     deterministic optional-query/fixed-header broker-field overhead to
     `Plan.request_bytes`), `deadline_ms` abort timers, neutral response header
     count (`max_response_headers` / 1024, skipping `set-cookie`) and
     header+body `response_bytes` accounting (`measureResponseHeaders`,
     subtracting header bytes from remaining body bytes across buffered and
     streaming neutral reads while keeping Wire `response_bytes` body-only),
     split `stream_limits` (`staging_bytes` -> `STREAM_STAGING_EXCEEDED`,
     splitting native chunks `<= staging_bytes` into `<= max_chunk_bytes`
     slices counted against `max_chunks` -> `STREAM_CHUNKS_EXCEEDED`, optional
     `max_items` -> `STREAM_ITEMS_EXCEEDED`, and `max_bytes`, enforced on both
     2xx and non-2xx neutral stream responses via `readBoundedStreamBytes`
     before receipt evaluation), and browser EOF verification
     (`readerDone === true`, rejecting early capability `eof` with unread
     trailing bytes before accepting any full-body `body_sha256` receipt), and
     lowering full Wire path/query/body/receipt plans, lowered neutral response
     evaluators that require an explicit typed failure completion before
     settling any `not_applied` refusal (running `cap_on_response` first on
     WASM buffered and non-2xx stream responses — failing closed immediately
     when a stream capability omits `cap_on_response` rather than synthesizing
     `httpRefusalCode`, rejecting malformed/codeless `rc = 3` payloads via
     `decodeStrictCapFailure` with no `'unavailable'` fallback, and requiring
     an explicit non-null matching `err.code` on trusted-host JS exceptions so
     codeless exceptions retain `Outcome::Unknown` on dispatched mutations)
     and verify stream EOF `body_sha256`/`end` rules, and bodyless `GET`
     requests), enforces manifest trust-kind dispatch
     (`confined_wasm` fails closed without direct-fetch or JS fallback when
     missing or wrong-kind; `confined_adapter` is rejected both at compile
     time and fail-closed at runtime without invoking `create(ctx)`) plus
     authoritative manifest `source_digest` and `allowed_imports` pins over
     injected WASM specs, scopes document links, `external_open` DOM
     validation (`actor_host_ops`), and preferences (`actor_names` +
     `max_bytes`) strictly per actor, delivers Wire v2 raw JSON receipts via
     `actor_deliver_tagged_response` without JS re-parsing, settles dispatched
     mutation failures, unmatched neutral evaluator responses, deadline
     aborts, and corrupt/wrong-schema/duplicate-key success bodies without
     explicit refusal evidence as `Outcome::Unknown` (`unknown_completion`),
     checks non-zero
     `actor_deliver_response`/`actor_deliver_tagged_response`/`actor_deliver_error`
     return codes, attaches `.catch()` guards to every async effect dispatch,
     and resolves relative bundle/runtime/capability URLs against `assetBase`.
   - Supports the current `HostAdapter::ALL` registry. The parity suite
     covers binary `WFRM` DOM patching, controlled-input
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
# Standalone WASM bundle (app.wir, app.css, dom-shell.mjs, index.html, manifest.json, flow-contract.evidence.json; add --enable-ssr for stream-swap.mjs + hydration)
wodget [--root DIR] [--target-profile=web-legacy|web-uix-1] [--enable-ssr] [--runtime-dir=DIR] [--flow-contract=FILE] [--application-base=/apps/name/] compile-wasm SOURCE POLICY OUT

# Equivalent flag form
wodget --target=wasm [--embed] [--enable-ssr] [--runtime-dir=DIR] [--flow-contract=FILE] compile SOURCE POLICY OUT

# Provider-neutral WASM admission (Transport::Neutral + ConfinedWasm approval + verified CheckedPlan)
wodget --target=wasm [--embed] [--enable-ssr] [--runtime-dir=DIR] [--provider-plan=FILE]... providers-compile SOURCE POLICY PACKAGE APPROVAL OUT

# Equivalent flag form with provider package/approval/plans (note: --flow-contract fails closed on --target=wasm providers-compile)
wodget --target=wasm [--embed] [--enable-ssr] [--runtime-dir=DIR] [--provider-package=FILE --provider-approval=FILE] [--provider-plan=FILE]... compile SOURCE POLICY OUT

# Embeddable module bundle (omits index.html; ready for host mount(rootEl, hostEnv))
wodget [--root DIR] [--target-profile=web-legacy|web-uix-1] [--enable-ssr] [--runtime-dir=DIR] [--flow-contract=FILE] compile-wasm-embed SOURCE POLICY OUT

# Local static server for standalone WASM bundles (strict allowlist + CSP)
wodget serve OUT [PORT]
```

Use `--value-profile=complete` on a WASM compile command to preserve large application values. The default CLI profile is `bounded`. Library callers can set `WasmEmitOptions.value_profile`; omission inherits the admitted application build profile where available. A provider package or an uncapped HTTP transport alone cannot select the actor's value profile.

The compiler records `value_profile` in the manifest. Bounded programs use WIR1 v7 encoding (carrying per-parameter `StyleParam` `[min, max]` bounds). Complete programs use WIR1 v8 with a profile byte before the string table and require an updated core or document-enabled actor runtime. The shell checks that the manifest and WIR agree before mounting. WIR1 v1..v5 and v7 programs select bounded VM behavior; v6 and v8 select complete behavior.

Complete mode removes the generic JSON byte, node, record-width and list-length limits for application values. Typed schema, exact scalar validation, duplicate-key rejection, the 64-level JSON nesting limit, authored collection limits, interpreter execution budgets, and broker transport limits still apply. Practical size is limited by available memory and the Wasm32 ABI. A rejected mutation result after dispatch retains unknown completion.


### Emitted Files

| Artifact | Standalone (`compile-wasm`) | Embed (`compile-wasm-embed`) | Purpose |
|---|---:|---:|---|
| `app.wir` | Yes | Yes | Deterministic `WIR1` v7/v8 binary IR (`StringTable` deduplication, checked output/stream-item `TypeSpec` schemas, per-parameter `StyleParam` `[min, max]` bounds) |
| `app.css` | Yes | Yes | Compiled stylesheets (including drag/focus rules & `@font-face`) |
| `assets/*` | Optional (when declared) | Optional (when declared) | Bundled binary image and font assets, recorded with SHA-256 digests in `manifest.json` (`assets`) |
| `dom-shell.mjs` | Yes | Yes | Slimmed per-actor ES module DOM shell (`mount`, `verifyWasmCapability`, optional SSR hydration when `--enable-ssr` sets `has_hydration`, broker-delegated transport/budget/header/stream-start lowering, `assetBase` resolution; explicit `--no-per-actor-isolation` uses isolated `legacy.rs` path) |
| `adapters/*.mjs` | Optional (when declared) | Optional (when declared) | Standalone lazy-loaded rich host-view & drag ES modules (`documents.mjs`, `canvas.mjs`, `canvas-board.mjs`, `force-graph.mjs`, `tile-map.mjs`, `drag.mjs`), SHA-256-pinned in `manifest.runtime.adapters` & `manifest.artifacts` and executed strictly via browser-enforced Subresource Integrity (`<script type="module" integrity="sha256-..." crossorigin="anonymous">`) under strict CSP (`script-src 'self'`) with explicit failure propagation and deterministic retry on subsequent updates, adding 0 bytes to `dom-shell.mjs` |
| `stream-swap.mjs` | Optional (`--enable-ssr`) | Optional (`--enable-ssr`) | Standalone ~1 KB CSP-safe streaming swapper ES module (`flushPendingSwaps`, `stopStreamSwap`, zero inline scripts / `eval` / `innerHTML`; SHA-256 recorded in `manifest.artifacts` and `manifest.runtime.stream_swap`) |
| `manifest.json` | Yes | Yes | Schema v1 manifest: SHA-256 digests, `value_profile`, `wir_version` (7 bounded, 8 complete, 9 conversions), `dom_vocab_abi_version` (`1`), `wfrm_abi_version` (`1`), `transport_abi_version` (`1`), `actor_isolation` (`"per_actor"` default or `"shared"`), `runtime_profile`, `dom_shell_features`, bundled `assets`, `ses_required: false`, checked `fetch_profile` (`pn3.embed.wasm.confined.v1` verified against `verification/actor-fetch/runtime-sources.json`), `origins`, `actor_names`, `actor_host_ops`, `broker_declared` / `broker_approved` / `actor_grants`, verified broker routes/plans, `relays`, authoritative capability pins (`trust`, `source_digest`, `binding_digest`, `allowed_imports`), `op_to_binding`, `flow_contract` digest & status |
| `flow-contract.evidence.json` | Yes | Yes | Flow-contract canonical identity and `not_requested` / `checked` status |
| `index.html` | Yes | No | Minimal standalone host page with strict CSP and zero inline scripts |
| `actor_wasm_runtime.wasm`, `fetch_broker_wasm.wasm` | Optional (`--runtime-dir`) | Optional (`--runtime-dir`) | Prebuilt unified WASM runtime binaries copied into bundle & hashed in `manifest.json` |
| `app.js`, `ses.js` | **Never (0 B)** | **Never (0 B)** | Completely eliminated |

### Standalone Content Security Policy (CSP) & `wodget serve`

`index.html` ships a strict meta CSP with zero inline scripts and zero JS
`unsafe-eval`:

```http
default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; connect-src 'self' [<approved-origins>...]; img-src 'self'; font-src 'none'|'self'; base-uri 'none'; form-action 'none'; object-src 'none'
```

`'wasm-unsafe-eval'` permits WebAssembly compilation without enabling JavaScript
`eval()` or `new Function()`. `wodget serve` (`src/server.rs`, tested in
`tests/wasm_serve.rs`) detects standalone WASM bundles (`manifest.json` +
`app.wir` + `dom-shell.mjs`), serves strictly allowlisted bundle artifacts,
root `.wasm` runtimes/capabilities (`application/wasm`), and manifest-declared
assets/licenses (rejecting unlisted files and traversal attempts), validates
every `manifest.origins` entry before startup (rejecting malformed or injected
CSP origins), and emits the matching HTTP `Content-Security-Policy`
(`script-src 'self' 'wasm-unsafe-eval'` and `connect-src 'self' [<approved-origins>...]`)
with byte-for-byte parity with `index.html`'s `<meta>` CSP and without
`'unsafe-eval'`.

### Security & Correctness Hardening Summary (C1 Test Evidence)

All boundary hardenings (Pass 1 + Pass 2 + Pass 3 + Pass 4 + Pass 5 + Pass 6 + Pass 7 + Pass 8) are verified by
deterministic unit tests and live headless Chromium CDP assertions
(`tests/wasm_target.rs`, `tests/wasm_serve.rs`, `tests/wasm_parity.rs`):

1. **Canonical request construction, distinct approved origins, type-derived Wire query `required`, 2-field query/header binding, and `redirect: 'error'`**: `manifest.origins` assigns distinct `origin_id >= 2` IDs to approved third-party origins (`ORIGIN_SAME = 1`, `ORIGIN_NONE = 0` fail-closed sentinel), and `dom-shell.mjs` resolves and validates one canonical absolute `parsed.href` per mediated call (rejecting scheme-relative `//` URLs, control chars/backslashes, and origin mismatches), derives HTTP methods strictly from broker-checked numeric method codes (never unchecked `method_name`), derives Wire `QueryParamSpec.required` from actual checked Wire input record field types (`!matches!(field_ty, Some(Type::Option(_)))`), binds every query parameter as two consecutive `CHANNEL_QUERY` fields (name + value) with printable-ASCII `-`/`=` presence tags for `option<T>` Wire query params (`b"-"` absent/omitted vs. `b"="` + UTF-8 present, including `?k=`) while enforcing `required: true` on non-optional Wire and neutral query keys (rejecting missing/`null` before broker `Issue` and preserving present empty `""` as `?q=`), binds every header as two consecutive `CHANNEL_HEADER` fields (lowercase name + value), and sets `redirect: 'error'` on every `fetch()` call so redirects cannot bypass brokered origin/path checks.
2. **Per-actor broker grants, explicit empty grant preservation & zero-transport local-only plans**: Broker grants retain exact per-actor identity (`actor_id = actor_idx + 1`), separating actor-declared `uses` (`broker_declared`) from operator-approved policy grants (`broker_approved`) and rejecting cross-actor grant misuse. `WasmManifest` always serializes `broker_declared`, `broker_approved`, and `actor_grants` (never skipping empty arrays), and `dom-shell.mjs` preserves explicitly empty grant arrays at `mount()` (`hasExplicitGrants`) without falling back to `routes[].grant`. Local-only neutral exports without transport ports receive `unissuable_local_plan` (`local_only: true`, `ORIGIN_NONE = 0`, `METHOD_NONE = 255`, `CREDENTIALS_NONE = 255`), so they can never issue network requests.
3. **Full Wire plan lowering, admitted `credential_headers` + post-broker injection, fixed-endpoint `RouteGroupKey`, strict explicit-typed neutral evaluator (buffered, non-2xx stream, query `verdict: "indeterminate"` & trusted-host JS), `deadline_ms`, transport-accurate request/response budgets (Wire relative/body-only & neutral rev-2 `0` uncapped), split stream staging/chunking (2xx + non-2xx + trusted-host JS), separated streaming HTTP transport bounds vs. actor delivery semantics, pre-dispatch stream ABI enforcement & browser EOF verification**: `manifest.rs` and `dom-shell.mjs` lower Wire `{param}` path templates (with path-segment traversal/control-char rejection and dynamic segment/query `max_bytes` bounded by `request_bytes.min(8192)` rather than a 256-byte cap; neutral dynamic path segments are capped at `provider_path_value_bytes()` = `4096` via `request_bytes.min(4096)` or `4096` when rev-2 uncapped, while the 65,536-byte whole-URL ceiling remains enforced in `checkRequestByteBudget`), query parameter mappings, body field projection (e.g. `PATCH` `changes` with `nonempty` checks), Wire v2 response receipts, and bodyless `GET` requests (no `{}` body or `Content-Type` header). Approved neutral plans with valid `credential_headers` are admitted into `RouteRule.credential_headers` (normalized lowercase names + `max_bytes` only; zero credential values in `manifest.json`; excluded from broker `Plan.fields`), and neutral route grouping uses `RouteGroupKey` including `plan_digest` so multiple independently authorized operations sharing one fixed endpoint (such as `POST /api/invoke`) retain separate rules, credentials, budgets, and evaluators. In `dom-shell.mjs`, `resolveAndInjectCredentialHeaders` (shared across `runWasmCapability`, `runJsCapability`, and `runDirectBrokerFetch`) supports static `hostEnv.credentials[plan_digest]` and/or sync/async `hostEnv.getCredentials(req)` (frozen `{ planDigest, operation, binding, exportId, origin, destination, headers, signal }`), rejects actor/provider overrides before credential acquisition and broker `Issue`, verifies approved `origin`/`destination` match the resolved URL origin, rejects missing, undeclared, duplicate/case-conflicting, fixed-header-conflicting, non-printable-ASCII (`0x20..=0x7e`), or oversized values, charges injected credential header bytes against bounded `route.request_bytes` while preserving Complete-profile `request_bytes == 0`, re-checks `isEffectLive` after `await`, and injects strictly onto cloned outbound `fetch` headers *after* broker `Issue` (never into broker frames, provider-visible objects, actor state, replay, DOM, or error strings). `manifest.rs` derives `RouteRule.kind` strictly from the actor operation kind (`KIND_STREAM -> "stream"`, `KIND_MUTATION -> "mutation"`, else `"query"`, supporting `POST`-based read-only queries on fixed endpoints), keeping `route.stream_limits` / `route.ndjson` purely for transport framing. Approved neutral plans also lower `neutral_responses` (enforcing unique status + header + optional `body_sha256` match, `verdict: applied | not_applied | indeterminate`, and explicit typed completion verification: on read-only queries (`!isMutation`), `verdict: "indeterminate"` delivers validated UTF-8/JSON typed `ok` variants — including declared non-2xx variants such as `Status404` / `DefaultResponse` — and exact `rule.completion.code` on `failed`, while `verdict: "applied"` + `failed` still fails with `protocol`; on mutations (`isMutation`), `verdict: "indeterminate"` and non-`not_applied` failures strictly retain `Outcome::Unknown`, and `not_applied` refusals require an explicit typed failure completion — running `cap_on_response` first on WASM buffered and non-2xx stream responses, failing closed immediately when a stream capability omits `cap_on_response` rather than synthesizing `httpRefusalCode`, rejecting malformed/codeless `rc = 3` payloads via `decodeStrictCapFailure` with zero `'unavailable'` fallback, requiring an explicit non-null matching `err.code` on trusted-host JS exceptions so codeless throws retain `Outcome::Unknown` on dispatched mutations, and verifying stream EOF `body_sha256` / `end` rules over complete stream bytes ONLY after browser `readerDone === true` so early capability `eof` (`rc = 2`) with unread trailing bytes is rejected), `max_response_headers` (1024), `deadline_ms` abort timers (`withRouteDeadline`), and split `stream_limits` (native chunks `> staging_bytes` fail closed with `STREAM_STAGING_EXCEEDED`, while chunks `<= staging_bytes` and `> max_chunk_bytes` are split into `<= max_chunk_bytes` slices each counted against `max_chunks` -> `STREAM_CHUNKS_EXCEEDED`, optional contract decoded `max_items` -> `STREAM_ITEMS_EXCEEDED`, and `max_bytes`, enforced across 2xx WASM stream loops, non-2xx neutral stream responses, non-stream actor ops over streaming HTTP transports, and trusted-host JS `mediatedFetch` stream routes via `readBoundedStreamBytes` before `cap_on_response` and `evaluateNeutralResponse`, settling dispatched mutations as `Outcome::Unknown` and queries/streams as `budget`). In `runWasmCapability` (and `runDirectBrokerFetch`), `isActorStream` (`ef.opKind === 2`) is strictly separated from `usesStreamTransport` (`isActorStream || route.ndjson || route.stream_limits || capSpec.stream`): actor `stream` operations enforce `typeof capEx.cap_on_chunk === 'function'` before `cap_start`, `brokerIssue`, and `baseFetch` and deliver incrementally via `brokerDeliver` + `deliverJson` + EOF `'end'` verification; `query` and `mutation` operations over a streaming HTTP transport require `cap_on_response` or `cap_on_chunk` before dispatch, NEVER call `brokerDeliver` or `deliverJson` mid-stream, read the full bounded response through `readBoundedStreamBytes` until browser EOF, decode a single result after EOF, and validate against `evaluateNeutralResponse(..., 'ok' | 'failed', ...)` before `brokerReturn` + `deliverJson`. Request/response byte accounting matches each transport's contract: neutral routes charge serialized absolute URL + headers + body against `request_bytes` (with `NEUTRAL_MAX_TRANSPORT_URL_BYTES = 65536` and revision-2 buffered `request_bytes: 0` / `response_bytes: 0` uncapped via broker `Plan.request_bytes = u32::MAX`) and enforce `max_response_headers` + header+body `response_bytes` via `measureResponseHeaders`; Wire routes charge relative `pathname + search` + body against `route.request_bytes` (`WIRE_MAX_ROUTE_URL_BYTES = 8192`, adding only deterministic absent-optional-query and fixed-header broker-field overhead to `Plan.request_bytes`) and enforce body-only `response_bytes` without subtracting response headers.
4. **Dispatched mutation `Outcome::Unknown` semantics**: Once a mutation has been dispatched via `fetch()`, network errors, deadline aborts, 5xx responses, unmatched Wire statuses, unmatched or `indeterminate` neutral evaluator rules (including unmatched 4xx headers or capability completions violating an approved `not_applied` rule), post-dispatch `WASM_BROKER_DENIED` replay/second-fetch errors in trusted-host JS capabilities (checked after `(isMutation && dispatched && !refused)`), and malformed, wrong-schema, or duplicate-key 200 success responses without explicit refusal evidence settle as `Outcome::Unknown` (`unknown_completion`) in both `dom-shell.mjs` and `actor-wasm-runtime`, while explicit HTTP refusals (or matched neutral `not_applied` / Wire `not_applied` receipts with verified refusal completion) settle as `Outcome::Failed` / refused variants.
5. **Verified `CheckedPlan::digest()` admission, `--provider-plan` CLI, mount-time WASM capability preloading, manifest trust-kind dispatch, `confined_adapter` rejection, authoritative pins & TOCTOU-safe snapshot**: `compile_wasm_neutral` and `wodget --target=wasm providers-compile` (with repeatable `--provider-plan=FILE`) require verified `CheckedPlan` inputs matching each transport port's `plan_digest` (failing closed if missing or mismatched; `--flow-contract` also fails closed on `--target=wasm providers-compile` instead of being ignored) and reject `Trust::ConfinedAdapter` at compile time (`WASM_UNSUPPORTED_TRUST`). At runtime `dom-shell.mjs` preloads, digest-verifies, import-checks, and compiles all URL-backed and in-memory `kind === 'wasm'` capabilities during `mount()` (`preloadWasmCapabilities()`) **before** `actor_mount` executes (zero actor-triggered module fetches; unpreloaded URL-backed capabilities fail closed with `CAP_NOT_PRELOADED`), enforces manifest trust-kind dispatch (`confined_wasm` fails closed without direct-fetch or JS fallback when missing or wrong-kind; `confined_adapter` fails closed without invoking `create(ctx)`), enforces authoritative `source_digest` (mandatory for `confined_wasm`) and `allowed_imports` pins so JS injection specs cannot override or widen pins, and `verifyWasmCapability` copies caller-owned `spec.bytes` into an isolated private `rawBytes.slice()` snapshot before async SHA-256 and `WebAssembly.compile` to prevent TOCTOU buffer mutation.
6. **`WIR1` v5 checked output schemas, isolated Wire v2 `actor_deliver_tagged_response`, exact 64-bit integers & non-stranding settlement**: `ir_encode.rs` encodes per-operation output and stream-item `TypeSpec` schemas; `actor-wasm-runtime` validates raw JSON tokens directly for `Scalar::Integer` (preserving exact 64-bit integers beyond `2^53` such as `9007199254740993` verbatim without IEEE-754 `f64` rounding and rejecting floats/out-of-range tokens and duplicate object keys), decodes Wire v2 receipts via isolated `actor_deliver_tagged_response` (`deliverTaggedJson`, zero JS `JSON.parse`/`JSON.stringify` or string concatenation), removes pending effects before JSON parsing/validation, settles parse or schema failures cleanly without stranding, and `dom-shell.mjs` checks non-zero `actor_deliver_response`/`actor_deliver_tagged_response`/`actor_deliver_error` return codes.
7. **Scope-generation unmount cancellation, actor-scoped host ops, document/external links & actor-scoped preferences**: `actor-wasm-runtime` tracks monotonic per-scope generations (`scope_generations`), emitting `EffectIntent::Cancel` for scope-owned effects and ignoring late responses when a scope unmounts or remounts while preserving `lifetime actor` continuations. `manifest.json` records `actor_names` and `actor_host_ops`; `dom-shell.mjs` enforces `actorAllowedHostOps(ef.actor)` in `runEffect` before `runHostOp` (failing closed with `'denied'` on unauthorized host ops), uses fail-closed `nodeActorIdx` with end-of-frame `syncHostView`/`syncExternalLink` flushing after `InsertChild` attachment so document reader/editor links (`buildLinkPolicy(actorIdx)`, `resolveDocumentLink(target, actorIdx)`) and DOM `external_open` links (`syncExternalLink`) validate strictly against the owning actor's approved ops (unapproved `href`s are never installed in the DOM), uses fatal UTF-8 decoding (`new TextDecoder('utf-8', { fatal: true })`) across capability, Wire, and neutral response paths (failing closed with `'protocol'` or `'unknown_completion'` on dispatched mutations), and isolates `preference_read`/`preference_write` storage keys per actor (`['actor', actorName]` vs. `['application']`) while enforcing `max_bytes` before `sessionStorage.setItem` and on read.
8. **Broker `Cancel`/`Dispose` lifecycle, post-`await` `isEffectLive` guards, unlimited live sessions & unhandled-rejection guards**: `fetch-broker-wasm` removes the fixed 4,096-frame session cap (supporting live sessions up to `u32::MAX` `step_count` in constant per-step time). In `dom-shell.mjs`, `liveBrokerCalls` tracks active broker calls per effect ID so `cancelBrokerEffect` issues synchronous idempotent broker `Cancel` on `ef.k === 2` and during `unmount()`, `unmount()` cancels all active broker calls and sends broker `Dispose` (`Owner::Host`, `CMD_DISPOSE = 7`, marking `brokerDisposed = true`), post-`await` `isEffectLive` guards prevent cancelled or post-unmount continuations from calling `Issue`/`Deliver`/`Return`, and `applyFrame` attaches `.catch()` handlers to every async `runEffect` dispatch.
9. **`wodget serve` standalone WASM allowlist & third-party HTTP CSP parity**: `src/server.rs` serves standalone WASM bundles under a strict path allowlist and validated HTTP `Content-Security-Policy` (`script-src 'self' 'wasm-unsafe-eval'` plus validated `manifest.origins` in `connect-src`, preserving Classic bundle serving and path-traversal protections).
10. **Scoped fail-closed `fetch_profile` source-pin verification, single-mount guard & split `applicationBase` vs. `assetBase` resolution**: `build_manifest_checked` classifies `manifest.fetch_profile` through `fetch_profile::build_wasm_report` / `classify_wasm_checked` against the scoped fail-closed `verification/actor-fetch/runtime-sources.json` inventory covering `crates/{flow-kernel-checked,fetch-boundary-checked,actor-wasm-runtime,fetch-broker-wasm,gateway-capability-wasm,wodget-ssr}/{src/**,Cargo.toml,Cargo.lock}`, `src/runtime/**`, `src/providers/{mod,host,wire}.rs`, `src/providers/neutral/**`, `src/boundary/**`, `src/backends/wasm/**`, core `src/backends/web/{mod,embed,javascript,bootstrap,dom,patch,host,host_adapters,services,html,navigation,navigation_runtime,static_execution}.rs`, `src/limits.rs`, `src/language/{check,authority}.rs`, `src/server.rs`, `src/main.rs`, `src/flow_contract/{verified_bridge,kernel}.rs`, root manifests/toolchain, and pinned `vendor/ses-2.3.0.umd.min.js` + `vendor/SES-LICENSE` (reporting `incomplete` with `source_inventory` whenever any scoped compiler, SSR, or WASM runtime crate pin is missing or stale). `dom-shell.mjs` enforces a per-`rootEl` `WeakSet` single-mount guard (`WODGET_ALREADY_MOUNTED`) and separates validated `applicationBase` (`hostEnv.applicationBase` -> `data-app-base` -> `config.base_path` -> `'/'`, used exclusively for `history.rs` route parsing/formatting and navigation) from validated `assetBase` (`hostEnv.assetBase` -> `data-wodget-asset-base` -> manifest URL directory -> `applicationBase`, validated against control chars, `..`, non-http(s) schemes, and `hostEnv.allowedAssetOrigins` + manifest origins) so `./app.wir`, `./actor_wasm_runtime*.wasm`, `./fetch_broker_wasm.wasm`, bundled assets, and relative injected capability `.wasm` URLs resolve from immutable deployment asset bases independently of stable navigation bases.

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
- **Runtime Preloading, Verification & State-Machine ABI v1 (`gateway-capability-wasm`)**:
  - During `mount()`, `preloadWasmCapabilities()` fetches, digest-verifies,
    import-checks, and compiles every `kind: "wasm"` capability in
    `hostEnv.capabilities` **before** `actor_mount` runs (recording verification
    failures as typed rejections without throwing out of `mount()`). Actor
    invocations never fetch URL-backed `.wasm` artifacts (`CAP_NOT_PRELOADED`
    fails closed if a URL-backed capability was not preloaded before actor
    startup).
  - Before instantiation, `verifyWasmCapability(spec)` copies caller-owned
    `spec.bytes` into an isolated private `rawBytes.slice()` snapshot (so
    concurrent mutation during async hashing cannot cause TOCTOU divergence),
    computes SHA-256 over the snapshot (rejecting mismatches with
    `CAP_DIGEST_MISMATCH`), and inspects `WebAssembly.Module.imports(mod)`
    against `allowedImports` (rejecting any undeclared/forbidden import such as
    `env.fetch` with `CAP_FORBIDDEN_IMPORT`).
  - Each invocation instantiates a **fresh** linear-memory WASM instance and
    drives the 10-export C-ABI v1 state machine (`cap_abi_version`,
    `cap_input_ptr`, `cap_output_ptr`, `cap_output_len`, `cap_init_plan`,
    `cap_start` -> `STATUS_NEED_TRANSPORT = 1` -> `O(1)`
    `fetch_broker_wasm.wasm` `broker_step(Issue)` -> host `fetch()` ->
    optional `cap_set_response_headers` -> `cap_on_response` / `cap_on_chunk` ->
    `broker_step(Return)` -> `cap_dispose`), with `cap_set_response_headers`
    `ERR_LIMIT_EXCEEDED` (16,384 staged headers in Complete profile vs. 1,024
    bounded) and `cap_input_ptr` input-overflow failures surfacing `'budget'`
    (or `'unknown_completion'` on dispatched mutations) in parity with
    capability budgets.
  - Reference declarative REST/JSON capability runtime:
    `crates/gateway-capability-wasm/` (`#[forbid(unsafe_code)]` core modules,
    zero external
    crate dependencies, 4 WASI preview1 shims only, 0 DOM/fetch imports;
    emits numeric method codes only, binds `origin_id >= 2` for approved
    third-party origins and `query_pairs` with default-required query
    parameters for 2-field `CHANNEL_QUERY` validation, and rejects
    forbidden/duplicate headers). In addition to v1 plans (`version: 1`),
    `GatewayPlan` supports **declarative plan schema v2** (`schema_version: 2`,
    `complete_profile: bool`, 100% backwards-compatible with v1):
    - Fixed-endpoint `request_envelope` (`RequestEnvelopePlan`: `literal`,
      `inner_method`, `inner_path` with `{param}`/`:param` substitution and
      traversal/control-char checks, ordered `query_pairs`, ordered
      `header_pairs` rejecting forbidden host-custody headers, `inner_body`
      modes `none` / `null` / `arg` / `field` / `json_string_of_arg` /
      `json_string_of_field`, and `arg_field`).
    - Configurable `response_envelope` (`ResponseEnvelopePlan`: optional
      discriminator `kind_field`/`expected_kind`, `payload_path`, logical
      status extraction from outer status, `status_path`, or mutually exclusive
      case-insensitive `status_header` via
      `GatewayEngine::on_response_with_headers_from_input` and the
      backwards-compatible WASM C-ABI helper `cap_set_response_headers(len)`
      invoked by `dom-shell.mjs` right before `cap_on_response` — excluding
      `set-cookie` and clearing after consumption/start/dispose — for full
      compiled `.wasm` / in-process Rust SSR parity, `body_path`,
      `body_is_json_string`, `allow_empty_body`).
    - Typed `status_variants` (`StatusVariantRule`: `status`, `variant`,
      optional `unwrap_path`, `project_fields`, `unit`) and `default_variant`
      emitting `STATUS_COMPLETE_OK` tagged union JSON
      (`{"tag":"<Variant>","value":...}` or `{"tag":"<Variant>"}`) for declared
      or default logical statuses, while mapping undeclared statuses without
      `default_variant` to `FailureCode`.
    - Exact numeric JSON lexeme preservation (`json.rs`, including 64-bit
      integers beyond `2^53`, unsigned values above `i64::MAX`, high-precision
      decimals, `-0`, and scientific notation) and Complete-profile unbounded
      `max_response_bytes == 0` / `max_body_bytes == 0` up to
      `MAX_COMPLETE_PAYLOAD_BYTES` (32 MiB; `GatewayEngine::set_max_input_bytes`
      auto-elevates to 32 MiB for Complete-profile unbounded v2 plans unless
      explicitly overridden, while v1 `max_response_bytes == 0` remains
      rejected).

### B. Injected JS Capabilities (`Trust::TrustedHost`, `kind: "js"`)

- Receives deeply frozen data-only arguments (`deepFreeze`) and a one-shot
  `ctx.transport.fetch` mediated through `fetch_broker_wasm.wasm`.
- Return values are walked and verified via `broker_check_data` to reject
  functions, symbols, accessors, and non-plain objects before reaching the WASM
  actor.
- **Honest trust classification**: Injected JS capabilities execute as
  host-trusted JavaScript (not confined by SES).

---

## 4. `pn3.embed.wasm.confined.v1` Classification & `W-A1..W-A5` Premises

`src/providers/neutral/fetch_profile.rs` (`classify_wasm_trusts`,
`classify_wasm_checked`, `build_wasm_report`, and `WasmManifest.fetch_profile`)
classifies every WASM bundle deterministically:

| Bundle Configuration | Profile Scope | Status | Reasons |
|---|---|---|---|
| Exclusively `confined_wasm` bindings (or 0 external PN providers), fetch-free host adapters, no legacy transports, valid source pins | `pn3.embed.wasm.confined.v1` | `applicable_conditional` | `[]` |
| Mixed `confined_wasm` + `trusted_host` (injected JS capabilities) | `pn3.embed.wasm.confined.v1` | `ineligible` | `["trusted_provider"]` |
| Any `confined_adapter` (SES JS adapter) in a WASM bundle | `pn3.embed.wasm.confined.v1` | `ineligible` | `["incompatible_trust"]` |
| Legacy `wire`/`json`/`ndjson` standalone transport or unmapped host adapter | `pn3.embed.wasm.confined.v1` | `ineligible` | `["legacy_transport"]` / `["unmapped_host"]` |
| Stale/missing scoped compiler, SSR, or WASM runtime crate source inventory (`runtime-sources.json`) | `pn3.embed.wasm.confined.v1` | `incomplete` | `["source_inventory"]` |

Conversely, supplying `confined_wasm` to an SES `pn2.embed.ses.confined.fetch.v1`
report fails closed as `ineligible` with `incompatible_trust`.

### Explicit Unproved Runtime/Host Premises (`W-A1..W-A5`)

An `applicable_conditional` classification under `pn3.embed.wasm.confined.v1`
is conditional on five explicit, unproved runtime/host premises (analogous to
`F-A1..F-A6` for SES):

| Premise | Statement | Evidence / Limitation |
|---|---|---|
| **W-A1** | The browser WebAssembly engine isolates linear memory and enforces verified import tables (`WebAssembly.Module.imports` allowlist; zero ambient `fetch`/DOM/`window` imports) for each per-actor `actor_wasm_runtime.wasm` instance, `fetch_broker_wasm.wasm`, and all `confined_wasm` capability modules. | Pre-instantiation digest & import-table checks (`verifyWasmCapability` + `broker_admit_capability_pin` `FM-08`) + Chromium negative tests; WASM engine is not proved. |
| **W-A2** | Compiler IR encoding (`WIR1` v7/v8/v9 per-actor sliced `actor-{i}.wir` / `app.wir`), the single unified `actor_wasm_runtime.wasm` (`#[forbid(unsafe_code)]` core, zero built-in `doc_engine`, per-actor linear-memory isolation by default), shared `wodget-dom-vocab` ABI v1, and per-actor broker policy/plan/relay derivation faithfully implement the admitted program and policy without introducing ambient authority. | Deterministic compiler/runtime/SSR unit tests (`tests/wasm_target.rs`, `tests/wasm_parity.rs`, `LAB-048`, `LAB-050`) + `fetch-boundary-checked::effect_plan::check_plan`; IR lowering and actor VM remain unproved. |
| **W-A3** | `dom-shell.mjs` acts as a mechanical browser adapter that fails closed without `fetch_broker_wasm.wasm` and validates `dom_vocab_abi_version`, `wfrm_abi_version`, and `transport_abi_version` agreement at startup; initializes `broker_validate_slot_table` (`AI-03`) and `broker_init_dom_slots`; validates every `WFRM` patch frame through stateful `broker_validate_frame` before any DOM mutation (preserving opaque `OP_SYNC_HOST` subtrees distinct from `trusted_host` JS capabilities, loading lazy rich host-view/drag modules via browser-enforced SRI under strict CSP, and calling `broker_reset_actor_dom` on reset/fallback/unmount); verifies every SSR swap/slot subtree through `broker_adopt_subtree` before ownership binding (`HydrationMismatchError` fail-closed, Trusted Types compatible); enforces the broker-driven `HydrationGate` (`Hydrating -> AwaitingConfirm -> Live | Failed`) blocking listeners, `SyncHost`, focus/dialog/popover, `syncImgSrc`, and effects until all actors adopt and `confirmReplay === true` (including across `await resetActorSlot`); routes all SSR replay entries through `broker_admit_replay_entry`; delegates neutral response evaluation (`broker_evaluate_neutral_response`, zero JS fallback), value-oblivious credential policy/injection checks (`broker_validate_credentials` `FM-07`, injecting strictly post-`Issue`), capability pin admission (`broker_admit_capability_pin` `FM-08`), and host-op checks (`broker_admit_host_op` `AI-02`) to `fetch_broker_wasm.wasm`; enforces single-mount guards, pre-mount TOCTOU-safe capability preloading, canonical request construction, one-shot `Observation::Dispatch`-gated `fetch()`, broker `Cancel`/`Dispose`, and zero `eval`/`Function`/`innerHTML`. | Static/unit/Chromium CDP tests including forged `WFRM`, tampered SSR/swap/decoy slots, opaque `OP_SYNC_HOST` writes, SRI TOCTOU & transient-retry adapter tests, pre-`confirmReplay` activation leaks, unauthorized SSR replay rows, missing-broker fail-closed, and transport/credential/capability negative controls; JS shell refinement remains unproved. |
| **W-A4** | The host authenticates the complete admitted bundle (`manifest.json` digests and independent approval), enforces strict CSP (`script-src 'self' 'wasm-unsafe-eval'`), supplies conforming transport/capabilities, and relies on browser/Rust/Verus/SMT platform soundness; backends retain server-side authorization. | Artifact digests and host contract tests; a malicious host or unverified platform is excluded. |
| **W-A5** | Unmodeled browser and platform side channels — including microarchitectural timing/cache/speculative-execution channels, high-resolution timers, CSS/image/font/navigation/WebSocket/beacon side channels, and browser-extension or OS-level compromise — remain outside the scoped formal models. | Explicitly excluded scope boundary (`verification/actor-isolation/trusted-assumptions.json`); no noninterference or side-channel-freedom claim is made. |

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

### Shared WASM Runtime Footprint (`wasm32-wasip1 --release` / `wasm32-unknown-unknown --release`)

| Module | Raw Size | Initial Linear Memory | Imports |
|---|---:|---:|---|
| `actor_wasm_runtime.wasm` (unified) | 682,969 B (666.96 KiB) | 192 KiB (3 pages, `-zstack-size=131072`) | 4 WASI preview1 shims only (0 DOM/fetch/window; zero built-in `doc_engine`; shared `wodget-dom-vocab`) |
| `fetch_broker_wasm.wasm` (`wasm32-wasip1`) | 244,540 B (238.81 KiB) | 128 KiB (2 pages, `-zstack-size=65536`) | 4 WASI preview1 shims only (0 DOM/fetch/window; unified fetch + relay + `dom_broker` + `hydration`) |
| `fetch_broker_wasm.wasm` (`wasm32-unknown-unknown`) | 179,853 B (175.64 KiB) | 128 KiB (2 pages, `-zstack-size=65536`) | 0 imports (standalone pure WASM broker) |
| `doc_markdown_v1.wasm` (`wasm32-unknown-unknown`) | 100,263 B (97.91 KiB) | 128 KiB | 0 imports (Tier 1 `local_only` `ConfinedWasm` Markdown capability) |
| `gateway_capability_wasm.wasm` | 74,565 B (72.82 KiB) | 128 KiB (2 pages, `-zstack-size=65536`) | 4 WASI preview1 shims only (0 DOM/fetch/window) |

### Parity Verification (`LAB-048`, C1 Test Evidence)

`tests/wasm_parity.rs` compares the union of compiled host operations
with `HostAdapter::ALL` (23 entries at `d0a3b10`). It checks emitted
references separately from browser behavior. The suite also covers
bundled binary image/font asset emission and SHA-256 manifest digests,
`compile-wasm-embed` shared-document `print_page` rejection, and an ignored
real headless Chromium CDP suite covering `examples/plan-review`,
`examples/uix-presentation`, `examples/uix-document-editor` (in-WASM
`doc_engine` parse/editor/export), `visibility`, activation-gated
`clipboard_write` and `print_page`, `external_open`, `range` snapping, and
incremental NDJSON `Kind::Stream` delivery via `gateway_capability_wasm.wasm`.
See `tests/viz_showcase.rs` for the confined `force_graph` adapter
and D3, Plotly, Sankey and Force Graph WASM studios.

---

## 6. HTML Streaming & Hydration (Option A, Option B-Ready)

> **Scope & Claim Hygiene (`LAB-050`, C1 Test Evidence Only)**: SSR HTML
> serialization (`crates/actor-wasm-runtime/src/ssr.rs`), `stream-swap.mjs`,
> `dom-shell.mjs` hydration, and the streaming host (`crates/wodget-ssr/`) are
> **C1 test evidence only** — not formally proved. Scoped Verus verification
> remains strictly limited to `FG-01..04` (`crates/flow-kernel-checked/`) and
> `FM-01..03` (`crates/fetch-boundary-checked/`). No whole-compiler,
> IR-lowering, JS-refinement, noninterference, or production-security claim
> follows from HTML streaming.

### CLI Flag & Emitted Streaming Artifacts

Pass `--enable-ssr` to any WASM compile command (`compile-wasm`,
`compile-wasm-embed`, `--target=wasm compile`, `--target=wasm compile-web`, or
`--target=wasm providers-compile`; passing `--enable-ssr` to non-WASM commands
such as `compile-web` or `check`, combining `--target=wasm` / `--enable-ssr`
with `providers-compile --experimental`, or supplying `--enable-ssr` more than
once fails closed):

- Emits `stream-swap.mjs`, records its byte size and SHA-256 digest in
  `manifest.artifacts`, and sets `manifest.runtime.stream_swap = "./stream-swap.mjs"`.
- Enables `manifest.dom_shell_features.has_hydration = true` (tree-shaken out
  of pure CSR bundles when `--enable-ssr` is omitted).
- All standalone WASM `index.html` bundles (both CSR and `--enable-ssr`) emit
  `<link rel="modulepreload" href="{base}dom-shell.mjs">` and
  `<link rel="preload" as="fetch" crossorigin href="{base}app.wir">` (when
  `runtime.wir` is present), while preserving zero `app.js`/`ses.js`, zero
  inline `<script>`, and strict CSP
  (`script-src 'self' 'wasm-unsafe-eval'; style-src 'self'`).

### `SSR-HTML-v1`, `WSRM`, `WFRM` Bind Ops, and `stream-swap.mjs`

1. **Actor SSR & Hydration ABI (`crates/actor-wasm-runtime/`)**:
   - Exports `actor_capabilities_flags() -> u32` (`CAP_NEEDS_WIR = 1`,
     `CAP_SSR_HTML = 2`, `CAP_HYDRATE = 4`), `actor_set_ssr_context(len)`,
     `actor_mount_ssr()`, `actor_hydrate_prepare()`, and `actor_hydrate()`
     without breaking v1 exports.
   - `SSR-HTML-v1` (`ssr.rs`) renders HTML5/SVG via a pure `HtmlWriter` with
     strict text/attribute escaping, closed void-element handling, SVG
     preservation, `SsrContext`-resolved `img src` assets (emitting explicit
     root-relative `SsrContext.assets` paths starting with `/` and not `//`
     verbatim without prepending `base_path`, eliminating post-hoc HTML string
     replacement) and `route:*` `href`s,
     fail-closed `external:*` `href` validation (preserving approved `https://`
     hosts and omitting disallowed or invalid `href`s), zero HTML `style="..."`
     attributes under `style-src 'self'`, `native:*` omission, per-actor slots
     (`<div ... data-wodget-slot="a{idx}">`), and explicit cursor markers
     (`<!--wt-->` between adjacent non-empty text nodes; `<!--wte-->` for empty
     text nodes).
   - SSR responses use `WSRM` (`SSR_FRAME_MAGIC = 0x5753_524D`) encoding
     `chunks`, `effects`, and `telemetry`.
   - Hydration uses `WFRM` bind opcodes `OP_BIND_ROOT` (`0x0E`) and
     `OP_BIND_NODE` (`0x0F`, with kinds `BIND_ELEMENT = 0`, `BIND_SVG = 1`,
     `BIND_TEXT = 2`, `BIND_EMPTY_TEXT = 3` replacing `<!--wte-->` in-place)
     followed by hydration-only `SetAttr` (including CSSOM `style`), `SetProp`,
     `SetEventListener`, `SyncDialog`, `SyncPopover`, `FocusNode`, and
     `SyncHost`.
2. **CSP-Safe Swapper, Custom Bootstrap, Split Bases, Pre-Hydration Context Validation & In-Place Hydration (`stream-swap.mjs`, `dom-shell.mjs`)**:
   - `stream-swap.mjs` (`src/backends/wasm/dom_shell/stream_swap.rs`,
     allowlisted in `src/server.rs`) is loaded as an external ES module and uses
     a `MutationObserver` waiting on closing
     `<meta data-wodget-swap-end="a{idx}">` sentinels emitted after each
     `<template data-wodget-swap="a{idx}">` (avoiding truncated TCP-chunk swaps)
     to move content into prefix-scoped `[data-wodget-slot="a{idx}"]` via
     `replaceChildren(tpl.content)` with zero inline scripts and zero
     `innerHTML`/`eval`, preserving early swaps and pre-hydration edits across
     custom roots, `autostart: false`, and independent `assetBase`.
   - When `data-wodget-autostart="false"` is set on `<html>`, `dom-shell.mjs`
     does not auto-mount; the host's external bootstrap ES module imports
     `{ mount }` from `dom-shell.mjs`, configures browser providers,
     `hostEnv.credentials` / `hostEnv.getCredentials`, `hostEnv.validateContext`,
     and independent `applicationBase` / `assetBase`, and invokes `mount(rootEl, hostEnv)`
     once (enforced by a per-`rootEl` `WeakSet` guard throwing
     `WODGET_ALREADY_MOUNTED` on accidental duplicate mounts).
   - `dom-shell.mjs` validates `applicationBase` (navigation/history/route
     matching) independently from `assetBase` (CSS/JS/bootstrap/WASM/WIR/
     `manifest.json`/`stream-swap.mjs`/assets, gated against control chars, `..`,
     non-http(s) schemes, and `hostEnv.allowedAssetOrigins` + manifest origins),
     supports zero-RTT URL-matched inline
     `<script type="application/json" data-wodget-manifest>` loading (escaped via
     `escape_json_for_html_script` and skipped when a custom
     `hostEnv.transport.fetch` is supplied), `WebAssembly.compileStreaming` with
     single-fetch fallback, pre-hydration
     `hostEnv.validateContext({ root, manifest, applicationBase, assetBase, htmlDataset })`
     (requiring strict `verdict === true` before `flushSwaps()` and replay
     adoption, clearing replay scripts and the pre-hydration edit journal on
     stale context, and clearing `rootEl` while throwing a structured
     `STALE_CONTEXT` error by default or running a clean CSR fallback when
     `hostEnv.onStaleContext === 'csr_fallback'`, never adopting stale
     replay), pre-hydration user input (`input`, `textarea`, `select`, radios)
     and focus preservation, prefix-scoped boundary replay of
     `<script type="application/json" data-wodget-replay>` and
     `<script type="application/wodget-replay+json">` entries through
     `actor_hydrate_prepare()` → `actor_deliver_*` → `actor_hydrate()`, and
     clean re-instantiation CSR fallback on `HydrationMismatchError`
     (`stats.hydrated`, `stats.hydrationFallback`).

### Embedded Streaming Host Runtime (`crates/wodget-ssr/`) & Host Integration Hooks

`crates/wodget-ssr/` (`#![forbid(unsafe_code)]`, zero third-party async-runtime or web-framework dependencies)
provides the reusable Rust embedded streaming SSR library and `wodget-ssr`
loopback CLI server:

- **Program-agnostic C-ABI engines (`ActorEngine`, `BrokerEngine`) & `PreparedBundle`**:
  `PreparedBundle` (`from_dir`, `from_wasm_bundle`, `from_bundle`,
  `deployment_digest`, `validate_capability_registry`, `stream_page_prepared`,
  `stream_page_prepared_async`) performs bundle loading, SSR compatibility
  validation, WIR header checks, CSP construction, manifest WASM pin checks,
  broker startup encoding, and deterministic `deployment_digest` computation
  once at startup, while every page render instantiates fresh isolated
  per-request actor, broker, invocation, credential, replay, and cancellation
  state with zero cross-request heap sharing.
- **Executor-agnostic async embedded SSR (`crates/wodget-ssr/src/async_stream.rs`)**:
  `stream_page_async`, `stream_page_prepared_async`, and
  `stream_page_async_with_engines` build solely on `std::future::Future`,
  `std::pin::Pin`, and `std::task` so any Rust async executor can `.await` them
  natively. They flush Chunk 1 (initial HTML shell + preloads) immediately
  before awaiting concurrent queries, support dependent queries emitted on actor
  updates, bounded output backpressure (`AsyncSsrOutput`, `VecAsyncOutput`,
  `bounded_chunk_channel` returning `BoundedChunkSender`/`BoundedChunkReceiver`),
  wakeable `SsrCancellationToken` propagation (with monotonic waker-ID cleanup
  on future/guard drop so long-lived shared tokens never retain stale wakers;
  triggered on client disconnect, deadline expiry, actor cancel intent, or host
  context invalidation), non-blocking per-render
  (`AsyncSsrRequest.max_concurrency`) and process-wide (`SsrConcurrencyLimiter`,
  updating waiter wakers in place to preserve strict FIFO fairness under
  contention) concurrency limits, and `SsrContextValidator`
  polling. Synchronous `stream_page` / `stream_page_prepared` remain fully
  supported.
- **Host-supplied `credential_headers` (`SsrCredentialMode` / `AsyncSsrCredentialMode`)**:
  - `SsrCredentialMode::None` (default): fails closed (`auth_required`) on any
    route declaring non-empty `route.credential_headers`.
  - `SsrCredentialMode::HttpHeaders(Arc<dyn SsrCredentialProvider>)` (and
    `AsyncSsrCredentialMode::HttpHeaders(Arc<dyn AsyncSsrCredentialProvider>)`,
    `ClosureCredentialProvider`, `SyncCredentialProviderAdapter`): runs
    pre-acquire `prevalidate_credential_route` (validating canonical HTTPS or
    loopback HTTP `origin`, `destination == origin`, non-empty `plan_digest`,
    request URL origin match, lowercase RFC 7230 `credential_headers` with
    `max_bytes > 0`, and non-collision with existing headers) before invoking
    the host provider with non-sensitive `SsrCredentialRequest` (`plan_digest`,
    `operation`, `binding`, `export_id`, `origin`, `destination`,
    `required_headers`, `remaining_deadline`), receives an `SsrCredentialMap`
    (whose `fmt::Debug` unconditionally prints `"[REDACTED]"` and whose
    `entries()` accessor is crate-private), validates the exact declared
    lowercase header names (rejecting missing, undeclared,
    duplicate/case-conflicting, and fixed/provider-conflicting headers),
    printable-ASCII values (`0x20..=0x7e`), per-header `max_bytes` (returning
    `"budget"` on overflow), and bounded `route.request_bytes` (preserving
    Complete-profile neutral `request_bytes == 0`), and injects headers *after*
    broker `Issue` authorization strictly onto outbound
    `SsrHttpRequest.headers` (whose `fmt::Debug` automatically redacts declared
    `credential_headers` and standard sensitive headers). Credential values are
    never serialized into HTML, DOM attributes, `manifest.json`, hydration
    replay, actor state, `SsrStreamReport`, error messages, or `Debug` output.
  - `SsrCredentialMode::InProcessAuthorized` (explicit opt-in): runs the same
    `prevalidate_credential_route` parity check and allows embedded hosts
    executing approved native Rust `trusted_host` capabilities in-process to
    rely on host-owned authorization while still enforcing admitted grants,
    `OP_QUERY` kind, broker mediation, deadlines, and cancellation; never
    permits uncredentialed `direct_broker` or `confined_wasm` routes with
    required `credential_headers`.
- **Strict read-only SSR effect classification & provider-neutral capabilities**:
  Read-only eligibility is determined strictly by admitted `OP_QUERY` kind
  rather than HTTP method, supporting `POST`-based read-only fixed-endpoint
  envelope queries. Actor-authorized `history_watch`, `session_info`, and
  authorized read-only operations listed in `SsrHostContext::viewer_operations`
  fulfill immediately; read-only `OP_QUERY` routes mediate through
  `fetch_broker_wasm.wasm` up to `ssr_deadline_ms` (cancelling timed-out,
  cancelled, or deferred queries in the broker and omitting them from replay,
  while explicit authorization, pin, or broker denials recorded under
  `queries_denied` deliver `"denied"` to the actor and emit `"denied"` error
  replay entries so hydration adopts the refusal instead of silently
  re-executing denied operations in the browser) across three execution modes:
  - *Direct-broker legacy & `Transport::Neutral` queries*: Mediates through
    `BrokerEngine`, executes raw HTTP via `SsrTransport::execute_http` /
    `AsyncSsrTransport::execute_http_async` for neutral routes, enforces
    `measure_response_headers` (excluding `set-cookie`, default
    `max_response_headers = 1024`), Complete-profile neutral unbounded
    `request_bytes == 0` / `response_bytes == 0`, and
    `resolve_neutral_query_response` / `evaluate_neutral_response` /
    `matches_neutral_completion` (allowing `verdict: "indeterminate"` on
    queries to deliver validated typed `ok` variants such as declared non-2xx
    `Status404` / `DefaultResponse` and exact `failed` codes while rejecting
    `verdict: "applied"` + `failed` as `protocol`).
  - *Contract-keyed `trusted_host` capabilities (`SsrTrustedCapability` / `AsyncSsrTrustedCapability`)*:
    Registered via `TrustedContractKey` (`(binding, export_id, binding_digest, optional plan_digest)`)
    through `register_trusted_contract*` / `lookup_trusted_for_contract` (checked
    ahead of legacy binding/operation lookup so colliding names cannot hijack a
    registration), receiving full authoritative `SsrTrustedContext` /
    `AsyncSsrTrustedContext` metadata (`operation`, `binding`, `export_id`,
    `source_digest`, `binding_digest`, `plan_digest`, `actor_name`, `effect_id`,
    `arg_json`, `route`, `expected_completions`, `host_context`,
    `remaining_deadline`, cancellation, non-secret `SsrCredentialModeKind`
    summary (`credential_mode`, never exposing live credential provider handles
    to capability code), and single-use broker-mediated `SsrMediatedFetcher` /
    `AsyncSsrMediatedFetcher` enforcing `route.local_only` refusal, canonical
    request validation, request/response budgets, neutral response evaluation,
    and sticky broker/credential/budget/evaluator failures).
    Unregistered `trusted_host` routes defer cleanly to client hydration.
  - *Portable `confined_wasm` capabilities (`WasmCapabilityFactory`, `WasmCapabilityBackend`, `WasmCapabilityModuleCache`, `DeclarativeHttpCapability`)*:
    Validates authoritative manifest `source_digest` and `allowed_imports` pins
    fail-closed before instantiation, executes WASM Capability ABI v1
    (`cap_init_plan`, `cap_start`, `cap_on_response` / `on_response_with_headers`,
    unconditional `cap_dispose()` via `WasmCapGuard` RAII drop guard) with
    `BrokerEngine` mediation and neutral evaluator verification. Hosts can plug
    in any sandboxed WASM runtime via `WasmCapabilityBackend` +
    `CompiledWasmCapabilityModule` + `WasmCapabilityModuleCache` keyed by
    `(artifact_digest, abi_version)` (`CachedWasmCapabilityFactory`), or use the
    built-in declarative engine via product-neutral aliases
    `DeclarativeHttpCapability` (`InProcessGatewayCapability`),
    `HttpCapabilityPlan` (`GatewayPlan`), and `ProviderCapabilityFactory`
    (`WasmCapabilityFactory`). Unregistered third-party `.wasm` capabilities
    defer cleanly to client hydration.
  - *Strict exclusions*: `direct_broker` `local_only` routes, streaming /
    `ndjson` / `stream_limits` routes, `OP_MUTATION`, `OP_STREAM`, timers, and
    browser-only host ops are strictly deferred to client hydration;
    `confined_adapter` and `OP_VIEW` are denied.
- **Custom page shell (`SsrPageOptions`), split bases, 404 isolation, cross-origin asset CSP & chunked HTTP**:
  `SsrPageOptions` (`autostart`, `bootstrap_module`, `stylesheets`,
  `application_base`, `asset_base`) validates all paths and origins fail-closed
  (rejecting control characters, `..` traversal, percent-encoded traversal
  `%2e`/`%2f`/`%5c` and malformed `%` escapes, non-http(s) schemes, and
  origins outside `manifest.origins`). `with_bootstrap_module(...)` disables
  `autostart`, and `SsrPageOptions::resolve(...)` fails closed with
  `InvalidInput` if `autostart: true` is combined with
  `bootstrap_module: Some(...)` so `dom-shell.mjs` cannot race with a custom
  bootstrap module. When `SsrPageOptions` configures validated cross-origin
  `asset_base` / `bootstrap_module` / `stylesheets` URLs from
  `manifest.origins`, `build_wasm_csp_with_asset_origins` aligns `script-src`,
  `style-src`, `img-src`, `font-src` (when fonts are present), and
  `connect-src` for general asset origins while scoping stylesheet-only origins
  (`extra_style_origins`) strictly to `style-src` without adding
  `'unsafe-inline'` or weakening `'none'`/`'self'` defaults. In `crates/wodget-ssr/src/http.rs`,
  `SsrHttpServerConfig` (`From<SsrServerOptions>`) routes static bundle assets
  under `asset_base` independently of document routes under `application_base`:
  unknown paths under `asset_base` strictly return `404 Not Found` and never
  fall back to document HTML. Matched document routes validate before flushing
  headers (`404` on unknown routes), stream Chunk 1 (`<head>` + preloads rooted
  at `asset_base` + `stream-swap.mjs` + inline manifest + initial actor shells),
  flush Chunk 2..N (`<template data-wodget-swap>` +
  `<script type="application/json" data-wodget-replay>`), emit `<script type="module" src="...">`
  for `bootstrap_module` when configured (zero inline executable JS), and send
  `Transfer-Encoding: chunked`, `Cache-Control: private, no-store`, and strict
  validated `Content-Security-Policy`.
- **Complete-profile resource admission & non-sensitive observability**:
  `SsrResourceAdmission` (`max_ssr_response_bytes`, `max_ssr_replay_bytes`,
  `allow_operation` hook with `SsrResourceAdmissionRequest`) lets hosts keep
  Complete-profile `request_bytes == 0` / `response_bytes == 0` semantics while
  cleanly deferring oversized SSR responses or replay payloads to browser
  hydration without synthesizing protocol or budget errors. `SsrStreamReport`
  records strictly non-sensitive metrics (`chunks_flushed`, `update_chunks`,
  `queries_dispatched`, `queries_completed`, `queries_failed`,
  `queries_timed_out`, `queries_cancelled`, `queries_denied`,
  `queries_deferred`, `mutations_deferred`, `streams_deferred`,
  `timers_deferred`, `host_ops_fulfilled`, `host_ops_deferred`,
  `replay_entries_emitted`, `shell_prep_us`, `time_to_first_flush_us`,
  `max_observed_concurrency`, `chunks_streamed`, `total_output_bytes`,
  `total_render_us`, and `*_ms()` accessors).

### Embedding Host Migration Guide & Responsibility Boundary

Embedding hosts migrating from client-side-only mounting or custom HTML
rewriting to provider-neutral embedded streaming SSR should follow this
separation of responsibilities:

1. **Startup preparation (`PreparedBundle`)**: Load and validate each immutable
   deployment bundle once via `PreparedBundle::from_dir` / `from_bundle` (and
   optionally `validate_capability_registry`), keying immutable static asset
   serving by deployment version under `asset_base` while keeping stable
   application URLs under `application_base`. Missing paths under `asset_base`
   must return `404` rather than document HTML.
2. **Custom external bootstrap (`SsrPageOptions`)**: Replace manual HTML
   rewriting with `SsrPageOptions::new().with_autostart(false).with_bootstrap_module(...).with_application_base(...).with_asset_base(...)`
   (plus optional host `stylesheets`). Serve the bootstrap module as an external
   ES module under strict CSP (zero inline executable JS) that imports
   `{ mount }` from `dom-shell.mjs`, supplies browser capability providers,
   `hostEnv.getCredentials`, and `hostEnv.validateContext`, and mounts once.
3. **Server-side capabilities & credentials**: Register native Rust
   `trusted_host` providers via `TrustedContractKey`
   (`register_trusted_contract*`) and/or sandboxed `confined_wasm` providers via
   `WasmCapabilityBackend` + `WasmCapabilityModuleCache` /
   `DeclarativeHttpCapability`. Supply per-request credentials through
   `SsrCredentialMode::HttpHeaders` (or explicit `InProcessAuthorized` for
   trusted in-process native providers) and wire client disconnects to
   `SsrCancellationToken` + `SsrContextValidator` + `SsrConcurrencyLimiter` when
   calling `stream_page_prepared_async`.
4. **Clear ownership & remaining trusted boundaries (C1 test evidence only)**:
   - *Wodget-owned*: Deterministic WASM/WIR compilation and policy admission,
     per-request isolated actor/broker execution, read-only SSR effect
     classification, Verus-verified `fetch-boundary-checked` broker mediation
     (`FM-01..03` for the fetch reference machine), post-broker credential
     validation and non-serialization, neutral response evaluation,
     `WasmCapGuard` disposal, JSON-script escaping, and hydration replay.
   - *Host-owned / remaining trusted boundaries*: Authenticating the admitted
     bundle and approval artifacts, enforcing HTTP CSP and `Cache-Control:
     private, no-store`, routing `application_base` vs. `asset_base` with `404`
     isolation, issuing/verifying sessions and credentials (`SsrHostContext`,
     `SsrCredentialProvider`, browser `hostEnv.getCredentials`,
     `hostEnv.validateContext`, `SsrContextValidator`), implementing any
     registered `trusted_host` providers (not confined), hosting any external
     `WasmCapabilityBackend` runtime, and enforcing authoritative server-side
     authorization in every backend or upstream service.

### `pn3.ssr.wasm.confined.v1` Conceptual Boundary & Unproved Premises (`S-A1..S-A4`)

When a streaming host serves a `pn3.embed.wasm.confined.v1` bundle over Option A
HTML streaming, the server-side streaming boundary (`pn3.ssr.wasm.confined.v1`,
C1 conceptual classification extending `W-A1..W-A5`) depends on four additional
explicit, unproved server-host premises:

| Premise | Statement | Evidence / Limitation |
|---|---|---|
| **S-A1** | The SSR host instantiates fresh, isolated actor, broker, invocation, credential, replay, and cancellation state per HTTP request (even when sharing an immutable `PreparedBundle` or `WasmCapabilityModuleCache`) and enforces CPU, memory, concurrency (`SsrConcurrencyLimiter`), `SsrResourceAdmission`, and `ssr_deadline_ms` bounds. | Per-request `InProcessActorEngine`/`InProcessBrokerEngine` construction, concurrent `PreparedBundle` isolation, concurrency-limiter, and deadline/cancellation tests; host runtime/external WASM backend isolation is not proved. |
| **S-A2** | The SSR host enforces strict read-only effect classification (by admitted `OP_QUERY` kind), validates authoritative manifest `source_digest`/`allowed_imports` pins before instantiating registered `confined_wasm` capabilities (calling `cap_dispose()` on every exit path via `WasmCapGuard`), enforces exact contract correspondence (`TrustedContractKey`) on registered `trusted_host` capabilities, mediates every upstream `OP_QUERY` (direct-broker, `trusted_host`, and `confined_wasm`) through `fetch_broker_wasm.wasm` with post-broker host credential validation (`SsrCredentialMode`), neutral response evaluation, and byte/header budgets, cancels timed-out, cancelled, or deferred queries in the broker, and never dispatches `OP_MUTATION`, `OP_STREAM`, `confined_adapter`, or browser-only host ops during SSR `GET`. | Deterministic negative controls (zero SSR mutations/streams, broker SSRF & single-use denial, credential-header validation & redaction, digest/import pin rejection, sticky budget/evaluator overrides, timeout/token cancellation, `cap_dispose()` spy); host classifier refinement is not proved. |
| **S-A3** | The SSR host authenticates the admitted bundle, validates `SsrPageOptions` (`application_base`, `asset_base`, `bootstrap_module`, `stylesheets`), isolates missing `asset_base` paths with `404` without HTML fallback, escapes all embedded JSON (`data-wodget-manifest`, `data-wodget-replay`) against `</script>` breakout, never serializes credentials into HTML/DOM/manifest/replay/`Debug`, emits zero inline executable `<script>` and zero HTML `style="..."`, enforces strict HTTP CSP (`script-src 'self' 'wasm-unsafe-eval'; style-src 'self'`), and sends `Cache-Control: private, no-store` on personalized HTML streams. | Unit and headless Chromium CSP/XSS/header/404/redaction tests; HTTP stack and browser HTML parser are not proved. |
| **S-A4** | `SsrTransport` / `AsyncSsrTransport`, `SsrCredentialProvider`, `SsrContextValidator`, and `SsrHostContext` propagate only authenticated viewer identity/session/credential context for the active request, stamp accurate host-owned `<html data-*>` binding attributes for browser `hostEnv.validateContext`, and upstream services/backends retain authoritative server-side authorization. | Host integration contract tests; external services, auth servers, and network layers remain outside Wodget's proof boundary. |

### Option B AOT `.wasm` Forward Compatibility (`P1`–`P6`)

Every Option A boundary is designed so a future AOT compiler emitting per-app
`app.wasm` drops in without changing `dom-shell.mjs`, `stream-swap.mjs`, the
`WSRM`/`WFRM` wire formats, `fetch_broker_wasm.wasm`, `crates/wodget-ssr/`, or
an embedding host's serving layer:

- **`P1` (`CAP_NEEDS_WIR = 0` & `runtime.wir = None`)**: Option B modules omit
  `app.wir` (`manifest.runtime.wir` deserializes as `None`) and return
  `actor_capabilities_flags() = CAP_SSR_HTML | CAP_HYDRATE` without
  `CAP_NEEDS_WIR`. Both `dom-shell.mjs` and `crates/wodget-ssr/` skip fetching
  `app.wir` and skip `actor_load_program`, booting directly into
  `actor_set_dom_prefix` → `actor_set_ssr_context` → `actor_mount_ssr` /
  `actor_hydrate`.
- **`P2`–`P6`**: Option B emits the same `SSR-HTML-v1` byte format (`P2`) and
  `OP_BIND_ROOT`/`OP_BIND_NODE` `WFRM` frames (`P3`), hydrates via boundary
  replay rather than VM heap snapshots (`P4`), accepts deployment URLs/routes
  via `actor_set_ssr_context` (`P5`), and is validated directly against the
  Option A black-box C-ABI oracle test suite (`P6`).
