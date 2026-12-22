# Wodget Boundary Contracts

This document records the standalone C1 compiler and runtime boundaries for
Wodget `0.1.0`. Outside the scoped Verus models in
`crates/flow-kernel-checked/` and `crates/fetch-boundary-checked/`
(`FG-01..04`, `FM-01..03`, and conditional `FM-JS` under unproved premises
`F-A1..F-A6`), repository contracts are C1 test evidence only and carry no
whole-compiler proof or noninterference claim.

## Core compiler and policy boundary

- **Deterministic admission:** Parsing, module linking, type checking, policy
  admission, asset validation, and flow-contract analysis are pure Rust passes
  with no network or browser IO. The CLI and Rust compiler default to no
  separate cap on computed fields per actor, computed dependency chains,
  or per-owner and aggregate IR metadata. Positive `actor_derives`,
  `derive_depth`, `metadata_work` and `metadata_total_work` settings enable
  independent caps. Zero clears each one. Cycle checks, combined evaluation
  depth, source and expansion budgets, flow analysis and runtime value limits
  remain in force. See [compiler limits](compiler-limits.md).
- **Local-only SVG presentation (`B11`/`B13`):** Template admission
  (`src/backends/web/admission.rs`, `src/backends/web/native.rs`) admits safe
  SVG presentation elements (`ellipse`, `tspan`, `defs`, `linearGradient`,
  `radialGradient`, `stop`, `clipPath`, `marker`) under closed structural rules
  (no events or focus attributes on `defs` descendants or `tspan`, 2..=64
  statically bounded stops per gradient, `tspan` nesting depth <= 4;
  `<foreignObject>`, `<script>`, `<style>`, `<animate*>`, `<set>`, `<image>`,
  `<use>`, `<filter>`, `<fe*>`, and `xlink:href` remain unconditionally
  rejected). Static `url(#id)` references (`fill`/`stroke` ->
  `linearGradient`/`radialGradient`, `clip-path` -> `clipPath`,
  `marker-start`/`marker-mid`/`marker-end` -> `marker`) are checked within the
  owning actor and lexical scope (`DOM_REFERENCE`) and rewritten with
  actor+scope `localId` scoping in Classic (`src/backends/web/dom.rs`) and WASM
  (`crates/actor-wasm-runtime/src/vdom.rs`). Dynamic SVG attributes (`d`,
  `points`, `viewBox`, strict local `paint()` on `fill`/`stroke`/`stop-color`
  with dynamic `url(...)` forbidden, bounded `transform` <= 8 ops,
  `stroke-dasharray` <= 32 finite non-negative numbers or `none`, closed enums,
  and finite/range-checked numeric attributes) are validated fail-closed
  (`VALUE_REJECTED`) before DOM mutation in both Classic
  (`src/backends/web/patch.rs`) and WASM. Local-only SVG CSS presentation
  properties and signed bounded `@parameter` offsets carry zero URL grammar or
  external-resource authority (C1 test evidence only).
- **Explicit capability authority:** Every actor declares the capabilities it
  uses and the shared stores it reads; policy files separately approve actor
  grants, operation bindings, and host adapters. Unknown host adapters,
  unapproved capabilities, and undeclared reads fail closed before emission.
- **Flow contracts (`flow.contract.json`):** Optional rules prohibit selected
  sources (user input sites or capability results) from reaching selected sinks
  (capability arguments or compiler-owned host effects). No flow check runs
  unless a flow contract is supplied. `flow-contract.evidence.json` records
  contract identity and `not_requested` or `checked` status.
- **Pinned third-party runtime:** Emitted web bundles include the pinned SES
  `2.3.0` runtime (`vendor/ses-2.3.0.umd.min.js`) and its upstream license
  notices unchanged.
- **Feature-gated target emission:** Actor `view` and `inspect` paths evaluate a
  single shared slot program parameterized by laziness, and optional web runtime
  subsystems (document value store/services, document reader, document editor,
  drag engine, canvas/timer host adapters, and `web-uix-1` ARIA tables) emit
  only when admitted by `Checked`, falling back to fail-closed stubs otherwise.
- **Reachable runtime schemas and interned type descriptors:** Compile-time
  checking retains every declared record, union, and scalar in `Checked`, while
  emitted `program` metadata prunes unreachable imported module (`M$...`)
  schemas and actor code interns repeated structured type descriptors into
  frozen `$t` tables.
- **Call-by-value `Let` parameter binding:** Pure `fn` arguments referenced
  multiple times on non-trivial expressions bind once through `ExprKind::Let`
  (selecting IR 54/55 when present), preserving exact per-field and control
  flow-contract precision without exponential expression-tree cloning.
- **Shared multi-call pure function emission:** Acyclic pure `fn` definitions
  (excluding reference, anchor, and formatting-option types; helper calls
  inside formatting option constructors, formatting builtins, and
  formatting-sensitive wrapper parameters always inline during both planning
  and resolution so known primitive constants stay visible to formatting
  validation while unrelated wrapper arguments retain normal sharing and `Let`
  binding) are selected per actor over reachable bodies only, charging only
  marginal inlining bytes (so identity helpers always stay inline), reassessing
  candidate helpers against the call sites that survive after callers are
  shared, and sharing only when savings beat inline body, call-site, table,
  and wrapper overhead (or keep diamond call graphs compact). The planner counts
  prop defaults only at mounts that omit the prop. It follows selected fills
  through forwarded slots and combines repeated call counts for mounts with
  equivalent formatting demand. Formatting analysis and its pending planner
  work use the compiler's per-owner and aggregate composition limits. Distinct
  per-actor callee-sharing combinations (including shared callees reachable
  through inlined helpers) lower to deduplicated `ir.functions` variants, each
  charging its aggregate compiler budget on first construction, so one actor's
  sharing choices never alter another actor's nested shared-call count. Unused components are type-checked with compile-only
  sharing so deep helper graphs stay bounded, while serialized `ir.components`
  transitively prunes any unused component that references compile-only
  helpers or another pruned component so every retained `Scope.definition` and
  `UserCall` resolves. Selected live functions lower into `ir.functions` and
  `ExprKind::UserCall` (selecting IR 56/57 when present) and emit once per
  referencing actor in a hardened `$fn` table. The dedicated `function_steps`
  runtime limit (default `100000`, independent of `fold_steps`) bounds shared
  calls across one top-level expression evaluation that can reach a shared
  call (directly or via a derived value: a leaf view/inspect slot, branch/loop
  header, derived definition, event/activation/event-policy evaluator,
  resource guard/input, interaction guard, or action statement expression) via
  `$run`, resetting on normal return or thrown error so the next independent
  evaluation starts with a fresh budget while unrelated expressions omit
  `$run`. Flow-contract lowering evaluates shared bodies with per-call-site
  symbolic arguments.
- **Deterministic Tier 1–3 type conversions (Option C — Hybrid):** Pure,
  deterministic conversions between native primitives (`number`, `text`, `bool`)
  and external/wire named scalars (`integer`, `decimal`, `date`, `instant`,
  bounded `text`, `enum`, `uuid`, `json`) share one reference specification in
  `src/values/convert.rs` with zero IO, locale, or ambient clock access:
  - *Lossless vs. explicit lossy/rounded semantics:* `number(x)` is infallible
    only for `integer` scalars with `bits <= 32` or scale-0 `decimal` scalars
    with `precision <= 15` (plus identity `number(n)` and strict JSON-number
    parsing `number(text) -> option<number>`). Wide integers (such as 64-bit)
    and scaled/wide decimals require `exact_number(x) -> option<number>` (exact
    IEEE-754 binary64 safe-integer bound `|n| <= 2^53 - 1` for integers and
    integer-valued decimals, and exact dyadic rational representability for
    fractional decimals) or `approx_number(x) -> number`
    (round-to-nearest-even, requiring decimal `precision - scale <= 308` at
    compile time so every admitted value is strictly below `f64::MAX` and
    guaranteed finite). Integer/decimal narrowing, `number -> decimal`, and
    decimal rescaling require explicit `Rounding` (`half_even`, `half_up`,
    `down`, `exact`) via associated calls (`Dec::from_number`, `Dec::rescale`,
    `Int::from_decimal`). Tier 2 adds lenient human-input parsing (`Int::parse`,
    `Dec::parse`, `Dec::parse_rounded`), `to_fixed`, `web-uix-1`
    `format_number`, safe bounded text narrowing `try_text` (`option<text>`
    against `text_bytes()`), `epoch_ms` / `Instant::from_epoch_ms`, UTC and
    zone-aware date/instant conversions (`Date::from_instant_utc`,
    `Instant::from_date_utc`, and `web-uix-1`
    `Date::from_instant(ts, zone) -> option<Date>` /
    `Instant::from_date(d, zone) -> option<Instant>`, where fixed offsets
    `"utc"` and `[+-]HH:MM` operate across the full `0001..=9999` calendar
    range and return `null` on year `0000`/`10000` overflow, while IANA policy
    zones operate over the pinned `1900-01-01..2101-01-01` transition window,
    returning `null` outside that window or on DST midnight gaps and resolving
    DST fall-back overlaps to the earlier UTC instant), and `date_parts` /
    `Date::from_parts`. Tier 3 adds radix (`2`, `8`, `10`, `16`) integer
    parsing/formatting, Unicode scalar `code_point_at` / `from_code_point`
    (rejecting surrogates), and JSON-wire-subset `decode_json::<T>` /
    `Json::encode` (always enforcing bounded wire limits even under
    `ValueProfile::Complete`). Both JSON codecs admit only the **JSON-wire subset**
    (closed wire primitives, non-table named scalars, lists, options, records,
    unions, and patches) and exclude `Zone`, `CurrencyCode`, `Document`,
    `DocText`, `DocumentValue`, `Anchor`, `ElementRef`, `Asset`,
    `Form`/`Submission`/`Issue`/`Flags`, `Outcome`/`Snapshot`/`QueryEntry`,
    and top-level `option<T>` on `decode_json::<T>`. Abstract generic
    `T: Wire` parameters are checked against the JSON-wire subset at
    monomorphization, rejecting valid `Wire` types outside the JSON-wire
    subset (such as `document` or `outcome<T>`) at instantiation.
  - *Non-reserving fallback built-in precedence:* New conversion free-function
    names (`exact_number`, `approx_number`, `trunc`, `to_fixed`,
    `format_number`, `try_text`, `epoch_ms`, `date_parts`, `format_radix`,
    `code_point_at`, `from_code_point`, `decode_json`) are not reserved, so
    author-declared `fn` definitions keep precedence. `DateParts`
    (`{year, month, day, weekday: number}`) is a non-reserving fallback built-in
    record (materialized in `Checked.schemas` only when referenced and not
    shadowed by an author type), and `Rounding` is a non-reserving fallback
    built-in scalar in `web-legacy` (complementing its UIX-13 definition in
    `web-uix-1`).
  - *Version gating and schema retention:* Emitted IR selects
    `CONVERSION_SCHEMA_VERSION` (`58`) or `PN_CONVERSION_SCHEMA_VERSION` (`59`)
    (`src/language/ir.rs`, `src/language/check.rs`) only when a Tier 1–3
    conversion call is present, keeping prior schema versions unchanged
    otherwise; reachable runtime schema selection
    (`src/backends/web/runtime_schemas.rs`) retains imported target scalars and
    legacy fallback `Rounding` referenced by conversion calls. On the WASM
    target, `src/backends/wasm/ir_encode.rs` upgrades `app.wir` to `WIR1` v9
    (`WIR_CONV_VERSION = 9`) with trailing `type_table` (deduplicated
    `TypeSpec` schemas with `TypeSpec::Ref` tag `14` for shared DAGs and
    `$decode_json:<idx>` / `$encode_json:<idx>:<scalar>`) and pinned
    `zone_tables` (including `[start, end)` UTC validity bounds for zoned
    conversions and TZ formatting) whenever JSON codecs, named `policy.zones`
    tables, or shared-DAG operation schemas needing reference encoding are
    present; ordinary apps without JSON codecs or named zones remain
    byte-identical `WIR1` v7/v8 binaries. `crates/actor-wasm-runtime/src/ir_bin.rs` retains full backwards
    compatibility for `WIR1` v1..v8 binaries.
  - *Dual WASM / Classic JS parity and C1 scope:* Both the WebAssembly actor VM
    (`crates/actor-wasm-runtime/src/{value.rs,vm.rs}`) and the Classic JS + SES
    runtime (`src/backends/web/javascript.rs`, `src/values/javascript.rs`,
    `src/values/formatting/javascript.rs`, `src/runtime/authority.rs`) implement
    identical deterministic semantics under `LAB-049`. All conversion contracts
    are C1 test evidence only and carry no formal proof or noninterference
    claim.

## Provider-neutral targets (`pn2`)

Provider-neutral emission (`providers-compile --experimental`) separates
application compilation from host-supplied or bundled provider implementations:

- **`embed`:** Emits a generic ES module (`app.mjs`), stylesheet, requirements,
  and pinned SES runtime for hosts that supply runtime or bundled providers
  through `mount(root, environment)`.
- **`shared_document`:** Applies shared-document admission before emission
  (including denying `print_page` because a mounted root does not own the
  surrounding document) while preserving the generic `pn2` module ABI.
- **`embed_static`:** Applies shared-document admission and rejects confined
  adapters before material acquisition, emitting static checked actors without
  dynamic evaluation.

### IFC-PN-EXEC: neutral static shared-document profile

The provider ABI is `pn2` and the static execution profile is
`pn2.embed.static.v1`. `pn2` requires the `custody` member on provider
configurations (whose only accepted value is `"browser"`). `pn1` documents are
rejected with a version error.

The `embed_static` build target admits checked neutral actors with runtime or
bundled `trusted_host` providers and rejects `confined_adapter` bindings before
material IO. Emission produces static actor and bundled factory code with no
dynamic actor/provider evaluator; trusted host code is not confined. An
`execution.profile.json` artifact identifies `pn2.embed.static.v1`, which hosts
must authenticate alongside the complete bundle before mounting.

## First-class WebAssembly target (`pn3.embed.wasm.confined.v1`)

The WebAssembly backend (`compile-wasm`, `compile-wasm-embed`, `--target=wasm`,
`--target=wasm providers-compile`, `src/backends/wasm/`) compiles checked Wodget
programs directly into deterministic `WIR1` v5 binary IR (`app.wir`, with
`StringTable` interning and checked per-operation output/stream-item `TypeSpec`
schemas), compiled styles (`app.css`), bundled binary image/font assets (hashed
in `manifest.json`), a modular tree-shaken ES module DOM shell (`dom-shell.mjs`),
`manifest.json`, `flow-contract.evidence.json`, and an optional standalone
`index.html` with CSP `script-src 'self' 'wasm-unsafe-eval'`, emitting **zero**
`app.js` and **zero** `ses.js` (`compile-wasm-embed` enforces shared-document
admission, including denying `print_page`):

- **WASM linear-memory planes & single-mount multi-actor boundary:** All actors
  in a single mount currently run inside **one shared
  `actor_wasm_runtime_core.wasm` / `actor_wasm_runtime.wasm` VM instance**
  (`418,449 B` core / `634,512 B` full with pure-Rust `doc_engine`,
  `#[forbid(unsafe_code)]` core, C1 unproved) interpreting `app.wir` bytecode
  with only no-op WASI preview1 shims and zero `fetch`/DOM/`window` imports.
  The WASM linear-memory isolation boundary separates **Actor VM <-> Fetch
  Broker WASM (`fetch_broker_wasm.wasm`, `65,093 B`) <-> Confined Capability
  WASM (`gateway_capability_wasm.wasm`, `74,565 B`, fresh per-invocation WASM
  instance)**. Actor-to-actor isolation within a single mount relies on the
  Rust interpreter's per-actor state/scope tables plus **per-actor broker
  grants** (`actor_id = actor_idx + 1`, with actor-declared `uses` separated
  from operator-approved grants in `fetch_broker_wasm.wasm`, compiled from the
  unmodified Verus-verified `O(1)` `Machine::step` in
  `crates/fetch-boundary-checked/`, where `FM-01..03` remain verified for the
  fetch reference machine). `WasmManifest` always serializes `broker_declared`,
  `broker_approved`, and `actor_grants` (preserving explicitly empty grant
  arrays at `mount()` without falling back to `routes[].grant`).
- **Hardened transport, broker lifecycle, Wire/Neutral lowering, actor-scoped host ops, and runtime settlement:**
  `manifest.origins` assigns distinct `origin_id >= 2` entries to approved
  third-party origins (`ORIGIN_SAME = 1`, `ORIGIN_NONE = 0` fail-closed
  sentinel), while local-only exports without transport ports receive
  `unissuable_local_plan` (`local_only: true`, zero transport authority).
  `dom-shell.mjs` builds one canonical request with a validated absolute
  `parsed.href` per call (rejecting scheme-relative `//` URLs, numeric method
  codes only, 2-field name + value binding on both `CHANNEL_QUERY` — deriving
  Wire query `required` from actual checked Wire input field types
  (`!matches!(field_ty, Type::Option(_))`), using printable-ASCII `-`/`=`
  presence tags for `option<T>` Wire query params vs. `required: true` for
  non-optional Wire and neutral query keys that reject missing/`null` before
  broker `Issue` and preserve empty `""` as `?q=` — and `CHANNEL_HEADER`,
  transport-accurate request/response budgets (`checkRequestByteBudget`: neutral
  charges serialized absolute URL + headers + body with the 65,536-byte URL
  ceiling and revision-2 buffered uncapped `request_bytes: 0` /
  `response_bytes: 0` with broker `Plan.request_bytes = u32::MAX`, while Wire
  charges relative `pathname + search` + body against `route.request_bytes`
  with the 8,192-byte URL ceiling and adds only deterministic
  optional-query/fixed-header broker-field overhead to `Plan.request_bytes`),
  `deadline_ms` abort timers, neutral response header count
  (`max_response_headers` / 1024, skipping `set-cookie`) and header+body
  `response_bytes` accounting (`measureResponseHeaders`, subtracting header
  bytes from remaining body bytes across buffered and streaming neutral reads
  while keeping Wire `response_bytes` body-only), split `stream_limits`
  (`staging_bytes` -> `STREAM_STAGING_EXCEEDED`, splitting native chunks
  `<= staging_bytes` into `<= max_chunk_bytes` slices counted against
  `max_chunks`, plus optional contract `max_items` and `max_bytes`, enforced on
  2xx WASM streams, non-2xx neutral stream responses, non-stream actor ops over
  streaming HTTP transports, and trusted-host JS stream routes via
  `readBoundedStreamBytes` before receipt evaluation; separating actor stream
  delivery (`ef.opKind === 2`, deriving `RouteRule.kind` strictly from actor op
  kind and requiring `cap_on_chunk` before `cap_start`, `brokerIssue`, and
  `baseFetch`) from streaming HTTP transport bounds on `query`/`mutation`
  operations (requiring `cap_on_response` or `cap_on_chunk` before dispatch,
  never calling `brokerDeliver`/`deliverJson` mid-stream, and validating the
  single post-EOF decoded result against `evaluateNeutralResponse(..., 'ok' |
  'failed', ...)` before `brokerReturn` + `deliverJson`)), browser
  `readerDone === true` EOF verification
  (rejecting early capability `eof` with unread trailing bytes), and
  `redirect: 'error'` on every fetch path), lowers full Wire plans (path
  `{param}` substitution with traversal rejection and dynamic path/query
  `max_bytes` bounded by `request_bytes.min(8192)` rather than 256 bytes, query
  mappings, body projection/`changes`, Wire v2 response receipts delivered raw
  through `actor_deliver_tagged_response` without JS `JSON.parse`/`JSON.stringify`,
  bodyless `GET`) and verified `CheckedPlan::digest()` `Transport::Neutral`
  plans (rejecting plans requiring host-supplied `credential_headers` at compile
  time with `WASM_UNSUPPORTED_CREDENTIAL_HEADERS`, bounding dynamic path
  segments by `provider_path_value_bytes()` (`4096`, i.e., `request_bytes.min(4096)`
  or `4096` when rev-2 uncapped) while keeping the 65,536-byte whole-URL ceiling
  enforced separately in `checkRequestByteBudget`, and
  including lowered `neutral_responses` evaluators that require an explicit
  typed failure completion before settling any `not_applied` refusal —
  running `cap_on_response` first on WASM buffered and non-2xx stream
  responses, failing closed immediately when a stream capability omits
  `cap_on_response` rather than synthesizing `httpRefusalCode`, rejecting
  malformed/codeless `rc = 3` payloads via `decodeStrictCapFailure` with no
  `'unavailable'` fallback, and requiring an explicit non-null matching
  `err.code` on trusted-host JS exceptions so codeless throws retain
  `Outcome::Unknown` on dispatched mutations — and verify stream EOF
  `body_sha256`/`end` rules over complete browser-EOF bytes before
  `brokerReturn`/`completeStream`,
  `--provider-plan` CLI flag; `--flow-contract` fails closed on `--target=wasm
  providers-compile`), issues synchronous idempotent broker `Cancel` on
  `ef.k === 2` and `unmount()`, invokes broker `Dispose` (`Owner::Host`,
  `CMD_DISPOSE = 7`) on `unmount()`, and guards every post-`await`
  `Issue`/`Deliver`/`Return` with `isEffectLive`, scopes document links, DOM
  `external_open` `href` validation (`actor_host_ops`, fail-closed
  `nodeActorIdx`, end-of-frame flush after `InsertChild` attachment), and
  preferences (`actor_names` + `max_bytes` enforcement) per actor, settles
  dispatched mutation failures, deadline aborts, post-dispatch
  `WASM_BROKER_DENIED` replay errors in trusted-host JS, unmatched/`indeterminate`
  neutral evaluator responses, and malformed/wrong-schema/duplicate-key success
  bodies without explicit refusal evidence as `Outcome::Unknown`
  (`unknown_completion`), checks non-zero
  `actor_deliver_response`/`actor_deliver_tagged_response`/`actor_deliver_error`
  return codes with `.catch()` guards on every async effect, and resolves
  relative bundle/runtime/capability URLs via `assetBase`. `actor-wasm-runtime`
  enforces `WIR1` v5 output schemas (including exact 64-bit raw JSON integer
  validation for `Scalar::Integer` without `f64` rounding, duplicate-key and
  trailing-token rejection, pre-parse effect removal without stranding, and
  `Outcome::Unknown` on corrupt dispatched-mutation success bodies) and
  per-scope generation unmount cancellation; `fetch-broker-wasm` supports
  unlimited live sessions up to `u32::MAX` `step_count`; `wodget serve`
  (`src/server.rs`, `tests/wasm_serve.rs`) serves standalone WASM bundles under
  a strict path allowlist and validated HTTP `Content-Security-Policy`
  (`script-src 'self' 'wasm-unsafe-eval'`, validated `manifest.origins` in
  `connect-src`, and validated `manifest.img_origins` in `img-src`).
- **28/28 host-adapter, asset, and NDJSON streaming parity:** `dom-shell.mjs`
  implements all 28 `HostAdapter` surfaces (including activation-gated
  `clipboard_write` and `print_page`, actor-scoped `external_open` and
  `preference_read`/`preference_write` with `max_bytes`, `visibility`, `range`
  snapping, actor-scoped document reader/editor DOM bridges, Kanban
  drag-and-drop, and confined `canvas_points`/`force_graph`/`tile_map` `B19`
  view adapters, where `tile_map` constructs slippy-tile URLs exclusively from
  policy-owned `tile_origin` and `tile_path_template` with integer-clamped
  `{z}`/`{x}`/`{y}` coordinates and tight CSP `img-src` scoping across Classic
  Web and WASM), resolves bundled binary image and `@font-face` assets
  recorded in `manifest.json`, and delivers incremental NDJSON `Kind::Stream`
  responses (`ndjson: true` routes) with chunked `cap_on_chunk` transport,
  split `stream_limits` (`staging_bytes` enforcement + `<= max_chunk_bytes`
  native chunk splitting counted against `max_chunks`, plus optional `max_items`
  and `max_bytes`), browser-EOF (`readerDone === true`) + stream EOF
  `body_sha256`/`end` verification, and actor stream EOF signaling (C1 test
  evidence in `tests/wasm_parity.rs`, `tests/wasm_target.rs`, and
  `tests/tile_map.rs` under `LAB-048`).
- WASM application value policy is selected at compilation and carried by WIR and the
  approved manifest. Bounded programs and historical WIR retain their original VM limits.
  Complete actors accept whole application JSON values through ordinary and tagged response
  delivery and value-bearing events. Collection operations preserve complete lists subject
  to explicit program and execution limits. Both profiles retain type and authority checks.
- TrustedHost JS results from buffered neutral routes with revision-2 unlimited response bytes
  are inspected in broker-sized batches. The actor receives the entire data-only snapshot after
  every batch succeeds. An invalid member in a later batch rejects the entire result, and a
  dispatched mutation without proven refusal stays unknown. Without an explicit complete application profile, bounded and streaming routes retain
  their return limits. The actor's WIR schema and VM resource limits still apply.
- **`Trust::ConfinedWasm` and dual injected capabilities:** Provider-neutral
  admission (`compile_wasm_neutral` / `--target=wasm providers-compile`) admits
  `trust: "confined_wasm"` bindings with mandatory 64-hex `source_digest`
  (SHA-256 of `.wasm` bytes), optional `allowed_imports` allowlists (rejected on
  non-WASM bindings), and verified `CheckedPlan::digest()` transport plans
  through the unmodified verified `effect_plan::check_plan`, while rejecting
  `Trust::ConfinedAdapter` at compile time (`WASM_UNSUPPORTED_TRUST`). At
  runtime `dom-shell.mjs` preloads and authenticates all URL-backed and
  in-memory WASM capabilities during `mount()` (`preloadWasmCapabilities()`)
  before `actor_mount` executes (zero actor-triggered module fetches;
  unpreloaded URL-backed invocations fail closed with `CAP_NOT_PRELOADED`),
  enforces manifest trust-kind dispatch (`confined_wasm` fails closed without
  direct-fetch or JS fallback when missing or wrong-kind; `confined_adapter`
  fails closed without invoking `create(ctx)`) and authoritative manifest
  `source_digest` (required for `confined_wasm`) and `allowed_imports` pins over
  injected WASM capability specs (failing closed on conflict or pin widening),
  snapshots caller-owned `spec.bytes` via `rawBytes.slice()` before async
  SHA-256 and `WebAssembly.compile` in `verifyWasmCapability` to eliminate
  TOCTOU mutation, instantiates a fresh per-invocation WASM instance
  (State-Machine ABI v1 such as `crates/gateway-capability-wasm/`), and also
  supports host-trusted injected JS capabilities (`kind: "js"`, deeply frozen
  args, one-shot brokered `ctx.transport.fetch`, and `broker_check_data` return
  checks).
- **Closed applicability, expanded 330-pin source inventory, and claim hygiene:**
  `build_manifest_checked` classifies every WASM bundle's `fetch_profile` via
  `fetch_profile::build_wasm_report` / `classify_wasm_checked` against the
  330-pin `verification/actor-fetch/runtime-sources.json` inventory covering
  `src/**`, `crates/{flow-kernel-checked,fetch-boundary-checked}/{src/**,Cargo.toml,Cargo.lock}`,
  `crates/{actor-wasm-runtime,fetch-broker-wasm,gateway-capability-wasm}/{src/**,Cargo.toml,Cargo.lock}`,
  root manifests/toolchain, and pinned `vendor/ses-2.3.0.umd.min.js` +
  `vendor/SES-LICENSE` (reporting `incomplete` with `source_inventory` when any
  compiler or WASM runtime crate pin is missing or stale). Pure
  `confined_wasm` (or zero-external-provider) WASM bundles with fetch-free host
  adapters, no legacy transports, and current source pins classify as
  `applicable_conditional` under `pn3.embed.wasm.confined.v1`
  (`ses_required: false`), conditional on explicit unproved premises
  `W-A1..W-A4` (analogous to `F-A1..F-A6` for SES). Mixing `trusted_host` JS
  capabilities classifies honestly as `ineligible` (`trusted_provider`) for
  unconditional fetch-impossibility; `confined_adapter` in WASM or
  `confined_wasm` in SES classifies as `ineligible` (`incompatible_trust`). No
  whole-compiler, IR-lowering, JS-refinement, noninterference, or
  production-security claim follows from this target; `FM-01..03` remain for the
  reference machine; backends always retain server-side authorization.

- **Option A HTML streaming & in-place hydration (Option B-ready, C1 test evidence only):**
  All SSR HTML serialization, streaming swapper, hydration, and server host
  runtime boundaries below are **C1 test evidence only** (`LAB-050`) and carry
  **no** formal proof, IR-lowering, JS-refinement, noninterference, or
  production-security claim; scoped Verus verification remains strictly limited
  to `FG-01..04` (`crates/flow-kernel-checked/`) and `FM-01..03`
  (`crates/fetch-boundary-checked/`).
  - *CLI `--enable-ssr` and emitted bundle artifacts (`src/main.rs`,
    `src/backends/wasm/{bundle,manifest,dom_shell}.rs`):* `--enable-ssr` applies
    exclusively to WASM compile commands (`compile-wasm`, `compile-wasm-embed`,
    `--target=wasm compile`, `--target=wasm compile-web`,
    `--target=wasm providers-compile`) and fails closed on non-WASM commands,
    `providers-compile --experimental`, or duplicate flags. All standalone WASM
    `index.html` bundles (both CSR and `--enable-ssr`) emit
    `<link rel="modulepreload">` for `dom-shell.mjs` and
    `<link rel="preload" as="fetch" crossorigin>` for `app.wir` (when present)
    while preserving zero `app.js`/`ses.js` and strict CSP
    (`script-src 'self' 'wasm-unsafe-eval'; style-src 'self'`). When
    `--enable-ssr` is enabled, the compiler additionally emits `stream-swap.mjs`
    (hashed with SHA-256 in `manifest.artifacts` and referenced by
    `manifest.runtime.stream_swap`) and sets
    `manifest.dom_shell_features.has_hydration = true`. Default CSR builds omit
    `stream-swap.mjs` and keep `has_hydration: false`. Emitted WASM shell
    JavaScript (`dom-shell.mjs` and, when `--enable-ssr` is set,
    `stream-swap.mjs`) is deterministically minified by default with Oxc when
    built with the default `minify-js` Cargo feature (`--minify-js`, on by
    default; `--no-minify-js` emits readable unminified output for debugging);
    both flags apply exclusively to WASM compile commands and fail closed on
    conflicts, duplicates, non-WASM targets, or explicit `--minify-js` when the
    `minify-js` feature is disabled.
  - *`SSR-HTML-v1`, `WSRM`, and `WFRM` bind opcodes (`crates/actor-wasm-runtime/`):*
    The `#[forbid(unsafe_code)]` actor core exports
    `actor_capabilities_flags() -> u32` (`CAP_NEEDS_WIR = 1`,
    `CAP_SSR_HTML = 2`, `CAP_HYDRATE = 4`), `actor_set_ssr_context`,
    `actor_mount_ssr`, `actor_hydrate_prepare`, and `actor_hydrate` while
    retaining full v1 ABI compatibility. `SSR-HTML-v1` (`ssr.rs`) renders
    HTML5/SVG through a pure `HtmlWriter` decoupled from `VdomEngine` internals
    with strict HTML5 text/attribute escaping, closed void-element handling, SVG
    tag/attribute preservation, `SsrContext`-driven asset `img src` and
    canonical `route:*` `href` formatting, fail-closed `external:*` `href`
    validation (preserving approved `https://` hosts and omitting disallowed or
    invalid `href`s), zero HTML `style="..."` attributes (maintaining strict
    `style-src 'self'`; dynamic `style:--*` variables apply via CSSOM during
    hydration), omission of `native:*` attributes, per-actor slots
    (`data-wodget-slot="a{idx}"`), and deterministic hydration markers
    (`<!--wt-->` between adjacent non-empty text siblings and `<!--wte-->` for
    empty text nodes). SSR responses encode into `WSRM` frames
    (`SSR_FRAME_MAGIC = 0x5753_524D`: `chunks`, `effects`, `telemetry`).
    Hydration emits `WFRM` bind opcodes `OP_BIND_ROOT` (`0x0E`) and
    `OP_BIND_NODE` (`0x0F`, kinds `BIND_ELEMENT = 0`, `BIND_SVG = 1`,
    `BIND_TEXT = 2`, `BIND_EMPTY_TEXT = 3` replacing `<!--wte-->` in-place)
    followed by hydration-only `SetAttr`/`SetProp`/`SetEventListener`/
    `SyncDialog`/`SyncPopover`/`FocusNode`/`SyncHost` patches.
  - *`stream-swap.mjs`, boundary replay, and mismatch fallback
    (`src/backends/wasm/dom_shell/{core,hydrate,stream_swap}.rs`,
    `src/server.rs`):* `stream-swap.mjs` is an external CSP-safe ES module
    (allowlisted by `src/server.rs`; zero inline `<script>`, zero
    `eval`/`Function`/`innerHTML`) that waits for closing
    `<meta data-wodget-swap-end="a{idx}">` sentinels emitted after each
    `<template data-wodget-swap="a{idx}">` (preventing partial-chunk swaps) and
    scopes swaps per `data-wodget-prefix` / `data-wodget-dom-prefix` into
    `[data-wodget-slot="a{idx}"]` via `replaceChildren(tpl.content)`.
    `dom-shell.mjs` reads URL-matched inline
    `<script type="application/json" data-wodget-manifest>` (escaped with
    `escape_json_for_html_script` to neutralize `<`, `>`, `&`, U+2028, U+2029,
    and skipped when a custom `hostEnv.transport.fetch` is injected), uses
    `WebAssembly.compileStreaming` with single-fetch fallback, preserves
    pre-hydration user input (`input`, `textarea`, `select`, radios) and focus
    edits, replays prefix-scoped `<script type="application/json" data-wodget-replay>`
    boundary deliveries through `actor_hydrate_prepare()` → `actor_deliver_response` /
    `actor_deliver_tagged_response` / `actor_deliver_error` → `actor_hydrate()`,
    and falls back cleanly to fresh CSR `actor_mount()` on any
    `HydrationMismatchError` (`stats.hydrated` / `stats.hydrationFallback`).
  - *Streaming host (`crates/wodget-ssr/`), read-only SSR effect classification,
    provider-neutral SSR capabilities, and host-neutral context hooks:*
    `crates/wodget-ssr/` (`#![forbid(unsafe_code)]`) defines byte-oriented C-ABI
    traits `ActorEngine` and `BrokerEngine` (instantiating fresh isolated
    per-request state), pluggable `SsrTransport` (supporting both high-level
    `execute_query` and raw-HTTP `execute_http`), `SsrCapabilityRegistry`
    (`SsrTrustedCapability`, `WasmCapabilityFactory`, and built-in
    `InProcessGatewayCapability` backed by `gateway-capability-wasm`), and
    `SsrHostContext` (`viewer_json`, explicit `viewer_operations`, validated
    `<html data-*>` `html_data_attrs` excluding reserved `data-wodget-*` /
    `data-app-base` / `data-ready` attributes, and `forward_headers` copied only
    to same-origin queries). SSR effect classification is strictly read-only:
    actor-authorized `history_watch`, `session_info`, and authorized read-only
    host-configured `viewer_operations` fulfill immediately; read-only `OP_QUERY`
    routes execute only through `fetch_broker_wasm.wasm` up to `ssr_deadline_ms`
    (cancelling timed-out or deferred queries in the broker and omitting them
    from replay):
    - Legacy JSON/Wire and `direct_broker` `Transport::Neutral` queries mediate
      through `BrokerEngine`, enforcing request/response header and body budgets
      (including Complete-profile neutral `response_bytes == 0` unbounded bodies
      with `max_response_headers` still enforced) and neutral response evaluator
      rules (`evaluate_neutral_response` / `matches_neutral_completion`).
    - Registered `trusted_host` capabilities run via `SsrTrustedCapability` with
      a single-use broker-mediated `SsrMediatedFetcher` (refusing `local_only`
      network fetch, enforcing request/response budgets, neutral evaluator rules,
      and sticky budget/evaluator failures); unregistered `trusted_host` routes
      defer cleanly.
    - Registered `confined_wasm` capabilities validate authoritative manifest
      `source_digest` and `allowed_imports` pins fail-closed before instantiation,
      run WASM Capability ABI v1 (`InProcessGatewayCapability` or custom
      `WasmCapabilityFactory`) with unconditional `cap_dispose()` on every exit
      path, mediate `STATUS_NEED_TRANSPORT` through `BrokerEngine` +
      `execute_http`, and verify `cap_on_response` completions against
      `route.neutral_responses`; unregistered third-party `.wasm` capabilities
      defer cleanly to client hydration.
    - `direct_broker` `local_only` routes, streaming/`ndjson`/`stream_limits`
      routes, `OP_MUTATION`, `OP_STREAM`, timers, and browser-only host ops are
      strictly deferred to client hydration (`confined_adapter` and `OP_VIEW` are
      denied) and never executed via SSR HTTP transport on SSR `GET`. Streamed
      HTTP responses validate routes before headers (`404` on unknown routes)
      and emit `Transfer-Encoding: chunked`, `Cache-Control: private, no-store`,
      strict `Content-Security-Policy`
      (`script-src 'self' 'wasm-unsafe-eval'; style-src 'self'`), zero inline
      `<script>`, and zero HTML `style="..."`.
  - *Option B AOT forward-compatibility precautions (`P1`–`P6`):*
    - **P1 (Program-agnostic WASM Actor ABI):** `actor_capabilities_flags()`
      (`CAP_NEEDS_WIR`, `CAP_SSR_HTML`, `CAP_HYDRATE`) and optional
      `manifest.runtime.wir: Option<String>` gate `app.wir` fetching and
      `actor_load_program` so future AOT `.wasm` apps omit `app.wir`
      (`CAP_NEEDS_WIR = 0`, `runtime.wir = None`).
    - **P2 (Interpreter-independent `SSR-HTML-v1`):** `HtmlWriter` and marker
      rules are decoupled from `VdomEngine` internals.
    - **P3 (Opaque `WFRM` hydration opcodes):** `dom-shell.mjs` binds DOM nodes
      via `OP_BIND_ROOT` / `OP_BIND_NODE` with zero knowledge of VM layout.
    - **P4 (Boundary replay instead of VM heap snapshots):** Hydration replays
      external boundary deliveries through `actor_deliver_*` (re-running
      `TypeSpec` validation) rather than snapshotting interpreter memory.
    - **P5 (Runtime-injected `SsrContext`):** Deployment paths, assets, route
      tables, and per-actor `external:*` host allowlists are injected at
      runtime via `actor_set_ssr_context`, keeping artifacts portable.
    - **P6 (Black-box C-ABI parity oracle tests):** SSR HTML, hydration `WFRM`,
      and Chromium E2E tests exercise the exported WASM C-ABI boundary directly
      so the suite serves as a differential oracle for Option B.

## Host and server duties

- Emitted bundles contain trusted compiler output and C1 test scope, not an
  arbitrary-JavaScript sandbox.
- External services and backends retain server-side authorization,
  authentication, session issuance, and input validation.
- See [the WebAssembly target guide](wasm-target.md),
  [provider-neutral building](provider-neutral-building.md),
  [actor/capability boundary inventory](actor-capability-boundary-inventory.md),
  [flow-contract analysis](flow-contract-analysis.md), and
  [the release ledger](releases/README.md) for detailed limits and verification
  scope.
