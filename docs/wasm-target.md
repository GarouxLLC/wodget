# Wodget WebAssembly Compilation Target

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
> **`W-A1..W-A4`** premises below (and **`F-A1..F-A6`** for classic SES
> bundles). External services always retain server-side authorization.

---

## 1. Architecture Overview

The WebAssembly target replaces compiled actor JavaScript (`app.js`) and Secure
ECMAScript (`ses.js`) with two isolated WebAssembly linear-memory planes plus an
ultra-thin ES module DOM shell (`dom-shell.mjs`):

1. **Actor Plane (`actor_wasm_runtime_core.wasm` / `actor_wasm_runtime.wasm` + `app.wir`)**:
   - The compiler lowers checked Wodget programs (`crate::check::Checked`)
     directly into deterministic `WIR1` v7 (bounded) / v8 (complete) binary IR (`app.wir`, single encoder
     in `src/backends/wasm/ir_encode.rs`, no `ir.json` round-trip) with a
     deduplicated `StringTable` (`u32` string indices), checked per-operation
     output and stream-item `TypeSpec` schemas, per-parameter `StyleParam` `[min, max]` bounds (backwards-compatible with
     v1..v6), event activation metadata, and stream EOF support.
   - **Isolation boundary & multi-actor sharing**: All actors in a single mount
     currently run inside **one shared `actor_wasm_runtime.wasm` (or
     `actor_wasm_runtime_core.wasm`) VM instance** interpreting `app.wir`
     bytecode. The WebAssembly linear-memory isolation boundary separates
     **Actor VM <-> Fetch Broker WASM <-> Confined Capability WASM** (each
     confined capability invocation instantiates a fresh linear-memory WASM
     instance). Actor-to-actor isolation within a single mount relies on the
     Rust interpreter's per-actor state/scope tables plus **per-actor broker
     grants** (`actor_id = actor_idx + 1`, with declared `uses` separated from
     operator-approved grants).
   - `crates/actor-wasm-runtime/` (`wasm32-wasip1 --release`,
     `#[forbid(unsafe_code)]` core, zero external crate dependencies,
     `-zstack-size=131072` -> `192 KiB` / 3-page initial linear memory) builds
     in two feature-gated profiles (`default = ["doc-engine"]`):
     - **`actor_wasm_runtime_core.wasm`** (`--no-default-features`,
       `418,449 B` raw / `154,456 B` gzip) for apps that do not use document
       engine features (`runtime_profile: "core"`, `needs_doc_engine: false`).
     - **`actor_wasm_runtime.wasm`** (full, `634,512 B` raw / `225,038 B` gzip)
       for apps using the pure-Rust in-WASM document engine
       (`crates/actor-wasm-runtime/src/doc_engine.rs` — Markdown and plain-text
       parsing, selection/block/inline/table editor sessions, and export).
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
2. **Verified Security Broker Plane (`fetch_broker_wasm.wasm`)**:
   - Compiles the unmodified Verus-verified `O(1)` incremental `Machine::step`
     from `crates/fetch-boundary-checked/` into a separate WASM instance
     (`65,093 B` raw / `24,727 B` gzip, `-zstack-size=65536` -> `128 KiB` /
     2-page initial linear memory, `-88.2%` vs. default 1,088 KiB stack floor).
   - Enforces independent declared vs. operator-approved per-actor grants
     (`actor_id = actor_idx + 1`), one-shot invocation custody,
     lifetime/generation retirement, distinct approved origin IDs
     (`ORIGIN_SAME = 1`, third-party `origin_id >= 2`, `ORIGIN_NONE = 0`
     fail-closed sentinel), zero-transport local-only grants
     (`unissuable_local_plan`), request shape/origin/method/field rules
     (including 2-field query-name + value binding on `CHANNEL_QUERY` with
     printable-ASCII `-`/`=` optional presence tags vs. required neutral query
     keys and 2-field lowercase header-name + value binding on
     `CHANNEL_HEADER`), exact operator `request_bytes` budgets, unlimited live
     broker sessions (bounded by `u32::MAX` `step_count`, with no 4,096-frame
     truncation), and `broker_check_data` data-only return verification.
3. **Modular, Tree-Shaken DOM Shell (`dom-shell.mjs`)**:
   - Emitted per-app from 11 focused Rust submodules
     (`src/backends/wasm/dom_shell/{core,drag,canvas,force_graph,timers,history,services,documents,caps,hydrate,stream_swap}.rs`)
     guided by `DomShellFeatures::from_checked` (`dom_shell::emit_for`),
     omitting unused adapters (cutting `dom-shell.mjs` by **18–72% raw**, down
     to `42.4 KB` raw / `11.9 KB` gzip for `ui-controls`).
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
   - Implements **27/27 `HostAdapter` parity** (`dom_shell::emit_all()`) with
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
| `dom-shell.mjs` | Yes | Yes | Modular, tree-shaken ES module DOM shell (`mount`, `verifyWasmCapability`, feature-gated adapters up to 27/27 parity including `force_graph` `B19`, optional SSR hydration when `--enable-ssr` sets `has_hydration`, Wire/Neutral/NDJSON lowering, `assetBase` resolution) |
| `stream-swap.mjs` | Optional (`--enable-ssr`) | Optional (`--enable-ssr`) | Standalone ~1 KB CSP-safe streaming swapper ES module (`flushPendingSwaps`, `stopStreamSwap`, zero inline scripts / `eval` / `innerHTML`; SHA-256 recorded in `manifest.artifacts` and `manifest.runtime.stream_swap`) |
| `manifest.json` | Yes | Yes | Schema v1 manifest: SHA-256 digests, `value_profile`, `wir_version` (7 bounded or 8 complete), `runtime_profile` (`"core" \| "full"`), `needs_doc_engine`, `dom_shell_features`, bundled `assets`, `ses_required: false`, checked `fetch_profile` (`pn3.embed.wasm.confined.v1` verified against the 330-pin `verification/actor-fetch/runtime-sources.json` inventory covering `src/**` and WASM runtime crates), `origins` (`origin_id >= 2` table for approved third-party origins), `actor_names`, `actor_host_ops`, independent (always serialized, even when empty) `broker_declared` / `broker_approved` / `actor_grants` per-actor tables, verified broker routes/plans (Wire plans with type-derived `required` query specs, verified Neutral `CheckedPlan` routes with `query_params`, `neutral_responses`, `max_response_headers`, `deadline_ms`, and split `stream_limits` (`max_chunks`, `max_chunk_bytes`, optional `max_items`, `max_bytes`, `staging_bytes`), `local_only` zero-transport routes, exact `request_bytes`/`response_bytes`, `ndjson: true` stream routes), authoritative capability pins (`trust`, `source_digest`, `allowed_imports`), `op_to_binding`, `flow_contract` digest & status |
| `flow-contract.evidence.json` | Yes | Yes | Flow-contract canonical identity and `not_requested` / `checked` status |
| `index.html` | Yes | No | Minimal standalone host page with strict CSP and zero inline scripts |
| `actor_wasm_runtime_core.wasm` / `actor_wasm_runtime.wasm`, `fetch_broker_wasm.wasm` | Optional (`--runtime-dir`) | Optional (`--runtime-dir`) | Prebuilt WASM runtime binaries copied into bundle & hashed in `manifest.json` (`--runtime-dir` selects `actor_wasm_runtime_core.wasm` automatically for `"core"` bundles when present) |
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
3. **Full Wire plan lowering, strict explicit-typed neutral evaluator (buffered, non-2xx stream & trusted-host JS), `deadline_ms`, transport-accurate request/response budgets (Wire relative/body-only & neutral rev-2 `0` uncapped), split stream staging/chunking (2xx + non-2xx + trusted-host JS), separated streaming HTTP transport bounds vs. actor delivery semantics, pre-dispatch stream ABI enforcement & browser EOF verification**: `manifest.rs` and `dom-shell.mjs` lower Wire `{param}` path templates (with path-segment traversal/control-char rejection and dynamic segment/query `max_bytes` bounded by `request_bytes.min(8192)` rather than a 256-byte cap; neutral dynamic path segments are capped at `provider_path_value_bytes()` = `4096` via `request_bytes.min(4096)` or `4096` when rev-2 uncapped, while the 65,536-byte whole-URL ceiling remains enforced in `checkRequestByteBudget`), query parameter mappings, body field projection (e.g. `PATCH` `changes` with `nonempty` checks), Wire v2 response receipts, and bodyless `GET` requests (no `{}` body or `Content-Type` header). Approved neutral plans with non-empty `credential_headers` fail closed at compile time (`WASM_UNSUPPORTED_CREDENTIAL_HEADERS`) so plans requiring host-supplied credential headers cannot compile and dispatch without them. `manifest.rs` derives `RouteRule.kind` strictly from the actor operation kind (`KIND_STREAM -> "stream"`, `KIND_MUTATION -> "mutation"`, else `"query"`), keeping `route.stream_limits` / `route.ndjson` purely for transport framing. Approved neutral plans also lower `neutral_responses` (enforcing unique status + header + optional `body_sha256` match, `verdict: applied | not_applied | indeterminate`, and explicit typed completion verification before settling any `not_applied` refusal — running `cap_on_response` first on WASM buffered and non-2xx stream responses, failing closed immediately when a stream capability omits `cap_on_response` rather than synthesizing `httpRefusalCode`, rejecting malformed/codeless `rc = 3` payloads via `decodeStrictCapFailure` with zero `'unavailable'` fallback, requiring an explicit non-null matching `err.code` on trusted-host JS exceptions so codeless throws retain `Outcome::Unknown` on dispatched mutations, and verifying stream EOF `body_sha256` / `end` rules over complete stream bytes ONLY after browser `readerDone === true` so early capability `eof` (`rc = 2`) with unread trailing bytes is rejected), `max_response_headers` (1024), `deadline_ms` abort timers (`withRouteDeadline`), and split `stream_limits` (native chunks `> staging_bytes` fail closed with `STREAM_STAGING_EXCEEDED`, while chunks `<= staging_bytes` and `> max_chunk_bytes` are split into `<= max_chunk_bytes` slices each counted against `max_chunks` -> `STREAM_CHUNKS_EXCEEDED`, optional contract decoded `max_items` -> `STREAM_ITEMS_EXCEEDED`, and `max_bytes`, enforced across 2xx WASM stream loops, non-2xx neutral stream responses, non-stream actor ops over streaming HTTP transports, and trusted-host JS `mediatedFetch` stream routes via `readBoundedStreamBytes` before `cap_on_response` and `evaluateNeutralResponse`, settling dispatched mutations as `Outcome::Unknown` and queries/streams as `budget`). In `runWasmCapability` (and `runDirectBrokerFetch`), `isActorStream` (`ef.opKind === 2`) is strictly separated from `usesStreamTransport` (`isActorStream || route.ndjson || route.stream_limits || capSpec.stream`): actor `stream` operations enforce `typeof capEx.cap_on_chunk === 'function'` before `cap_start`, `brokerIssue`, and `baseFetch` and deliver incrementally via `brokerDeliver` + `deliverJson` + EOF `'end'` verification; `query` and `mutation` operations over a streaming HTTP transport require `cap_on_response` or `cap_on_chunk` before dispatch, NEVER call `brokerDeliver` or `deliverJson` mid-stream, read the full bounded response through `readBoundedStreamBytes` until browser EOF, decode a single result after EOF, and validate against `evaluateNeutralResponse(..., 'ok' | 'failed', ...)` before `brokerReturn` + `deliverJson`. Request/response byte accounting matches each transport's contract: neutral routes charge serialized absolute URL + headers + body against `request_bytes` (with `NEUTRAL_MAX_TRANSPORT_URL_BYTES = 65536` and revision-2 buffered `request_bytes: 0` / `response_bytes: 0` uncapped via broker `Plan.request_bytes = u32::MAX`) and enforce `max_response_headers` + header+body `response_bytes` via `measureResponseHeaders`; Wire routes charge relative `pathname + search` + body against `route.request_bytes` (`WIRE_MAX_ROUTE_URL_BYTES = 8192`, adding only deterministic absent-optional-query and fixed-header broker-field overhead to `Plan.request_bytes`) and enforce body-only `response_bytes` without subtracting response headers.
4. **Dispatched mutation `Outcome::Unknown` semantics**: Once a mutation has been dispatched via `fetch()`, network errors, deadline aborts, 5xx responses, unmatched Wire statuses, unmatched or `indeterminate` neutral evaluator rules (including unmatched 4xx headers or capability completions violating an approved `not_applied` rule), post-dispatch `WASM_BROKER_DENIED` replay/second-fetch errors in trusted-host JS capabilities (checked after `(isMutation && dispatched && !refused)`), and malformed, wrong-schema, or duplicate-key 200 success responses without explicit refusal evidence settle as `Outcome::Unknown` (`unknown_completion`) in both `dom-shell.mjs` and `actor-wasm-runtime`, while explicit HTTP refusals (or matched neutral `not_applied` / Wire `not_applied` receipts with verified refusal completion) settle as `Outcome::Failed` / refused variants.
5. **Verified `CheckedPlan::digest()` admission, `--provider-plan` CLI, mount-time WASM capability preloading, manifest trust-kind dispatch, `confined_adapter` rejection, authoritative pins & TOCTOU-safe snapshot**: `compile_wasm_neutral` and `wodget --target=wasm providers-compile` (with repeatable `--provider-plan=FILE`) require verified `CheckedPlan` inputs matching each transport port's `plan_digest` (failing closed if missing or mismatched; `--flow-contract` also fails closed on `--target=wasm providers-compile` instead of being ignored) and reject `Trust::ConfinedAdapter` at compile time (`WASM_UNSUPPORTED_TRUST`). At runtime `dom-shell.mjs` preloads, digest-verifies, import-checks, and compiles all URL-backed and in-memory `kind === 'wasm'` capabilities during `mount()` (`preloadWasmCapabilities()`) **before** `actor_mount` executes (zero actor-triggered module fetches; unpreloaded URL-backed capabilities fail closed with `CAP_NOT_PRELOADED`), enforces manifest trust-kind dispatch (`confined_wasm` fails closed without direct-fetch or JS fallback when missing or wrong-kind; `confined_adapter` fails closed without invoking `create(ctx)`), enforces authoritative `source_digest` (mandatory for `confined_wasm`) and `allowed_imports` pins so JS injection specs cannot override or widen pins, and `verifyWasmCapability` copies caller-owned `spec.bytes` into an isolated private `rawBytes.slice()` snapshot before async SHA-256 and `WebAssembly.compile` to prevent TOCTOU buffer mutation.
6. **`WIR1` v5 checked output schemas, isolated Wire v2 `actor_deliver_tagged_response`, exact 64-bit integers & non-stranding settlement**: `ir_encode.rs` encodes per-operation output and stream-item `TypeSpec` schemas; `actor-wasm-runtime` validates raw JSON tokens directly for `Scalar::Integer` (preserving exact 64-bit integers beyond `2^53` such as `9007199254740993` verbatim without IEEE-754 `f64` rounding and rejecting floats/out-of-range tokens and duplicate object keys), decodes Wire v2 receipts via isolated `actor_deliver_tagged_response` (`deliverTaggedJson`, zero JS `JSON.parse`/`JSON.stringify` or string concatenation), removes pending effects before JSON parsing/validation, settles parse or schema failures cleanly without stranding, and `dom-shell.mjs` checks non-zero `actor_deliver_response`/`actor_deliver_tagged_response`/`actor_deliver_error` return codes.
7. **Scope-generation unmount cancellation, actor-scoped document/external links & actor-scoped preferences**: `actor-wasm-runtime` tracks monotonic per-scope generations (`scope_generations`), emitting `EffectIntent::Cancel` for scope-owned effects and ignoring late responses when a scope unmounts or remounts while preserving `lifetime actor` continuations. `manifest.json` records `actor_names` and `actor_host_ops`; `dom-shell.mjs` uses fail-closed `nodeActorIdx` with end-of-frame `syncHostView`/`syncExternalLink` flushing after `InsertChild` attachment so document reader/editor links (`buildLinkPolicy(actorIdx)`, `resolveDocumentLink(target, actorIdx)`) and DOM `external_open` links (`syncExternalLink`) validate strictly against the owning actor's approved ops (unapproved `href`s are never installed in the DOM), while `preference_read`/`preference_write` isolate storage keys per actor (`['actor', actorName]` vs. `['application']`) and enforce `max_bytes` before `sessionStorage.setItem` and on read.
8. **Broker `Cancel`/`Dispose` lifecycle, post-`await` `isEffectLive` guards, unlimited live sessions & unhandled-rejection guards**: `fetch-broker-wasm` removes the fixed 4,096-frame session cap (supporting live sessions up to `u32::MAX` `step_count` in constant per-step time). In `dom-shell.mjs`, `liveBrokerCalls` tracks active broker calls per effect ID so `cancelBrokerEffect` issues synchronous idempotent broker `Cancel` on `ef.k === 2` and during `unmount()`, `unmount()` cancels all active broker calls and sends broker `Dispose` (`Owner::Host`, `CMD_DISPOSE = 7`, marking `brokerDisposed = true`), post-`await` `isEffectLive` guards prevent cancelled or post-unmount continuations from calling `Issue`/`Deliver`/`Return`, and `applyFrame` attaches `.catch()` handlers to every async `runEffect` dispatch.
9. **`wodget serve` standalone WASM allowlist & third-party HTTP CSP parity**: `src/server.rs` serves standalone WASM bundles under a strict path allowlist and validated HTTP `Content-Security-Policy` (`script-src 'self' 'wasm-unsafe-eval'` plus validated `manifest.origins` in `connect-src`, preserving Classic bundle serving and path-traversal protections).
10. **Expanded 330-pin `fetch_profile` source-pin verification & `assetBase` subpath URL resolution**: `build_manifest_checked` classifies `manifest.fetch_profile` through `fetch_profile::build_wasm_report` / `classify_wasm_checked` against the 330-pin `verification/actor-fetch/runtime-sources.json` inventory covering `src/**`, `crates/{flow-kernel-checked,fetch-boundary-checked}/{src/**,Cargo.toml,Cargo.lock}`, `crates/{actor-wasm-runtime,fetch-broker-wasm,gateway-capability-wasm}/{src/**,Cargo.toml,Cargo.lock}`, root manifests/toolchain, and pinned `vendor/ses-2.3.0.umd.min.js` + `vendor/SES-LICENSE` (reporting `incomplete` with `source_inventory` whenever any compiler or WASM runtime crate pin is missing or stale), and `dom-shell.mjs` resolves `./app.wir`, `./actor_wasm_runtime*.wasm`, `./fetch_broker_wasm.wasm`, bundled assets, and relative injected capability `.wasm` URLs against `assetBase` derived from the manifest/base URL so subpath mounts work without root-relative assumptions.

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
    drives the 9-export C-ABI v1 state machine (`cap_abi_version`,
    `cap_input_ptr`, `cap_output_ptr`, `cap_output_len`, `cap_init_plan`,
    `cap_start` -> `STATUS_NEED_TRANSPORT = 1` -> `O(1)`
    `fetch_broker_wasm.wasm` `broker_step(Issue)` -> host `fetch()` ->
    `cap_on_response` / `cap_on_chunk` -> `broker_step(Return)` ->
    `cap_dispose`).
  - Reference declarative REST/JSON gateway runtime:
    `crates/gateway-capability-wasm/` (`74,565 B` raw / `29,605 B` gzip on
    `wasm32-wasip1 --release`, `128 KiB` / 2-page initial linear memory via
    `-zstack-size=65536`, zero external crate dependencies,
    `#[forbid(unsafe_code)]` core, 4 WASI preview1 shims only, 0 DOM/fetch
    imports; emits numeric method codes only, binds `origin_id >= 2` for
    approved third-party origins and `query_pairs` with default-required query
    parameters for 2-field `CHANNEL_QUERY` validation, and rejects
    forbidden/duplicate headers).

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
| Stale/missing 330-pin compiler or WASM runtime crate source inventory (`runtime-sources.json`) | `pn3.embed.wasm.confined.v1` | `incomplete` | `["source_inventory"]` |

Conversely, supplying `confined_wasm` to an SES `pn2.embed.ses.confined.fetch.v1`
report fails closed as `ineligible` with `incompatible_trust`.

### Explicit Unproved Runtime/Host Premises (`W-A1..W-A4`)

An `applicable_conditional` classification under `pn3.embed.wasm.confined.v1`
is conditional on four explicit, unproved runtime/host premises (analogous to
`F-A1..F-A6` for SES):

| Premise | Statement | Evidence / Limitation |
|---|---|---|
| **W-A1** | The browser WebAssembly engine isolates linear memory and enforces verified import tables (`WebAssembly.Module.imports` allowlist; zero ambient `fetch`/DOM/`window` imports) for `actor_wasm_runtime_core.wasm`/`actor_wasm_runtime.wasm`, `fetch_broker_wasm.wasm`, and all `confined_wasm` capability modules. | Pre-instantiation digest & import-table checks (`verifyWasmCapability`) + Chromium negative tests; WASM engine is not proved. |
| **W-A2** | Compiler IR encoding (`WIR1` v7/v8 `StringTable` + checked `TypeSpec` schemas + per-parameter `StyleParam` bounds), `actor_wasm_runtime_core.wasm`/`actor_wasm_runtime.wasm` (`#[forbid(unsafe_code)]` core, optional `doc-engine`, shared single-mount VM with per-actor state/scope tables), and per-actor broker policy/plan derivation faithfully implement the admitted program and policy without introducing ambient authority. | Deterministic compiler/runtime unit tests (`tests/wasm_target.rs`, `tests/wasm_parity.rs`, `LAB-048`) + `fetch-boundary-checked::effect_plan::check_plan`; IR lowering and actor VM remain unproved. |
| **W-A3** | `dom-shell.mjs` preloads and authenticates URL-backed and in-memory WASM capabilities during `mount()` before `actor_mount` (zero actor-triggered module fetches; `CAP_NOT_PRELOADED` fail-closed); preserves explicitly empty `broker_declared`/`broker_approved`/`actor_grants` arrays without falling back to `routes[].grant`; issues synchronous idempotent broker `Cancel` on `ef.k === 2` and `unmount()`, broker `Dispose` (`Owner::Host`, `CMD_DISPOSE = 7`) on `unmount()`, and post-`await` `isEffectLive` guards before `Issue`/`Deliver`/`Return`; faithfully enforces manifest trust-kind dispatch (failing closed on missing/wrong-kind `confined_wasm` and rejecting `confined_adapter` without invoking `create(ctx)`), authoritative `source_digest`/`allowed_imports` pins, and TOCTOU-safe private byte snapshots in `verifyWasmCapability`; builds one canonical absolute-URL request with type-derived Wire query `required` (`-`/`=` optional tags for `option<T>` vs. `required: true` for non-optional Wire and neutral query keys), 2-field `CHANNEL_QUERY`/`CHANNEL_HEADER` binding, exact neutral `request_bytes` (serialized URL + headers + body before `fetch`), `deadline_ms` aborts, response header-count (`max_response_headers` / 1024) and header+body `response_bytes` accounting (`measureResponseHeaders`), split `stream_limits` (`staging_bytes` rejection + `<= max_chunk_bytes` native chunk splitting counted against `max_chunks`, plus optional `max_items`), browser `readerDone === true` EOF enforcement (rejecting early capability `eof` with unread trailing bytes), and `redirect: 'error'` for `fetch_broker_wasm.wasm`; runs `cap_on_response` first with strict failure decoding (`decodeStrictCapFailure`, no silent `'unavailable'` fallback) to verify typed completion against lowered neutral response evaluators before settling `not_applied` refusal, verifies stream EOF `body_sha256`/`end` rules, and gates snapshotted `fetch()` strictly behind `Observation::Dispatch`; enforces one-shot transport handles and `broker_check_data` on JS returns; delivers raw Wire v2 receipts via `actor_deliver_tagged_response` without JS re-parsing; scopes document/external links (`actor_host_ops`) and preferences (`actor_names` + `max_bytes`) per actor; settles dispatched mutations as `Outcome::Unknown` without explicit refusal evidence; and introduces no `eval`/`Function`/`innerHTML`. | Static/unit/Chromium CDP tests including tamper/import/TOCTOU/preload/cancel-dispose/empty-grants/replay/unauthorized/redirect/cross-actor/two-origin/query-presence/required-wire-query/neutral-evaluator/stream-chunks-items-staging-split-early-eof/deadline/request-and-response-header-budgets/strict-cap-failure/wrong-kind/confined-adapter/actor-doc-links/actor-prefs/wire-v2-dup-key negative controls; JS shell refinement remains unproved. |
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
| `actor_wasm_runtime_core.wasm` | 418,449 B (408.64 KiB) | 154,456 B (150.84 KiB) | 192 KiB (3 pages, `-zstack-size=131072`) | 4 WASI preview1 shims only (0 DOM/fetch/window; `--no-default-features`) |
| `actor_wasm_runtime.wasm` (full) | 634,512 B (619.64 KiB) | 225,038 B (219.76 KiB) | 192 KiB (3 pages, `-zstack-size=131072`) | 4 WASI preview1 shims only (0 DOM/fetch/window; includes in-WASM `doc_engine`) |
| `fetch_broker_wasm.wasm` | 65,093 B (63.57 KiB) | 24,727 B (24.15 KiB) | 128 KiB (2 pages, `-zstack-size=65536`) | 4 WASI preview1 shims only (0 DOM/fetch/window) |
| `gateway_capability_wasm.wasm` | 74,565 B (72.82 KiB) | 29,605 B (28.91 KiB) | 128 KiB (2 pages, `-zstack-size=65536`) | 4 WASI preview1 shims only (0 DOM/fetch/window) |

### Parity Verification (`LAB-048`, C1 Test Evidence)

`tests/wasm_parity.rs` exercises deterministic 27/27 `HostAdapter` coverage
(with `tests/viz_showcase.rs` covering confined `force_graph` `B19` and the D3/Plotly/Sankey/Force Graph WASM studios),
bundled binary image/font asset emission and SHA-256 manifest digests,
`compile-wasm-embed` shared-document `print_page` rejection, and an ignored
real headless Chromium CDP suite covering `examples/plan-review`,
`examples/uix-presentation`, `examples/uix-document-editor` (in-WASM
`doc_engine` parse/editor/export), `visibility`, activation-gated
`clipboard_write` and `print_page`, `external_open`, `range` snapping, and
incremental NDJSON `Kind::Stream` delivery via `gateway_capability_wasm.wasm`.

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
     preservation, `SsrContext`-resolved `img src` assets and `route:*` `href`s,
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
2. **CSP-Safe Swapper & In-Place Hydration (`stream-swap.mjs`, `dom-shell.mjs`)**:
   - `stream-swap.mjs` (`src/backends/wasm/dom_shell/stream_swap.rs`,
     allowlisted in `src/server.rs`) is loaded as an external ES module and uses
     a `MutationObserver` waiting on closing
     `<meta data-wodget-swap-end="a{idx}">` sentinels emitted after each
     `<template data-wodget-swap="a{idx}">` (avoiding truncated TCP-chunk swaps)
     to move content into prefix-scoped `[data-wodget-slot="a{idx}"]` via
     `replaceChildren(tpl.content)` with zero inline scripts and zero
     `innerHTML`/`eval`.
   - `dom-shell.mjs` supports zero-RTT URL-matched inline
     `<script type="application/json" data-wodget-manifest>` loading (escaped via
     `escape_json_for_html_script` and skipped when a custom
     `hostEnv.transport.fetch` is supplied), `WebAssembly.compileStreaming` with
     single-fetch fallback, pre-hydration user input (`input`, `textarea`,
     `select`, radios) and focus preservation, prefix-scoped boundary replay of
     `<script type="application/json" data-wodget-replay>` entries through
     `actor_hydrate_prepare()` → `actor_deliver_*` → `actor_hydrate()`, and
     clean re-instantiation CSR fallback on `HydrationMismatchError`
     (`stats.hydrated`, `stats.hydrationFallback`).

### Streaming Host Runtime (`crates/wodget-ssr/`) & Host Integration Hooks

`crates/wodget-ssr/` (`#![forbid(unsafe_code)]`) provides the reusable Rust
streaming host library and `wodget-ssr` loopback CLI server:

- **Program-agnostic C-ABI engines (`ActorEngine`, `BrokerEngine`)**: Fresh
  isolated per-request actor and `fetch_broker_wasm.wasm` instances with no
  shared cross-request heap state.
- **Strict read-only SSR effect classification & provider-neutral capabilities**:
  Immediately fulfills actor-authorized `history_watch`, `session_info`, and
  authorized read-only operations listed in `SsrHostContext::viewer_operations`;
  mediates read-only `OP_QUERY` routes through `fetch_broker_wasm.wasm` up to
  `ssr_deadline_ms` (cancelling timed-out or deferred queries in the broker and
  omitting them from replay) across three execution modes:
  - *Direct-broker legacy & `Transport::Neutral` queries*: Mediates through
    `BrokerEngine`, executes raw HTTP via `SsrTransport::execute_http` for
    neutral routes, enforces `measure_response_headers` (excluding `set-cookie`,
    default `max_response_headers = 1024`), Complete-profile neutral unbounded
    bodies (`response_bytes == 0`), and `evaluate_neutral_response` /
    `matches_neutral_completion`.
  - *Registered `trusted_host` capabilities (`SsrTrustedCapability`)*: Runs via
    `SsrCapabilityRegistry` with a single-use broker-mediated
    `SsrMediatedFetcher` enforcing `route.local_only` refusal, canonical
    request validation, request/response budgets, neutral response evaluation,
    and sticky budget/evaluator failures. Unregistered `trusted_host` routes
    defer cleanly to client hydration.
  - *Registered `confined_wasm` capabilities (`WasmCapabilityFactory`, built-in
    `InProcessGatewayCapability`)*: Validates authoritative manifest
    `source_digest` and `allowed_imports` pins fail-closed before instantiation,
    executes WASM Capability ABI v1 (`cap_init_plan`, `cap_start`,
    `cap_on_response`, unconditional `cap_dispose()` via RAII drop guard) with
    `BrokerEngine` mediation and neutral evaluator verification. Unregistered
    third-party `.wasm` capabilities defer cleanly to client hydration.
  - *Strict exclusions*: `direct_broker` `local_only` routes, streaming /
    `ndjson` / `stream_limits` routes, `OP_MUTATION`, `OP_STREAM`, timers, and
    browser-only host ops are strictly deferred to client hydration;
    `confined_adapter` and `OP_VIEW` are denied.
- **Chunked HTTP framing & headers**: Validates routes before flushing headers
  (`404` on unknown routes), streams Chunk 1 (`<head>` + preloads +
  `stream-swap.mjs` + inline manifest + initial actor shells), flushes Chunk
  2..N (`<template data-wodget-swap>` + `<script type="application/json" data-wodget-replay>`),
  and sends `Transfer-Encoding: chunked`, `Cache-Control: private, no-store`,
  and strict validated `Content-Security-Policy` matching `index.html`.
- **Host-neutral integration hooks (`SsrHostContext`, `SsrTransport`, `SsrCapabilityRegistry`)**:
  - `SsrTransport` plugs into any host's viewer-authenticated backend/gateway
    client (`execute_query` and raw-HTTP `execute_http`, preserving server-side
    authorization and structured refusals).
  - `SsrCapabilityRegistry` registers `trusted_host` and `confined_wasm`
    (including `InProcessGatewayCapability`) handlers on `SsrRequest` and
    `SsrServerOptions`, while leaving unregistered capabilities to defer cleanly.
  - `SsrHostContext` propagates `viewer_json`, explicit `viewer_operations`,
    same-origin `forward_headers`, and validated `<html data-*>` attributes
    (`html_data_attrs`, e.g., host session-binding tokens, while rejecting
    reserved `data-wodget-*`, `data-app-base`, and `data-ready` attributes).
  - Immutable bundle publications gate streaming rollout per published version
    while older retained CSR publications continue mounting unchanged.

### `pn3.ssr.wasm.confined.v1` Conceptual Boundary & Unproved Premises (`S-A1..S-A4`)

When a streaming host serves a `pn3.embed.wasm.confined.v1` bundle over Option A
HTML streaming, the server-side streaming boundary (`pn3.ssr.wasm.confined.v1`,
C1 conceptual classification extending `W-A1..W-A4`) depends on four additional
explicit, unproved server-host premises:

| Premise | Statement | Evidence / Limitation |
|---|---|---|
| **S-A1** | The SSR host instantiates fresh, isolated actor and broker instances per HTTP request (zero cross-request linear memory or state sharing) and enforces CPU, memory, and `ssr_deadline_ms` bounds. | Per-request `InProcessActorEngine`/`InProcessBrokerEngine` construction and deadline tests; host runtime/Wasmtime isolation is not proved. |
| **S-A2** | The SSR host enforces strict read-only effect classification, validates authoritative manifest `source_digest`/`allowed_imports` pins before instantiating registered `confined_wasm` capabilities (calling `cap_dispose()` on every exit path), mediates every upstream `OP_QUERY` (direct-broker, `trusted_host`, and `confined_wasm`) through `fetch_broker_wasm.wasm` with neutral response evaluation and byte/header budgets, cancels timed-out or deferred queries in the broker, and never dispatches `OP_MUTATION`, `OP_STREAM`, `confined_adapter`, or browser-only host ops during SSR `GET`. | Deterministic negative controls (zero SSR mutations/streams, broker SSRF & single-use denial, digest/import pin rejection, sticky budget/evaluator overrides, timeout cancellation, `cap_dispose()` spy); host classifier refinement is not proved. |
| **S-A3** | The SSR host authenticates the admitted bundle, escapes all embedded JSON (`data-wodget-manifest`, `data-wodget-replay`) against `</script>` breakout, emits zero inline `<script>` and zero HTML `style="..."`, enforces strict HTTP CSP (`script-src 'self' 'wasm-unsafe-eval'; style-src 'self'`), and sends `Cache-Control: private, no-store` on personalized HTML streams. | Unit and headless Chromium CSP/XSS/header tests; HTTP stack and browser HTML parser are not proved. |
| **S-A4** | `SsrTransport` and `SsrHostContext` propagate only authenticated viewer identity/session context for the active request, stamp accurate host-owned `<html data-*>` binding attributes, and upstream gateways/backends retain authoritative server-side authorization. | Host integration contract tests; external gateways, auth servers, and network layers remain outside Wodget's proof boundary. |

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
