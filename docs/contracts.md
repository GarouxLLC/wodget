# Wodget Boundary Contracts

This document records the standalone C1 compiler and runtime boundaries for
Wodget `0.1.0`. Outside the scoped Verus authorization in `AGENTS.md`
(`FG-01..07` verified in `crates/flow-kernel-checked/`, `FM-01..05` verified in
`crates/fetch-boundary-checked/`, `FM-06..08` and `AI-02..06` verified in
`crates/actor-broker-checked/`, `FL-03` verified as `verified_shared_core` and
`FL-01`, `FL-02`, `FS-01` verified as `verified_reference_model` in
`crates/flow-lower-checked/` under unproved premises `L-A1..L-A3`, conditional
`FM-JS` under unproved premises `F-A1..F-A6`, and WASM/isolation/flow
guarantees conditional on unproved premises `W-A1..W-A5`), repository contracts
are C1 test evidence only and carry no whole-browser, whole-compiler, or
noninterference claim.

## Core compiler and policy boundary

- **T5–T7 paired transfer effects (B24).** [Execution and evidence](t5-t7-transfer.md)
  bind each physical step to one committed invocation. Preserve terminal
  evidence independently of rendering. Retire stale callbacks, grants,
  handles and URLs on cancellation, expiry or owner loss as applicable.
  Approve read, save and upload separately. Charge content provenance at
  read and check derived payload and control dependencies at each sink.
  Decode strict bounded UTF-8 in Rust. A trusted save activation permits a
  temporary plain-text download request only. The browser controls delivery.
  CLI and MCP review the same inputs without installing authority. Require
  matching helper, image, shell, profile and CSP on every projection path.
  Owner loss precedes author work. URL cleanup cannot consume another
  operation's reply or frame. Require a single terminal observation through
  recovery, including save requests. Bind save delivery to the original
  outcome type. Review browser-generated displays, announcements and
  cancellation dependencies. Reconcile actual File slots after every drop.

- **T4 provider interchange.** The [local provider tests](t4-provider-interchange.md)
  keep the Wodget source, policy and public result fixed. Bind each test
  deployment to its approved loopback origins. Independently check observed
  HTTP disclosures and original PDF bytes. Require the application session
  and parent authorization, signed storage writes with omitted credentials,
  and confirmation against a private create-only object. Keep the signing
  and storage dependencies in the test crate. Service behavior and browser
  evidence are limited to the named fixtures.

- **T3 binary transport.** Only an explicitly [paired network package](t3-transport.md)
  may issue a reviewed upload. Bind the selected file and approved argument
  projection to a committed action and one live broker ticket. Issue at most
  one File body. Validate private preparation replies in Rust, recheck expiry
  before use, discard storage replies and expose only the declared portable
  result or settled outcome. Keep destinations, credentials, headers and
  grants out of actor authority. Abort on retirement. No automatic retries.
  Browser enforcement and server authorization remain independent obligations.

- **T2 native selection.** The [reviewed picker](t2-selection.md) is
  available only on the explicitly paired native path. Bind the actor,
  current live button, gesture and exact policy before opening the input.
  The browser privately retains files. Rust admits bounded metadata,
  computes peak charges and checks live row identity at release. Commit
  the complete batch or preserve the prior generation. End pending
  selection on cancellation, dismissal, timeout or teardown. Acknowledge
  disposal after removing the physical reference. Grant no read, upload,
  save or server authority through selection alone. Bind static and dynamic
  disabled guards to both rendering and dispatch. Allow one release per
  keyed activation, bound to the chosen file. Complete mandatory transitions
  before observer callbacks. Reconcile controls with the committed keyed
  list and live registry, and compute replacement capacity including any
  outstanding physical drops. Pre-adoption gestures cannot be replayed.

- **T1.4 runtime handshake.** The [opt-in adapter](t1-runtime-handshake.md)
  lowers reviewed actions and text expressions into a pinned Rust program.
  The trusted bootstrap checks the CSP profile and loads the shell with
  integrity enforcement. The helper checks the program, owner, IR, plan,
  renderer and module pairing. Local values stay outside portable frames.
  Single-use acknowledgements gate candidate retention and segment release.
  Recovery and retirement preserve host evidence. Closing stops admission
  while bounded cleanup continues. The simulation path remains separate
  from native selection. General emission and provider IO remain disabled.

- **T1.3 transfer decisions.** The [pure broker](t1-transfer-lifecycle.md#rust-decision-interface)
  accepts typed host facts and immutable reviewed bindings. Picker delivery
  and execution commits are distinct barriers. One-use tickets govern each
  private step. The actor and mount share the same charged entries.
  Cancellation preserves evidence for possible writes. Release invalidates
  aliases immediately and retains the physical charge through disposal.
  Public counters are separate from private tickets. A matching partial
  render retires the owner even at expiry. Expected budget and liveness
  refusals settle only after the segment commits.
  Tests use synthetic facts and a command recorder. No runtime transport,
  host authentication, server authorization or proof is supplied here.

- **T1.2 transfer review.** The [non-emitting checker](t1-transfer-review.md)
  matches resolved operation signatures, local paths, picker delivery, actor
  grants and finite supplier steps. Each reviewed sink carries possible
  payload and control dependencies. The complete normalized plan and report
  must match the separately supplied operator approval. The checker cannot
  create an installed plan, transfer bytes or issue a runtime grant. It is
  independent of the existing flow contract and its scoped assurance work.
- **D1–D4 document review (B24–B26).** The [reference application](d3-viewer-prototype.md)
  runs on loopback with one synthetic principal. Only the journal publishes a
  verified revision or fences a replacement. Each delivery checks the document
  session and exact revision, including range requests. Sign-in rotates both
  cookies and invalidates cursors, mounts and retry tickets. Each retry names
  one predecessor revision. The demo worker adds same-origin credentials and
  the client session generation only on eight fixed JSON POST routes.
  Attachment and retry pages bind their pin requests to the page generation.
  Retirement aborts pending setup and closes the paired host before navigation.
  The attachment page checks its generation on return to the foreground and
  every three seconds via a same-origin session check. This also detects a
  sign-in that rotated the server session but never finished loading.
  The worker forwards prepare and confirm unchanged and signals a 401 to the client.
  The service checks current access again on mutation and delivery.
  The separately granted `document_preview` view sends two bounded identifiers
  to the approved PDF origin. Its input and control dependencies reach the
  `asset_request` sink. Each actor has its own Rust broker for one live frame
  and 64 reservations per mount. Only the live shell acknowledges a retained
  node. Connected moves preserve the browsing context or retire the frame
  before reinsertion. Web rollback requires the same template site, keyed
  ancestors, input and installation within the actor. A provisional deletion
  retains the accepted frame until the patch commits or rolls back. A viewer grants no
  authority to share data. The [handoff contract](../examples/document-review/handoff.flow.json)
  tracks the studio input through the write to `workspace.packet` and the
  audit actor's dispatch argument. It forbids private notes reaching dispatch.
  Navigation reports requested or unavailable. Rendering, browser PDF parsing,
  physical disposal and user decisions are outside the Rust model.

- **T1.1a local file type.** Only `local::file` denotes a transfer
  resource in source. Attempt grants stay private to the proposed broker.
  The bounded schema walk computes transitive
  locality through option, list and record fields. Only empty actor-local
  roots can initialize. Projected metadata is ordinary data. Generic
  constraints, public schemas, conversion, comparison, presentation and
  capture cannot consume handles. The [design fixture](t1-upload.wodget.txt)
  exercises typed actions and templates in a non-emitting pass. Every current
  target rejects file types before creating a checked artifact. Policy 3
  cannot deserialize them. The [document review app](document-reference-application.md)
  is separate R2 evidence. This adds no operation authority, file IO, flow
  guarantee or runtime representation. See the [transition proposal](t1-transfer-lifecycle.md).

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
- **Flow contracts (`flow.contract.json`):** Optional rules in
  `schema_version: 1` (`forbid` edges) or `schema_version: 2` (`forbid` edges
  composable with positive `allow_only` `restrictions` supporting single or
  grouped `from` source lists, inline `allow` or named top-level `allow_lists` /
  `allow_ref`, including `allow: []` to block every outward sink while
  permitting local state and rendering, plus the `capability_occurrence` sink
  endpoint for authorizing or forbidding invocation occurrence separately from
  payload data). Each `allow_only` restriction normalizes into a monotonic
  canonical selection (cached by canonical semantic selection over a lazily
  built per-analysis outward-sink inventory with checked work and probe budgets)
  and lowers deterministically against the program's closed outward-sink
  universe (`store_write` ports, non-host and outward-effect capability request
  ports per `vocabulary::host_adapter_effect` excluding `NoOutwardEffect` host
  adapters, separate `RequestPayload`/`RequestOccurrence`/`RequestListStructure`
  and `DirectEffect` places — with shared actor cache pool decisions routed
  through `RequestOccurrence` and required `RequestListStructure` projection
  paths derived from selected `allow_only` field paths, failing closed with
  `FLOW_CONTRACT_INCOMPLETE` if path count (`256`) or depth (`11`) bounds are
  exceeded — structured field complements preserving option
  presence, union discriminant, and list cardinality guards, and compiler-owned
  `HostEffect`s) into complement forbidden-sink probes checked by the same
  Verus-verified `flow-kernel-checked` (`FG-01..07`) core and recorded in
  `restriction_expansions` alongside independently derived `ProgramMetadata`
  outward-sink universe bindings (`expected_requests`, `expected_direct_effects`,
  `expected_effects`, `expected_store_targets`, and exact `required_list_paths`)
  for bidirectional `FG-05` evidence replay. Effective `RuleReport`s share
  immutable allow lists (`Arc<[String]>`) and reuse per-plan probe-root sets,
  while grouped `from: [...]` restriction entries report `from` in both CLI
  (`rule <id> (from <from>): <status>`) and `wodget-wasm` (`Rule.from`, omitted
  for single-source rules). Unresolved
  sources or allowed sinks fail closed (`unresolved`). Complement expansion and
  lowering remain unproved C1 adapters (`L-A2`, `G-A1..G-A3`). No flow check
  runs unless `--flow-contract=FILE` is supplied; `--require-flow-contract`
  fails closed (`FLOW_CONTRACT_REQUIRED`) when a contract is omitted or declares
  no effective rules. `flow-contract.evidence.json` records contract identity
  and `not_requested` (no edges and no effective restrictions) or `checked`
  status.
- **Pinned third-party runtime:** Emitted web bundles include the pinned SES
  `2.3.0` runtime (`vendor/ses-2.3.0.umd.min.js`) and its upstream license
  notices unchanged.
- **Default target profile (`web-uix-1`) and legacy opt-out (`web-legacy`):**
  `Profile::Uix1` (`web-uix-1`) is the default target profile across the CLI,
  Rust library entry points (`check::check`, `LinkedProgram::check`,
  `LinkedProgram::compile`), and `wodget-wasm`, enforcing actor/component-scoped
  CSS (`UIX_STYLE_HOST_SELECTOR`), typed ARIA attributes (`UIX_ATTRIBUTE_TYPE`),
  and native UIX feature negotiation. `--target-profile=web-legacy` (and
  `Profile::Legacy`) remains explicitly supported and regression-tested for
  backwards compatibility.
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
- **Collection and text operations (L4, C1).** Web/SES, shared WIR and both
  isolated modes follow the [operation table](language-conformance.md#l4--operation-rules-and-migration).
  Invalid counts and indices reject the expression with `VALUE_REJECTED`
  before conversion to an integer. Only a valid missing position yields
  absence. A split checks each piece before retaining it, including when
  consumed immediately. Application profiles retain these operation bounds.
  A bounded substring must also fit the ordinary text byte budget.
  Aggregate and sliced WIR use the existing call tag. The compiler prefixes
  the six operations with `$result:<nodes>:<bytes>:<depth>:<complete_depth>:<type_index>:`.
  The actor checks transient results before their consumers can run, including
  present option wrappers, union payloads and UTF-8 string bytes. Complete
  values enforce their own depth limit. Older plain calls retain public
  operation defaults. The compiler encodes operand limits as
  `$bounds:<operation>:<list_items>` or
  `$bounds:substring:<named_text_bytes>:<text_bytes>`. The specialized
  `split_zone` and `split_currency` operations preserve formatting types.
  The JSON conversion codecs retain their own 1,000-item and 4,096-byte
  plain text ceilings. Provider and document transport policies remain separate.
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

- **WASM linear-memory planes, per-actor isolation & Pre-Stage 6 DOM shell boundary freeze:**
  Default Option B (`actor_isolation: "per_actor"`) runs each actor in its own
  isolated `actor_wasm_runtime.wasm` linear-memory VM instance (`682,955 B`
  `wasm32-wasip1` / `652,642 B` `wasm32-unknown-unknown`,
  `#[forbid(unsafe_code)]` core, C1 unproved; zero built-in `doc_engine` or
  `Type::Document*` handles — pure Markdown/text parse, export, and command
  normalization run in standalone `local_only` Tier 1 `ConfinedWasm` capability
  `crates/doc-capabilities/markdown/` (`doc_markdown_v1.wasm`, `102,091 B`,
  0 WASM imports),
  while interactive rich editing runs in the Tier 2 policy-bound opaque
  `OP_SYNC_HOST` `document_editor` host `view` adapter over ordinary typed
  records sharing canonical `createDocumentEditorCore` with the classic Web
  backend, explicitly distinct from `trusted_host` JS capabilities which remain
  classified `ineligible` (`trusted_provider`) under `pn3.embed.wasm.confined.v1`)
  loading only its own sliced `actor-{i}.wir` module with only no-op WASI
  preview1 shims and zero `fetch`/DOM/`window` imports; explicit legacy
  `actor_isolation: "shared"` mode remains supported with per-actor broker
  grants via an isolated legacy emitter (`src/backends/wasm/dom_shell/legacy.rs`).
  The WASM linear-memory isolation boundary separates **Actor VM(s) <->
  Unified Broker WASM (`fetch_broker_wasm.wasm`, `312,317 B` `wasm32-wasip1` /
  `292,050 B` `wasm32-unknown-unknown`) <-> Confined Capability WASM
  (`gateway_capability_wasm.wasm`, `74,565 B`, fresh per-invocation WASM
  instance)**. `crates/wodget-dom-vocab/` defines the single versioned closed
  DOM/SVG/URL vocabulary (`DOM_VOCAB_ABI_VERSION = 1`, `WFRM_ABI_VERSION = 1`,
  `TRANSPORT_ABI_VERSION = 1`)
  and canonical collision-free radio `data-wodget-cid` encoding (injective
  percent-encoding `<= 256 B` with deterministic `cid1:a{actor}:{sha256}`
  fallback), recorded in `manifest.json` and checked fail-closed at startup in
  `crates/wodget-ssr/` and `dom-shell.mjs`. In `dom-shell.mjs`, every `WFRM`
  patch frame is validated fail-closed by stateful `broker_validate_frame`
  before any DOM mutation (zero DOM mutations on rejection; narrow
  `ERR_DOM_HYDRATION_MISMATCH (-21)` reserved solely for recoverable structural
  tag/node-kind mismatches on already-adopted hydration binds so non-strict SSR
  falls back cleanly to CSR while security/ownership rejections remain fatal;
  opaque `OP_SYNC_HOST` subtrees protected against child/attr writes;
  immediate `broker_reset_actor_dom` called on reset/fallback/unmount), every SSR swap
  template and slot subtree is validated by Rust subtree admission with
  per-namespace monotonic synthetic adopt IDs (`>= 0x8000_0000`) before
  ownership binding (`HydrationMismatchError`, Trusted Types compatible),
  `HydrationGate` (`Hydrating -> AwaitingConfirm -> Live | Failed`) blocks
  listeners, `SyncHost`, focus/dialog/popover, `syncImgSrc`, and effect
  dispatches until every actor adopts and `confirmReplay(receipt) === true`
  (including across `await resetActorSlot`), immediate SSR replay rows route through
  `broker_admit_replay_entry`, and `dom-shell.mjs` delegates neutral response
  evaluation (`broker_evaluate_neutral_response`, zero JS fallback),
  value-oblivious credential policy/injection checks
  (`broker_validate_credentials` `FM-07`, injecting strictly post-`Issue`),
  capability pin admission (`broker_admit_capability_pin` `FM-08`), host-op
  admission (`broker_admit_host_op` `AI-02`), and slot-table checks
  (`broker_validate_slot_table` `AI-03`) to `fetch_broker_wasm.wasm`.
  `WasmManifest` always serializes `broker_declared`, `broker_approved`, and
  `actor_grants` (preserving explicitly empty grant arrays at `mount()` without
  falling back to `routes[].grant`). All DOM-broker, SSR `adopt`,
  `HydrationGate`, and `dom-shell.mjs` integration contracts are C1 test
  evidence only (`W-A1..W-A5`).
- **Shell source boundary (C1).** The compiler embeds reviewed JS, HTML
  and CSS from `src/backends/wasm/dom_shell/assets/` and streaming HTML
  from `crates/wodget-ssr/src/shell/` with `include_str!`. Rust selects
  features, supplies typed wire values and escapes dynamic HTML data.
  The fetch source inventory includes both trees recursively, including
  the generated Oxc cache. Cache hits require a matching raw source
  digest. Executed JS, including generated writers and readers, remains
  outside the formal scope. Moving a fragment does not move its authority.
- **Pre-Stage 6C isolated host session (C1).** The
  `candidate-host` broker exports the WHST v1 interface described in
  [the implementation spec](pre-stage-6c-dom-shell-spec.md). One session owns
  an isolated DOM namespace table. The immediate and staged paths read
  opacity from the node record and child counts from the direct edges.
  During preparation a restored edge cancels a removal. Clearing a parent
  hides all its previous children, including when the ID is reused.
  A new attachment after that clear is visible to the opaque host check.
  Removing a hydrated subtree retires all tracked descendants in Rust.
  WHST projects only actor handles in the root-first removal list. Synthetic
  adoption IDs such as the separators between adjacent text nodes have no
  shell handles. They cannot be direct bind-node or remove-node targets.
  The shell still checks ownership and containment for every projected handle.
  Ordered namespace queries use actor keys even after retiring a row.
  The diagnostic opaque host count scans the published nodes on demand.
  The candidate WHST v1 codec may replace a final string of 1,024
  bytes or more in CreateText, SetText, SetAttr and SyncHost with
  a u32 offset and u32 byte length. The tag carries bit 0x100. Only
  the validated final operand uses the range. The browser checks it
  against the owned actor snapshot and decodes it before the first
  mutation. No deferred action keeps the byte view. Earlier experimental
  builds require their matching pinned shell and broker together.
  Before binding, the staged loader snapshots the manifest's host operations
  and per-actor grants together. It submits names and adapters once. The
  broker assigns canonical operation IDs, checks each scoped grant and
  derives replay eligibility. Duplicate grants, unknown names or adapters,
  mismatched actor counts and a second installation fail closed. The same
  cached admission check governs live operations. The scoped index
  maps (actor, operation) to one position in both identically ordered
  vectors. It denies every nonzero target for live calls and replay.
  Immediate grants retain separate positions and explicit targets.
  The effective manifest's
  authority, accurate encoding and faithful adapter dispatch remain host
  premises. This C1 check cannot authenticate a substituted manifest.
  Staged shells without a network driver omit the binary request and
  variable-length response methods used only by network calls and the
  immediate interpreter. They retain event and grant writers and the
  local observation reader for tags and the actor entry slot. Network
  and immediate profiles keep the full codec.
  The actor and broker validators and actor fault handlers are complete
  browser functions selected per profile. Staged broker names are the
  only data substitution within these checks.
  The staged loader takes its common and isolated broker functions from
  the Rust packaging tables. The staged loader checks each required
  relay export once per validation and always checks the isolated actor
  interface. The immediate replay buffer and admission
  exports are absent from the staged WASM. Early streaming registration
  and final binding each submit a named slot table. Both use
  `DomBrokerState::new`, including `surfaces::validate_slot_table`.
  The staged pair omits the separate unnamed table call and unused
  hydration-state reader. A common browser traversal reports the actual
  subtree for early swaps, held swaps and final adoption.
  Staged lazy modules and their own digests are selected together with
  the staged shell. `VIEW` accepts observed scenes, actions and editor
  samples. Rust checks IDs and action targets, chooses tile addresses,
  checks final drop ownership and computes document changes. Each open
  editor receives a monotone handle scoped to this session. Its history
  has a 64-entry cap per stack and a combined 256 KiB logical budget.
  UTF-16 offsets count atomic inline runs as one. The host supplies the
  current document, clipboard, focus, selection and hit tests, renders the
  reply, and closes the handle on disposal. Session disposal drops all
  editor histories. The web and immediate emitters keep their own model.
  The opt-in shell and broker ship together. Attribute operands carry
  one trailing disposition byte after either representation of the value.
  LAYOUT emits validated tree operations using the static emitter's
  vocabulary. STYLE and ASSET admit declarations and observed URL facts.
  FAULT_SCOPE requires a matching generation, settled frame and isolated
  live roots. A broken channel still forces local shutdown.
  Staged stream capture caps retained rows at 1,024 and charged UTF-16
  units at 1,048,576 before binding. EDIT_ORDER resolves subsequent
  control and scoped radio supersession. Strict admission separately
  checks all three snapshots. RECOVER_SCOPE shares replacement eligibility
  with the actual reset and disallows replacing a sibling's inspection.
  Before loading actor programs, `ACTOR_PLAN` reconciles ordered names,
  resource identities, WIR headers, capability masks and observed function
  exports. BIND checks the same names. The browser still has to snapshot
  inputs, reject conflicting pins before IO, authenticate the bootstrap
  binaries and report the actual instances faithfully.
  ACTOR_PLAN opts into extended descriptor tags (bit 9) and a next-turn
  receipt. Legacy unplanned callers keep their original layouts. ORDERED
  carries a checked effect observation and returns the next ordinal on
  success. Staged ADOPT includes observed DOM facts in inspection order,
  compared with the exact retained ticket. The host still has to recheck
  node identity and report mutations during actual binding.
  FETCH_TABLES constructs the three existing admission packets and public
  credential declarations. CAPABILITY_PLAN intersects host and approved
  import pins. DATA_CREDIT tracks provider batches by live effect. Host
  object descriptors, proxy behavior and primitive facts remain premises.
  DOM_INPUT selects payload mode and eligible options. DOM_PREFIX accepts
  a declared prefix or requests fresh entropy. The optional candidate-core
  build omits editor semantics. A staged editor requires the full broker
  with `broker_host_editor_version` equal to 1.
  Before binding, `NETWORK_PLAN` compiles observed operation, capability
  kind and route declarations into driver, limit and evaluator records.
  It returns required header names and body-hash flags for collection.
  The browser must submit those records unchanged to bind and provide the
  real response facts. Planning has no authority to issue a request.
  Provider result shapes, diagnostic precedence and exception classes
  are read-only observations. The host retains the actual data-only value
  and thrown error. Existing admission and result matching still apply.
  Read-only `SERVICE` decisions handle history parsing and formatting,
  typed query decoding with first-value precedence, activation eligibility
  and refusal codes, preference keys and byte budgets. The host reports
  current location, native activation, hook availability and storage values.
  Raw external links follow the shared SSR syntax before comparing the
  canonical browser hostname and declared hosts. This rejects explicit
  ports, including `:443` even when the browser erases the port. Browser
  effects, actual grants and server authorization remain separate.
  The same service path calculates countdown carry, clock and one-shot
  delays, shortcut eligibility, thresholds and ordered visibility changes.
  The host owns native handles, clock readings, observer identity, equality
  of opaque tokens, synchronous cancellation and disposal.
  The read-only `CONTROL` observation may run during a pending patch.
  Rust chooses option matches, missing and required status, draft validity,
  calendar syntax, form issue precedence and the nearest decimal range
  point. Midpoint ties select the upper point. Control identities, option
  order, current validity flags, input strings, native numeric readings,
  focus and writes remain host observations and effects. Unplanned stepped
  ranges retain browser formatting to twelve significant digits.
  Early and mounted binds use the same Rust declaration decoder. The
  named format starts with an impossible actor count (`u32::MAX`),
  the actual count, counted names and a counted declarations array.
  Rust checks actor identities, unique slot names and the 64-per-actor
  and 1,023-total declaration limits. It preserves explicit assignments,
  then fills unused default names in actor order up to table capacity.
  The bound response distinguishes actual declarations from implicit
  slots. Only actual declarations require live surface elements. Explicit
  legacy slot tables retain their previous layout.
  Before initialization the staged channel accepts one named table
  (`EARLY_SLOTS`). For each `EARLY_SWAP`, Rust reads the slot name from
  the observed subtree, resolves the owner and validates in a fresh
  namespace. No nodes, bindings or effects are published. The first
  successful initialization keeps the table during capability preload.
  A failed initialization, reinitialization, reset, disposal or DOM bind
  discards it. Once bound, only `CHECK_SWAP` with a
  current actor binding can use the mounted table. Strict confirmation
  skips the prebind phase. Staged retirement already clears actor state
  and requires no immediate DOM reset export. Browser callbacks remain
  responsible for the actual fragment, its target and the swap timing.
  During strict staged SSR, every actor's replay plan must arrive in slot
  order before the broker accepts an initial replay frame. The broker
  rejects non-contiguous numbered batches, reuse across source lists and
  disagreement about transaction ID presence or value within a batch.
  Plans are bounded by 1,024 observations per bound actor. Non-strict
  hydration retains per-actor planning and recovery.
  A zero width requires a pending effect match on binding, turn, operation,
  body and optional local ID. Rust resolves host class or registered
  query grants, admits the observed payload and returns actor delivery
  bytes in one call. Positive widths require the exact store batch.
  The broker resolves store IDs from the relay registry and publishes
  duplicate keys only after every row passes. One admitted step permits
  one response frame. The immediate replay entry point rejects a bound
  channel. During a hold the host submits observed replay attributes
  and neighboring root prefixes to `INDEX_REPLAY`. `READ_REPLAY` checks
  raw script JSON for the selected binding, validates strict envelopes,
  partitions legacy arrays and derives plan bytes and recovery rows.
  The host must report the actual DOM, slot names and full script contents,
  preserve the returned rows and plan, send admitted bytes unchanged and
  report the real confirmation outcome. The decoder uses the transport
  JSON depth bound of 64 and the channel input bound.
  For strict mounts `CHECK_EDITS` takes three complete journal snapshots
  after actor binding, before and after confirmation and after preload.
  They replace one another. Rust charges at least 16 bytes for text,
  16 plus selected UTF-8 bytes for selects and 32 for toggles. An invalid
  phase, more than 256 rows or more than 65,536 bytes prevents release
  even if the caller ignores a rejection. The host still reports actual
  byte lengths and owns early capture, input identity and focus restoration.
  A valid prepare stages a complete WFRM,
  keeping intents and telemetry private. Only the exact pending ticket and
  full applied count publish ownership. Rust computes per-actor counter
  deltas, reconciliation and DOM commit flags, and the four cross-actor
  totals at that same transition. A stats read observes the published
  totals and active effects together, even during a pending write.
  Session disposal and nested rejection preserve the last totals.
  The browser publishes the decoded counters and resource mappings
  before synchronous abort callbacks and invokes the existing commit
  hook once with the captured frame values. A WFRM suffix
  must contain exactly seven complete little-endian words. No prefix
  or trailing bytes can publish it. Every byte of the 36-byte ticket
  participates in the acknowledgement. The browser snapshots each
  response before acting on it. Its tag and byte reader have the same
  lifetime. Consume both before reusing the same request kind. A nested
  observation cannot overwrite the pending Prepare snapshot. Stale and rejected
  replies cannot advance published counters. See the
  [counter rules](pre-stage-6c-dom-shell-spec.md#published-counters).
  Failed or inconsistent acknowledgements
  retire that binding. A stale ticket cannot consume a pending batch. Actor
  state and browser writes may already have advanced. Drop an uncertain mount
  without retrying. The CSR fixture accepts only root, element, text, listener,
  insert and removal commands plus timer intents for a recording sink.
  The fixture uses isolated profile 2 and records opaque timer handles
  from the same reply as live CSR. The broker accepts profiles 2–4 and
  rejects the retired fixture profile 1. The development API `WasmBundle::attach_staged_csr`
  checks local broker signatures and the static ABI version,
  then publishes `host_abi_version`, the shell and artifact digests together.
  A WHST manifest must also declare `actor_isolation: "per_actor"`.
  Missing, null, shared and no-actor modes fail before runtime loads.
  Only the immediate loader accepts older implicit isolation declarations.
  The staged loader plans contiguous actor descriptors, broker and
  actor WASM, and per-actor WIR slices before fetching runtime bytes.
  It checks declared and overridden resource identities for conflicting
  pins, then shares matching loads within the mount. Actor instances
  remain distinct. Inline actor and broker WASM buffers, including
  entries in override maps, are copied before awaiting the manifest.
  Each byte source still passes the length and digest checks.
  Staged minified sources and their digests share a cache entry keyed by
  normalized isolated features. All six lazy adapter flags share one
  loader shape. A separate staged shell without the loader rejects
  declared lazy features or adapter refs before instantiation. An
  isolated staged shell without capability drivers rejects transport
  bindings. The staged emitter binds disabled helpers locally. Same-named
  page properties cannot select omitted features via a lookup from the
  shell. The module audit checks free identifiers against an explicit
  set of language and browser globals. This check assumes the existing
  host and browser premises. The local shell still registers the empty grant lists, enters actors,
  and passes ambient probes through the broker. Every attachment
  validates the selected runtime files. Browser and native event writers expand the
  same ordered field declarations in `wodget-dom-vocab`. The independent
  actor decoder preserves the existing tag, length and little-endian
  field conventions. For nested input the staged broker checks the
  pending writer ticket and the live target generation independently.
  It permits noncancelable focus observations with a listener ID and
  fewer than 256 entries already captured, including the consumed prefix
  during a drain. An ineligible observation with current identities
  disposes the session before an acknowledgement can publish. The
  shell stops the mount on stale identities or capture failure. It
  detaches an interrupted channel before a setter can read stats again.
  Event sampling, queue length and listener identity remain browser
  premises.
  Drain rechecks generation and listener identity. Actor-only cleanup
  requires active roots, no enclosing actor or foreign descendants and
  containment of connected handles. A displaced handle, a lost retirement
  response or an inconsistent cleanup scope stops the
  entire session. Cleanup leaves a mixed or inactive subtree in place.
  A nested click during
  a required write interrupts publication. Static synchronous listener
  flags apply at capture. The host cannot reconstruct user activation.
  A custom runtime catalog may explicitly request WHST v1 on the broker
  entry in a compiler with `wasm-validate`. An actor entry cannot select
  the host ABI. Local files must match their pins and the required
  export signatures. An external catalog is a pin declaration. The
  browser must check the loaded bytes and exports. A mismatched shell
  and manifest fail before mount on either protocol. The CLI, browser compiler,
  editor and MCP select the staged catalog for isolated WASM. The shared VM, actor-free
  programs and explicit isolated rollback use the immediate catalog.
  Rust callers select staged isolation with `WasmEmitOptions::staged_isolation`.
  The staged broker image
  omits 16 immediate or diagnostic entry points. The requested protocol
  selects the required signatures even on a warm parse cache. A staged
  image cannot serve a shared or immediate shell. The ordinary image
  retains its interface. Both use the existing admissions.
  Live CSR rejects adoption. Profile 3
  adds static relay dictionaries and a continuation cursor. A single
  broker drain groups writes within each frame, calls the existing checked
  router, and releases ordered batches before deferred effects. The
  browser delivers one recipient batch per continuation. The session
  binds a store or invalidation delivery to the current recipient
  generation, entry point and drain cursor. A matching frame transfers
  responsibility to its pending ticket. An explicit empty reply settles
  the delivery. An actor error or trap retires the recipient. Neither a
  stale reply nor a duplicate advances the drain. The session
  charges up to 65,536 items and 32 MiB cumulatively per drain, including
  repeated deliveries and deferred work. This charge bounds payloads,
  separately from allocator overhead and the router's pass limit.
  Overflow stops the mount. A stale cursor cannot consume another item.
  Every live timer, host subscription and transport handle starts with
  observation ordinal one. Rust advances it only for accepted observations
  on a surviving row. Older ordinals and missing handles are stale. Gaps,
  exhausted counters and invalid transitions fail closed. The browser
  drops the corresponding counter at release and before invoking abort.
  Accepted timer, value, error and stream completion observations issue
  a single actor call. The reply uses mode 6, the recipient binding, the
  expected turn and a fresh monotone u64 cursor. It cannot be replaced
  by a normal event frame or a relay reply. An explicit empty result
  consumes the call. As for relay deliveries, negative actor returns and
  traps retire the recipient. A protocol fault stops the mount. This
  applies to actor delivery errors separately from provider refusals.
  Profile 4 registers the operation, slot, kind, driver, streaming
  limits and neutral response rules. A response names a live handle,
  observation ordinal and dispatch attempt. Rust selects the slot
  from the binding and checks that its operation kind agrees.
  The table rejects duplicate slots, unrecognized kinds, more than
  65,536 rules per table and trailing bytes. Individual observations
  may not supply replacement rules. Stream start (20) checks observed
  status and headers before opening item delivery. A rejected start
  cannot be retried on that attempt. Response (11) consumes the
  attempt once and returns a value, failure, end, mismatch or unknown
  outcome. A direct JSON value or deferred trusted capability result
  requires a matching completion (19) for the same receipt. A WASM
  capability reports its completion with the response. The separate
  refusal event is unavailable on these neutral routes. Existing broker grant and call
  admissions still apply. Acquire
  credentials before Issue, materialize outbound headers only on success
  and recheck the handle immediately before calling the transport. Host
  credential values stay in the browser. For staged requests the
  existing Rust credential checker admits the public declaration once
  before acquisition and checks the supplied names and masked values
  before Issue. Preserve duplicate names until the checker decides.
  For a credentialed request, set bit 7 of the transport tag on
  `broker_check_request_budget` and supply a u32 route limit. Only
  the candidate accepts this form. A successful reply carries tag 1,
  the little-endian u32 base charge and a boolean for unbounded
  complete neutral requests. A denial returns 0 alone. Retain the
  one-byte reply for ordinary calls. The browser measures the UTF-8
  header pairs and payload sizes, checks u32 widths and passes the
  receipt to the masked injection check. Rust charges the body plus
  the larger of the field values and absolute URL with headers.
  Wire admission separately bounds the relative URL plus the body.
  Reject unrepresentable charges before the callback. The browser
  materializes only the checked pairs after Issue.
  Each direct, WASM or JS driver
  creates a separate browser request for each attempted fetch. One
  `finally` block closes its deadline and parent abort listener, including
  on failures during header conversion, credential resolution or Issue.
  Increment dispatch and in-flight counts only at the call to the
  transport, after staged send admission. Closing an unsent request
  cannot decrement another request's count. The broker assigns a serial per
  dispatch within a handle, with at most 65,536 unresolved attempts per
  mount. A refusal settles only that attempt. On a neutral trusted-host
  mutation, a refusal alone does not confirm the provider's completion.
  A missing or mismatched provider result leaves the outcome uncertain.
  A mismatch bars another send, response or completion on that handle.
  The broker reports `unknown_completion` on failure with an unresolved
  mutation or that unconfirmed trusted result. A matching failure code
  cannot settle a different attempt. Abort does not establish a
  remote outcome.

  On the staged path, direct and confined drivers share one dispatch
  and return sequence. They report local failure codes. Only the broker
  decides if the final error must become `unknown_completion`. For
  plain HTTP, the compiler emits the refusal codes from the same Rust
  function that supplies fallback codes for neutral evaluation. The
  browser reports the actual status and applies that table for plain
  responses. For direct Wire v2 mutations the compiler and staged broker
  share the allowed status effects. The broker validates the registered
  rows, selects the unique status before reading the body, and settles
  a declared refusal at that point. Only a matching attempt at body
  completion can receive a variant selector. A malformed positive
  result or an unlisted status leaves the mutation unresolved. The
  browser supplies the actual status, strict UTF-8 and trimming facts,
  preserves raw JSON and faithfully maps the selector to the pinned
  variant name. The actor checks the typed payload. A direct
  neutral response with a typed `not_applied` verdict settles the attempt
  even if the ensuing value fails to decode. A confined capability
  supplies its completion with the HTTP evidence. A mismatch there
  cannot establish refusal. A header budget failure before neutral
  evaluation supplies no refusal evidence.

  A direct NDJSON stream receives delivery credits for
  complete nonblank lines, including a valid final line at EOF. Chunks
  fit the 16 MiB input limit. Pending lines are limited to 4 MiB and the
  aggregate staging check uses 32 MiB. For a dispatched confined actor
  stream the browser reports physical packet lengths. Rust charges
  native staging, cumulative bytes, each slice including an empty
  packet and each decoded item. The browser supplies the reported
  slice to the capability and reports the synchronous result. One
  item credit permits one value delivery. Both browser EOF and decoder
  completion are required for normal completion. Bytes following
  completion or an unconsumed slice prevent success. Browser-reported
  lengths, exact slice delivery and decoder results remain premises.
  For buffered responses, including trusted provider fetches, Rust
  charges cumulative bytes, staging and logical chunks to the dispatch
  serial before the shell copies each packet. A failure stops that
  reader and prevents value delivery. A direct wire refusal seen before
  reading the body still settles its mutation. For a single-result
  confined chunk decoder, Rust matches the joined length at browser
  EOF, assigns slice lengths and item ordinals and withholds successful
  delivery until all slices and exactly one item have been reported.
  An applicable neutral receipt is still required. The browser selects
  the decoder from the actual capability exports, drives its ABI and
  preserves the first result. Faithful reporting of these observations
  remains a host premise. Browser responsibilities
  include reporting header facts and packet lengths, keeping raw bytes,
  cancelling and closing readers. Release on cancel, retirement or
  terminal delivery also drops reader storage and attempt IDs. The host
  still supplies response metadata, performs the actual reader calls and
  runs injected drivers. These remain explicit C1 dependencies.
  The development API `WasmBundle::attach_staged_ssr` enables isolated
  SSR. The high bind bit requests strict confirmation. Hydration begins
  before any live turn. The broker charges adjacent store updates with
  the same nonzero batch ID as one step and charges standalone updates
  and responses individually. It limits each actor to 1,024 replay steps
  and requires the declared replay steps before inspection.
  Replay frames must have zero patches. Rust holds
  unmatched local intents and resolves replay entries by operation and
  body, using the explicit effect ID when present. Existing grant,
  replay and data admission checks still apply before actor delivery.
  A match reserves one actor, local ID and operation until admission.
  An admitted history value retains a subscription for release without a
  second initial delivery. A cancelled subscription cannot start at release.
  The session charges replay intents including cancellations against
  65,536 rows. Held browser commands have a separate cumulative limit
  of 131,072 rows and 32 MiB of charged payload including headers.
  Overflow rejects preparation before any browser write.
  Inspect returns only bind requests under a ticket. The browser observes
  slot roots, positions, attributes, comments and opaque boundaries.
  Adopt consumes that ticket and validates all observed roots and the
  retained frame against a private actor namespace. An acknowledgement
  publishes that namespace. Effects stay held until the existing
  `HydrationGate` confirms the complete mount. Each actor's held work
  can be taken once. Strict rejection drops pending work. A non-strict
  replacement retains the registered actor and surface assignment and
  changes generation before accepting the new actor's frames. Recovery
  from a rejected early swap uses a fresh CSR mount only in non-strict
  mode before any actor runs. Scratch swap validation publishes no state.
  Recovery
  snapshots use the broker's approved reader table and cumulative
  32 MiB and 65,536 entry limits. Sequence offset overflow aborts the
  drain. The host remains responsible for reloading the same admitted
  program, checking object identity and restoring journaled edits.
  Existing host grants register operation names and history watches before
  binding. A bound session refuses grant and relay reinitialization.
  Every host call still requires cached broker admission before dispatch.
  At most 65,536 live effect rows share the mount. A u32 handle is never
  reused. Replacing a local ID cancels the old handle. A matching timer
  or single response consumes its row once. History values retain the row
  until cancellation, failure, retirement or disposal. Stale observations
  yield no actor input. Browser containment
  failures are fatal to the binding. Focus and dialog activation follow
  acknowledgement. These ordering changes require parity review before rollout.
  The loader remains responsible for authentic instance binding and faithful
  delivery. Default bundles still use the 6B immediate validation protocol.
- **Pre-Stage 6B DOM shell slimming (`src/backends/wasm/dom_shell/{legacy,documents,canvas,canvas_board,force_graph,tile_map,drag}.rs`, `crates/fetch-broker-wasm/src/transport.rs`, `docs/pre-stage-6b-benchmarks.md`):**
  - *Lazy content-pinned rich host-view & drag adapters:* `document_editor`
    (`adapters/documents.mjs`), `canvas_points` (`adapters/canvas.mjs`),
    `canvas_board` (`adapters/canvas-board.mjs`), `force_graph`
    (`adapters/force-graph.mjs`), `tile_map` (`adapters/tile-map.mjs`), and
    `drag` (`adapters/drag.mjs`) are extracted out of `dom-shell.mjs` (zero
    compile-time JS string splicing in `dom_shell.rs`; apps pay 0 bytes in
    `dom-shell.mjs` for rich adapters) into standalone ES modules recorded with
    exact `(module, feature, bytes, sha256)` pins in `manifest.runtime.adapters`
    and `manifest.artifacts`. `dom-shell.mjs` loads a declared adapter lazily
    only after `HydrationGate === Live` when mounted behind opaque
    `OP_SYNC_HOST` or drag attributes, verifying byte length and SHA-256 before
    ES module import (`ADAPTER_DIGEST_MISMATCH` / `ADAPTER_UNDECLARED` fail
    closed). Supported across `wodget-ssr`, `wodget serve`, `site` (including
    offline sandboxed preview via `hostEnv.adapterModules`), and `wodget-wasm`.
  - *Broker-delegated transport lowering & budgets:* Canonical URL/path/query/header
    construction, Wire/Neutral plan lowering, value-oblivious request byte
    budgets (`broker_check_request_budget`), response header count/byte
    measurement (`broker_measure_response_headers`), and stream-start rule
    matching (`broker_match_stream_start`) execute in panic-free Rust inside
    `fetch_broker_wasm.wasm` (`crates/fetch-broker-wasm/src/transport.rs`,
    versioned by `broker_transport_abi_version() -> 1` and validated at compile
    time in `RuntimeCatalog` + `wasmparser` packaging and at startup in
    `dom-shell.mjs`, `broker_transport_input_ptr` +
    `broker_lower_transport_request`). The fixed
    JS kernel marshals broker outputs, injects host `credential_headers` onto
    cloned outbound headers strictly post-`Issue` (raw credential values never
    enter WASM), executes `snapshottedFetch`, and streams bounded bytes back.
  - *Isolated `LEGACY` shared-VM shell path:* All duplicated `--no-per-actor-isolation`
    and 0-actor `not_applicable` single-VM branches are separated into
    `src/backends/wasm/dom_shell/legacy.rs`. The audited default per-actor
    `dom-shell.mjs` kernel covers ONLY isolated per-actor execution and rejects
    `actor_isolation: "shared"` / `"not_applicable"` fail-closed with
    `ACTOR_ISOLATION_MISMATCH`, while explicit `--no-per-actor-isolation`
    retains full compatibility. All Pre-Stage 6B deliverables are C1 test
    evidence only (formal Verus proofs for `transport.rs` deferred to Stage 7B/7E).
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
  plans (admitting declared host-supplied `credential_headers: BTreeMap<String, usize>`
  with normalized lowercase names and `max_bytes` limits — emitting zero
  credential values into `manifest.json` and excluding credential headers from
  broker `Plan.fields` — and keying neutral route grouping via `RouteGroupKey`
  including `plan_digest` so multiple independently authorized operations
  sharing a fixed endpoint such as `POST /api/invoke` each retain distinct
  `RouteRule`, `credential_headers`, budgets, and `neutral_responses` entries;
  bounding dynamic path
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
  `--provider-plan` CLI flag; `--flow-contract` is enforced on `--target=wasm
  providers-compile`, failing closed on violation, unsupported, or incomplete
  results, while remaining rejected on non-WASM `providers-compile`), enforces
  host-supplied `credential_headers` injection in
  `dom-shell.mjs` via static `hostEnv.credentials[plan_digest]` and/or
  sync/async `hostEnv.getCredentials(req)` (frozen
  `{ planDigest, operation, binding, exportId, origin, destination, headers, signal }`
  across `runWasmCapability`, `runJsCapability`, and `runDirectBrokerFetch`,
  rejecting actor/provider overrides before credential acquisition and broker
  `Issue`, verifying approved `origin`/`destination` against the resolved URL
  origin, rejecting missing, undeclared, duplicate/case-conflicting,
  fixed-header-conflicting, non-printable-ASCII (`0x20..=0x7e`), or oversized
  values, charging credential header bytes against bounded `route.request_bytes`
  while preserving Complete-profile `request_bytes == 0`, re-checking
  `isEffectLive` after `await`, and injecting strictly onto outbound `fetch`
  headers *after* broker `Issue` with zero serialization into broker frames,
  provider objects, actor state, replay, DOM, or error strings), distinguishes
  read-only queries (`!isMutation`, determined strictly by admitted `OP_QUERY`
  kind rather than HTTP method, supporting `POST`-based fixed-endpoint queries)
  from mutations in neutral response evaluation (allowing `verdict: "indeterminate"`
  on queries to deliver validated typed `ok` variants such as declared non-2xx
  `Status404` / `DefaultResponse` or exact `rule.completion.code` on `failed`
  while continuing to reject `verdict: "applied"` + `failed` as `protocol` and
  keeping mutation `verdict: "indeterminate"` and non-`not_applied` failures
  strictly as `Outcome::Unknown`), issues synchronous idempotent broker `Cancel` on
  `ef.k === 2` and `unmount()`, invokes broker `Dispose` (`Owner::Host`,
  `CMD_DISPOSE = 7`) on `unmount()`, and guards every post-`await`
  `Issue`/`Deliver`/`Return` with `isEffectLive`, scopes document links, DOM
  `external_open` `href` validation (`actor_host_ops`, fail-closed
  `nodeActorIdx`, end-of-frame flush after `InsertChild` attachment, and
  `runEffect` enforcing `actorAllowedHostOps(ef.actor)` before `runHostOp` so
  unauthorized host ops fail closed with `'denied'`), and
  preferences (`actor_names` + `max_bytes` enforcement) per actor, uses fatal
  UTF-8 decoding (`TextDecoder('utf-8', { fatal: true })`) across capability,
  Wire, and neutral response paths (failing closed with `'protocol'` or
  `'unknown_completion'` on dispatched mutations), surfaces `'budget'` (or
  `'unknown_completion'` on dispatched mutations) on `cap_set_response_headers`
  `ERR_LIMIT_EXCEEDED` and `cap_input_ptr` input-overflow failures in Complete
  and bounded profiles, settles
  dispatched mutation failures, deadline aborts, post-dispatch
  `WASM_BROKER_DENIED` replay errors in trusted-host JS, unmatched/`indeterminate`
  mutation neutral evaluator responses, and malformed/wrong-schema/duplicate-key success
  bodies without explicit refusal evidence as `Outcome::Unknown`
  (`unknown_completion`), checks non-zero
  `actor_deliver_response`/`actor_deliver_tagged_response`/`actor_deliver_error`
  return codes with `.catch()` guards on every async effect, enforces a
  per-`rootEl` `WeakSet` single-mount guard (`WODGET_ALREADY_MOUNTED`), and
  separates validated `applicationBase` (navigation/history/links) from
  validated `assetBase` (`hostEnv.assetBase` / `data-wodget-asset-base` /
  manifest URL directory, gated by `hostEnv.allowedAssetOrigins` + manifest
  origins for `app.wir`, WASM modules, manifest, provider `.wasm`, and bundled
  assets). `actor-wasm-runtime`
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
- **29/29 host-adapter, asset, and NDJSON streaming parity:** `dom-shell.mjs`
  implements all 29 `HostAdapter` surfaces (including activation-gated
  `clipboard_write` and `print_page`, actor-scoped `external_open` and
  `preference_read`/`preference_write` with `max_bytes`, `visibility`, `range`
  snapping, actor-scoped document reader/editor DOM bridges, Kanban
  drag-and-drop, and confined `canvas_points`/`canvas_board`/`force_graph`/`tile_map` `B19`
  view adapters, where `canvas_board` provides a zero-network interactive
  spatial whiteboard with typed `BoardScene -> BoardEvent` commits and `tile_map`
  constructs slippy-tile URLs exclusively from
  policy-owned `tile_origin` and `tile_path_template` with integer-clamped
  `{z}`/`{x}`/`{y}` coordinates and tight CSP `img-src` scoping across Classic
  Web and WASM), resolves bundled binary image and `@font-face` assets
  recorded in `manifest.json`, and delivers incremental NDJSON `Kind::Stream`
  responses (`ndjson: true` routes) with chunked `cap_on_chunk` transport,
  split `stream_limits` (`staging_bytes` enforcement + `<= max_chunk_bytes`
  native chunk splitting counted against `max_chunks`, plus optional `max_items`
  and `max_bytes`), browser-EOF (`readerDone === true`) + stream EOF
  `body_sha256`/`end` verification, and actor stream EOF signaling (C1 test
  evidence in `tests/wasm_parity.rs`, `tests/wasm_target.rs`,
  `tests/tile_map.rs`, and `tests/canvas_board.rs` under `LAB-048`).
- WASM application value policy is selected at compilation and carried by WIR and the
  approved manifest. Bounded programs and historical WIR retain their VM
  storage limits. L4 checks operation bounds independently of storage.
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
- **Closed applicability, scoped fail-closed source inventory, and claim hygiene:**
  `build_manifest_checked` classifies every WASM bundle's `fetch_profile` via
  `fetch_profile::build_wasm_report` / `classify_wasm_checked` against the
  scoped fail-closed `verification/actor-fetch/runtime-sources.json` inventory
  covering root manifests/toolchain, pinned `vendor/ses-2.3.0.umd.min.js` +
  `vendor/SES-LICENSE`,
  `crates/{flow-kernel-checked,fetch-boundary-checked,actor-broker-checked,actor-wasm-runtime,fetch-broker-wasm,gateway-capability-wasm,wodget-ssr}/**`,
  `src/runtime/**`, `src/providers/{mod,host,wire}.rs`,
  `src/providers/neutral/**`, `src/boundary/**`, `src/backends/wasm/**`, core
  `src/backends/web/{mod,embed,javascript,bootstrap,dom,patch,host,host_adapters,services,html,navigation,navigation_runtime,static_execution}.rs`,
  `src/limits.rs`, `src/language/{check,authority}.rs`, `src/server.rs`,
  `src/main.rs`, and `src/flow_contract/{verified_bridge.rs,kernel.rs}`
  (reporting `incomplete` with `source_inventory` when any scoped compiler, SSR,
  or WASM runtime crate pin is missing or stale). Pure
  `confined_wasm` (or zero-external-provider) WASM bundles with fetch-free host
  adapters, no legacy transports, and current source pins classify as
  `applicable_conditional` under `pn3.embed.wasm.confined.v1`
  (`ses_required: false`), conditional on explicit unproved premises
  `W-A1..W-A5` (analogous to `F-A1..F-A6` for SES). Mixing `trusted_host` JS
  capabilities classifies honestly as `ineligible` (`trusted_provider`) for
  unconditional fetch-impossibility; `confined_adapter` in WASM or
  `confined_wasm` in SES classifies as `ineligible` (`incompatible_trust`). No
  whole-compiler, IR-lowering, JS-refinement, noninterference, or
  production-security claim follows from this target; `FM-01..08` and
  `AI-02..06` remain for the verified reference models under `W-A1..W-A5`;
  backends always retain server-side authorization.

- **Option A HTML streaming & in-place hydration (Option B-ready, C1 test evidence only):**
  All SSR HTML serialization, streaming swapper, hydration, and server host
  runtime boundaries below are **C1 test evidence only** (`LAB-050`) and carry
  **no** formal proof, IR-lowering, JS-refinement, noninterference, or
  production-security claim; scoped Verus verification remains strictly limited
  to `FG-01..07` (`crates/flow-kernel-checked/`), `FM-01..05`
  (`crates/fetch-boundary-checked/`), and `FM-06..08` / `AI-02..06`
  (`crates/actor-broker-checked/`, conditional on `W-A1..W-A5`).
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
    canonical `route:*` `href` formatting (with explicit root-relative
    `SsrContext.assets` paths starting with `/` and not `//` emitted verbatim
    without prepending `base_path`, eliminating post-hoc HTML string
    replacement), fail-closed `external:*` `href`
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
  - *`stream-swap.mjs`, custom browser bootstrap, split bases, pre-hydration
    context validation, boundary replay, and mismatch fallback
    (`src/backends/wasm/dom_shell/{core,caps,history,hydrate,stream_swap}.rs`,
    `src/server.rs`):* `stream-swap.mjs` is an external CSP-safe ES module
    (allowlisted by `src/server.rs`; zero inline `<script>`, zero
    `eval`/`Function`/`innerHTML`) that waits for closing
    `<meta data-wodget-swap-end="a{idx}">` sentinels emitted after each
    `<template data-wodget-swap="a{idx}">` (preventing partial-chunk swaps),
    scopes swaps per `data-wodget-prefix` / `data-wodget-dom-prefix` into
    `[data-wodget-slot="a{idx}"]` via `replaceChildren(tpl.content)`, and
    preserves early swaps and pre-hydration edits across custom roots,
    `autostart: false`, and independent `assetBase`. `dom-shell.mjs` supports
    custom external browser bootstrap modules when
    `data-wodget-autostart="false"` (omitting auto-mount so the host's
    external module imports `{ mount }`, registers capabilities/credentials/
    `validateContext`, and mounts once under a per-`rootEl` `WeakSet`
    single-mount guard throwing `WODGET_ALREADY_MOUNTED` on duplicate mounts),
    validates independent `applicationBase` (`data-app-base`, navigation/history/
    links) and `assetBase` (`data-wodget-asset-base`, CSS/JS/bootstrap/WASM/WIR/
    `manifest.json`/`stream-swap.mjs`/assets, gated against control chars, `..`,
    non-http(s) schemes, and unauthorized origins), reads URL-matched inline
    `<script type="application/json" data-wodget-manifest>` (escaped with
    `escape_json_for_html_script` to neutralize `<`, `>`, `&`, U+2028, U+2029,
    and skipped when a custom `hostEnv.transport.fetch` is injected), uses
    `WebAssembly.compileStreaming` with single-fetch fallback, runs optional
    pre-hydration `hostEnv.validateContext({ root, manifest, applicationBase, assetBase, htmlDataset })`
    before swap flushing or replay adoption (requiring strict `verdict === true`,
    clearing replay scripts and the pre-hydration edit journal on stale context,
    and clearing `rootEl` while failing closed with structured `STALE_CONTEXT`
    by default, or performing clean CSR mount when
    `hostEnv.onStaleContext === 'csr_fallback'`, never adopting stale replay),
    preserves pre-hydration user input (`input`, `textarea`, `select`, radios)
    and focus edits, replays prefix-scoped
    `<script type="application/json" data-wodget-replay>` /
    `<script type="application/wodget-replay+json">` boundary deliveries through
    `actor_hydrate_prepare()` → `actor_deliver_response` /
    `actor_deliver_tagged_response` / `actor_deliver_error` → `actor_hydrate()`,
    and falls back cleanly to fresh CSR `actor_mount()` on any
    `HydrationMismatchError` (`stats.hydrated` / `stats.hydrationFallback`)
    in the default profile.
    A host opting into `mount(root, {confirmReplay})` requires hydration
    (across both single-actor Option A and per-actor Option B bundles).
    On successful actor delivery and DOM binding the runtime synchronously
    calls this function once with a frozen v1 receipt containing `prefix`,
    ordered `consumed` rows (including actor-delivered `store_update` rows
    in Option B) and the number of `pending` effects. Only an explicit
    return value of `true` permits dispatch. Any mismatch, stale context,
    missing SSR document, or unavailable hydration fails the mount without
    CSR fallback. The trusted host checks every row and must keep providers
    inactive until the mount succeeds. Receipts contain request data and
    must stay local to the document. An async SSR host can observe exact
    escaped replay script text via `AsyncSsrOutput::replay_batch` (invoked
    before chunk writes for both Option A replay chunks and Option B
    per-actor replay scripts). Discard observations on cancellation or
    error.
  - *Embedded streaming host (`crates/wodget-ssr/`), server-side credential
    injection, contract-keyed trusted capabilities, async streaming,
    `PreparedBundle`, resource admission, and portable WASM providers:*
    `crates/wodget-ssr/` (`#![forbid(unsafe_code)]`, zero third-party
    async-runtime or web-framework dependencies) defines byte-oriented C-ABI traits `ActorEngine` and
    `BrokerEngine` (instantiating fresh isolated per-request state), pluggable
    sync/async transports (`SsrTransport`, `AsyncSsrTransport`,
    `SyncTransportAdapter`, `SsrHttpRequest` alias with automatic `Debug`
    redaction of declared `credential_headers` and sensitive auth/cookie
    headers), capability registries (`SsrCapabilityRegistry`,
    `AsyncSsrCapabilityRegistry`), `SsrHostContext` (`viewer_json`, explicit
    `viewer_operations`, validated `<html data-*>` `html_data_attrs` excluding
    reserved `data-wodget-*` / `data-app-base` / `data-ready` attributes, and
    `forward_headers` copied only to same-origin queries), `SsrPageOptions`
    (`autostart`, `bootstrap_module`, `stylesheets`, `application_base`,
    `asset_base` with fail-closed path/scheme/origin and percent-encoded
    traversal validation, `with_bootstrap_module` setting `autostart = false`
    and `resolve()` rejecting `autostart: true` with `bootstrap_module: Some(...)`
    to prevent double-mount races, `build_wasm_csp_with_asset_origins` aligning
    CSP `script-src`/`style-src`/`img-src`/`font-src`/`connect-src` for
    validated cross-origin asset origins in `manifest.origins` while scoping
    stylesheet-only origins (`extra_style_origins`) strictly to `style-src`
    without weakening `'none'`/`'self'` defaults, and strict `404 Not Found` isolation
    for missing assets under `asset_base` in `SsrHttpServerConfig` without
    falling back to document HTML), and
    `SsrContextValidator` polling during rendering. SSR effect classification is
    strictly read-only (determined by admitted `OP_QUERY` kind rather than HTTP
    method, permitting `POST`-based read-only fixed-endpoint envelope queries):
    actor-authorized `history_watch`, `session_info`, and authorized read-only
    host-configured `viewer_operations` fulfill immediately; read-only
    `OP_QUERY` routes execute only through `fetch_broker_wasm.wasm` up to
    `ssr_deadline_ms` (cancelling timed-out, cancelled, or deferred queries in
    the broker and omitting them from replay, while explicit authorization,
    pin, or broker denials recorded under `queries_denied` deliver `"denied"`
    into the actor and emit `"denied"` error replay entries so hydration adopts
    the refusal instead of silently re-executing denied operations in the
    browser):
    - *Host-supplied `credential_headers` (`SsrCredentialMode` /
      `AsyncSsrCredentialMode`):* Default `None` fails closed (`auth_required`)
      on any route declaring non-empty `route.credential_headers`.
      `HttpHeaders(Arc<dyn SsrCredentialProvider | AsyncSsrCredentialProvider>)`
      runs pre-acquire `prevalidate_credential_route` (checking canonical
      HTTPS/loopback HTTP `origin`, `destination == origin`, non-empty
      `plan_digest`, request URL origin match, lowercase RFC 7230
      `credential_headers` with `max_bytes > 0`, and non-collision with
      existing headers) before invoking the provider, acquires a redacted-`Debug`
      `SsrCredentialMap` (whose `entries()` accessor is crate-private) via
      non-sensitive `SsrCredentialRequest`, validates the exact declared
      lowercase header set (rejecting missing, undeclared,
      duplicate/case-conflicting, and fixed/provider-conflicting headers),
      printable-ASCII values (`0x20..=0x7e`), per-header `max_bytes` (returning
      `"budget"` on overflow), and bounded `route.request_bytes` (preserving
      Complete-profile neutral `request_bytes == 0`), and injects headers
      *after* broker `Issue` authorization strictly onto outbound HTTP requests
      with zero serialization into HTML, DOM, manifest, replay, actor state,
      diagnostics, or `Debug`. Explicit opt-in `InProcessAuthorized` runs the
      same `prevalidate_credential_route` parity check and authorizes
      registered native Rust `trusted_host` capabilities in-process with
      host-owned authorization while still enforcing admitted grants,
      `OP_QUERY` kind, broker mediation, deadlines, and cancellation, and never
      permitting uncredentialed `direct_broker` or `confined_wasm` routes with
      required `credential_headers`.
    - *Direct-broker legacy & `Transport::Neutral` queries:* Mediate through
      `BrokerEngine`, enforce request/response header and body budgets
      (including Complete-profile neutral `request_bytes == 0` /
      `response_bytes == 0` with `max_response_headers` still enforced), and
      evaluate responses via `resolve_neutral_query_response` /
      `evaluate_neutral_response` / `matches_neutral_completion` (allowing
      `verdict: "indeterminate"` on queries to deliver validated typed `ok`
      variants and exact `failed` codes while rejecting `verdict: "applied"` +
      `failed` as `protocol`).
    - *Contract-keyed `trusted_host` capabilities (`SsrTrustedCapability` /
      `AsyncSsrTrustedCapability`):* Register against exact admitted
      `TrustedContractKey` (`(binding, export_id, binding_digest, optional plan_digest)`)
      via `register_trusted_contract*` / `lookup_trusted_for_contract`, receive
      authoritative `SsrTrustedContext` / `AsyncSsrTrustedContext` metadata
      (`operation`, `binding`, `export_id`, `source_digest`, `binding_digest`,
      `plan_digest`, `actor_name`, `effect_id`, `arg_json`, `route`,
      `expected_completions`, `host_context`, `remaining_deadline`,
      cancellation, non-secret `SsrCredentialModeKind` summary
      (`credential_mode`, never exposing live credential provider handles to
      capability code), and single-use broker-mediated
      `SsrMediatedFetcher` / `AsyncSsrMediatedFetcher` enforcing `local_only`
      refusal, canonical request validation, budgets, evaluator rules, and
      sticky broker/credential/budget failures). Unregistered `trusted_host` routes defer cleanly.
    - *Portable `confined_wasm` capabilities & declarative engine v2:*
      Validate authoritative manifest `source_digest` and `allowed_imports` pins
      fail-closed before instantiation, run WASM Capability ABI v1
      (`WasmCapabilityInstance` with `on_response_with_headers` and
      unconditional `WasmCapGuard` `cap_dispose()`), and support pluggable
      sandboxed backends via `WasmCapabilityBackend`,
      `CompiledWasmCapabilityModule`, `WasmCapabilityModuleCache` keyed by
      `(artifact_digest, abi_version)`, `CachedWasmCapabilityFactory`, and
      product-neutral aliases `DeclarativeHttpCapability`
      (`InProcessGatewayCapability`), `HttpCapabilityPlan` (`GatewayPlan`), and
      `ProviderCapabilityFactory` (`WasmCapabilityFactory`).
      `crates/gateway-capability-wasm/` (`#[forbid(unsafe_code)]` core modules,
      zero external dependencies) extends `GatewayPlan` with `schema_version: 2`,
      `complete_profile`, fixed-endpoint `request_envelope` construction,
      `response_envelope` unwrapping (discriminator `kind_field`/`expected_kind`,
      `payload_path`, `status_path` or case-insensitive `status_header`,
      `body_path`, `body_is_json_string`), backwards-compatible C-ABI
      `cap_set_response_headers` header staging (excluding `set-cookie`,
      enforcing Complete-profile 16,384 vs. bounded 1,024 header caps with
      `ERR_LIMIT_EXCEEDED` / `cap_input_ptr` overflow mapped to `'budget'`, and
      clearing on `cap_on_response` / `start` / `dispose`, invoked by
      `dom-shell.mjs` before `cap_on_response` so `response_envelope.status_header`
      has full parity across compiled `.wasm` and in-process Rust SSR),
      `status_variants` + `default_variant`
      tagged-union completions, exact numeric JSON lexeme preservation, and
      Complete-profile unbounded `max_response_bytes == 0` /
      `max_body_bytes == 0` (up to `MAX_COMPLETE_PAYLOAD_BYTES` = 32 MiB) while
      preserving 100% v1 compatibility. Unregistered `.wasm` capabilities defer
      cleanly to client hydration.
    - *Executor-agnostic async streaming, `PreparedBundle`, resource admission,
      and observability:* Pure-`std` `stream_page_async` /
      `stream_page_prepared_async` / `stream_page_async_with_engines`
      (`crates/wodget-ssr/src/async_stream.rs`) flush Chunk 1 immediately before
      awaiting concurrent queries, support dependent queries, bounded output
      backpressure (`AsyncSsrOutput`, `bounded_chunk_channel`), wakeable
      `SsrCancellationToken` (with monotonic waker-ID cleanup on future/guard
      drop so long-lived shared tokens never retain stale wakers), and
      non-blocking per-render + process-wide `SsrConcurrencyLimiter` (updating
      waiter wakers in place to preserve FIFO fairness under contention). `PreparedBundle` (`from_dir`,
      `from_wasm_bundle`, `from_bundle`, `deployment_digest`,
      `validate_capability_registry`, `stream_page_prepared`) performs bundle
      loading, WIR/CSP/pin validation, and broker startup encoding once while
      instantiating fresh isolated per-request actor, broker, invocation,
      credential, replay, and cancellation state. `SsrResourceAdmission`
      (`max_ssr_response_bytes`, `max_ssr_replay_bytes`, `allow_operation` hook)
      lets hosts preserve Complete-profile zero byte limits while cleanly
      deferring oversized SSR responses/replays to hydration without
      synthesizing errors. `SsrStreamReport` reports strictly non-sensitive
      metrics (`shell_prep_us`, `time_to_first_flush_us`,
      `max_observed_concurrency`, `queries_failed`, `queries_cancelled`,
      `queries_timed_out`, `chunks_streamed`, `total_output_bytes`,
      `total_render_us`, and `*_ms()`).
    - *Strict exclusions & HTTP headers:* `direct_broker` `local_only` routes,
      streaming/`ndjson`/`stream_limits` routes, `OP_MUTATION`, `OP_STREAM`,
      timers, and browser-only host ops are strictly deferred to client
      hydration (`confined_adapter` and `OP_VIEW` are denied) and never executed
      via SSR HTTP transport on SSR `GET`. Streamed HTTP responses validate
      routes before headers (`404` on unknown routes or missing assets under
      `asset_base`) and emit `Transfer-Encoding: chunked`,
      `Cache-Control: private, no-store`, strict `Content-Security-Policy`
      (`script-src 'self' 'wasm-unsafe-eval'; style-src 'self'`), zero inline
      `<script>`, and zero HTML `style="..."`.
  - *Option B AOT forward-compatibility precautions (`P1`–`P6`):*
    - **P1 (Program-agnostic WASM Actor ABI):** `actor_capabilities_flags()`
      (`CAP_NEEDS_WIR`, `CAP_SSR_HTML`, `CAP_HYDRATE`) and optional
      `manifest.runtime.wir: Option<String>` gate `app.wir` fetching and
      `actor_load_program` so future AOT `.wasm` apps omit `app.wir`
      (`CAP_NEEDS_WIR = 0`, `runtime.wir = None`).
      On failed event dispatch the actor rolls back the turn. The shell
      reads the optional `actor_last_diagnostic() -> u32` only immediately
      after `actor_dispatch_event` returns `ERR_RUNTIME`. Codes 1 and 2
      mean `VALUE_REJECTED` and `MATH_DOMAIN` respectively. Zero, unknown
      codes, older actors without the export and other negative returns
      produce a generic `actor_dispatch_event` error. No free-form actor
      message crosses this boundary. The shell increments `eventCount` for
      each returned dispatch, records each negative return once and applies
      no patch frame for it. Each `recordError` also increments `errorCount`.
      The last 32 entries remain available in `getStats().lastErrors`.
      The [language cases](language-conformance.md) check the result after
      rejection and use a second action to read back committed state.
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

- **Wodget-owned responsibilities (C1 test evidence):** Deterministic
  compilation and admission (`manifest.json`, `app.wir`, `dom-shell.mjs`,
  `stream-swap.mjs`), per-request actor/broker instantiation and isolation,
  read-only SSR effect classification (`OP_QUERY` vs. deferred mutations/streams/
  timers/browser ops), Verus-verified `fetch-boundary-checked` broker mediation
  (`FM-01..03` for the fetch reference machine), post-broker credential header
  validation and non-serialization, neutral response evaluation, `WasmCapGuard`
  disposal, strict CSP/JSON-script escaping, and hydration boundary replay.
- **Host-owned responsibilities & remaining trusted boundaries:** Authenticating
  the complete admitted bundle and operator approval, enforcing HTTP CSP and
  `Cache-Control: private, no-store` at the HTTP server/edge, routing
  `application_base` vs. immutable `asset_base` deployments with `404` isolation
  on missing assets, issuing/validating viewer sessions and credentials
  (`SsrHostContext`, `SsrCredentialProvider`, browser `hostEnv.getCredentials`,
  `hostEnv.validateContext`, `SsrContextValidator`), implementing any registered
  `trusted_host` providers (which run with host trust, not confined), supplying
  any external `WasmCapabilityBackend` runtime, and enforcing authoritative
  server-side authorization, authentication, and input validation in every
  backend or upstream service.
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

## WODGET-STABLE-RELEASE

Run **Release Wodget** on main with a new stable version such as v1.2.3.
The v is optional. Prerelease suffixes and build metadata are rejected.
Dry run checks availability and runs compiler CI with read-only access.
Only a successful live run may create a protected annotated version tag
at the tested commit and publish generated GitHub release notes. The
workflow rechecks main before tagging. It never moves or deletes tags.
If publication fails after tagging, re-run the original run. Only that
run may resume at the same commit while it remains reachable from main.
GitHub enforces job permissions and tag protection. A release does not
update Platform dependencies or deploy images.

## STAGE-0-HARDENING

Stage 0 verification infrastructure hardening and governance (C1 test evidence
only; does not execute Verus proofs or upgrade any `pending` obligation):

- **Declarative per-family formal gates:** `harnesses/release-hardening/` reads
  `verification/<family>/gate.json` (`flow-kernel`, `actor-fetch`, and future
  Stage 0 families) instead of hardcoding two checked crates, supports
  `release-hardening formal --target <family>` alongside backwards-compatible
  `formal` and `fetch-formal` subcommands, and shards `.github/workflows/ci.yml`
  into a per-target `formal` matrix (`matrix.target: [flow-kernel, actor-fetch]`).
- **Fast non-Verus `ledger-check`:** `release-hardening ledger-check` validates
  every `verification/<family>/` JSON ledger (`theorems.json`,
  `trusted-assumptions.json`, and `gate.json` / `function-inventory.json` when a
  checked crate exists), cross-checks obligation IDs, statuses, and verified
  counts against `verification/README.md`, and verifies `.github/workflows/ci.yml`
  and `.github/actions/setup/action.yml` cover every crate manifest under
  `crates/`.
- **Scoped fail-closed confinement source pinning:** `fetch-inventory` and
  `src/providers/neutral/fetch_profile.rs` pin the security-critical fetch,
  SES `FM-JS`, WASM, admission, and SSR confinement surface (`Cargo.toml`,
  `Cargo.lock`, `rust-toolchain.toml`, `vendor/ses-2.3.0.umd.min.js`,
  `vendor/SES-LICENSE`,
  `crates/{flow-kernel-checked,fetch-boundary-checked,actor-broker-checked,actor-wasm-runtime,fetch-broker-wasm,gateway-capability-wasm,wodget-ssr}/{Cargo.toml,Cargo.lock,src/**}`,
  `src/runtime/**`, `src/providers/{mod,host,wire}.rs`, `src/providers/neutral/**`,
  `src/boundary/**`, `src/limits.rs`, `src/language/{check,authority}.rs`,
  `src/server.rs`, `src/main.rs`,
  `src/backends/web/{mod,embed,javascript,bootstrap,dom,patch,host,host_adapters,services,html,navigation,navigation_runtime,static_execution}.rs`,
  `src/backends/wasm/**`, and `src/flow_contract/{verified_bridge.rs,kernel.rs}`)
  while failing closed if any file is added or modified inside those scoped
  roots without re-pinning.
- **WASM actor-runtime, broker wire, and DOM shell isolation hardening (C1):**
  - `crates/actor-wasm-runtime/src/{ir_bin.rs,vm.rs,vdom.rs,runtime.rs}`
    & `src/backends/wasm/ir_encode.rs`:
    encodes store capability `(name, store, field)` bindings in backwards-compatible
    `WIR1` v10 (`WIR_CAP_TABLE_VERSION = 10`, emitted when store capabilities
    are present while retaining v1..v9 decode compatibility); enforces
    `actor_def.reads` on `Expr::SrcData` (`READ_DENIED`) and both
    `actor_def.uses` and `(capability, store, field)` binding on
    `Stmt::Invoke`/`InvokeUpdate` (`CAP_DENIED`); dirties only actors
    explicitly reading a written store; restricts `Stmt::Invalidate` strictly
    to the calling actor (zero cross-actor private query reads, gating
    mutation marks on actual invalidation); rejects retired `TypeSpec::Document`
    (tag 12) fail-closed with zero built-in `doc_engine` or `actor_doc_call`;
    replaces wrapping/saturating counters across `Vm` and `VdomEngine`
    with pre-checked fail-closed `COUNTER_OVERFLOW` increments and `init_error`
    propagation; and aligns `Expr::Let` to parallel outer-scope evaluation with
    true lazy per-frame memoized `$letlazy` thunks.
  - `crates/fetch-broker-wasm/src/{wire.rs,broker.rs}`: replaces silent `u32`
    saturation in wire encoding with fallible `ERR_LIMIT_EXCEEDED` errors,
    rollback-safe `try_encode_*` paths, and pre-checked 64-bit `step_bytes`
    atomicity.
  - `src/backends/wasm/dom_shell.rs` &
    `src/backends/wasm/dom_shell/{core.rs,documents.rs,drag.rs,services.rs,history.rs,hydrate.rs}`:
    enforces `nodeActorIdx(el) === ef.actor` and actor-root containment on
    `focus`, `scroll_to`, `drag.rs` surfaces/visuals, and anchored
    popover/fallback resolution; isolates `document_editor` behind the opaque
    `OP_SYNC_HOST` container boundary over ordinary typed records with zero
    `actor_doc_call` hooks; deduplicates
    `window` `popstate` listeners and disposes `hostViews` before
    `actor_dispose()` with `try/catch`-guarded teardown reused by
    `disposeOnMountError`; removes all permissive legacy `actor_host_ops`
    fallbacks so missing/non-array `actor_host_ops` always fails closed; and
    enforces per-actor `expectedActorIdx` / DOM ownership guards across all
    `WFRM` ops `0..15` (including direct-child `OP_BIND_ROOT` and duplicate-ID
    rejection in `OP_BIND_NODE`) without changing the `WFRM` binary format
    (`tests/wasm_actor_isolation.rs`).
- **Prospective Stage 0 governance:** `AGENTS.md`, `verification/README.md`,
  `verification/production-applicability.md`, and the four `verification/*/`
  assumption/theorem ledgers prospectively register `FG-05..07`, `FM-04..08`,
  `AI-02..06`, `FL-01..03`, and `FS-01` as `pending` alongside explicit unproved
  premises `W-A1..W-A5` and `F-A1..F-A6`.

## STAGE-1-LAYOUT-SLOTS

Stage 1 static layout skeletons, named multi-surface actor views, headless
actors, slot-addressed WASM/SSR streaming, and forward-compatible per-actor
module hooks (**C1 test evidence only**; no formal proof, IR-lowering,
noninterference, or production-security claim follows from Stage 1):

- **Language, formatter, migration, & checker (`src/language/{ast,lexer,parser,check,ir,anchors,behaviors,drag,generics,references,source_visit}.rs`, `src/language/formatter/{mod,template}.rs`, `src/language/modules/{asset_names,rename}.rs`, `src/migration/source.rs`, `src/flow_contract/{lower,sites}.rs`, `tests/layout_slots_lang.rs`):**
  - Static layout skeleton syntax `layout <ident> { ... <actor-slot name="<slot>" /> ... }`
    supports a closed 21-tag structural HTML allowlist with closed attribute
    rules (`class`, `id`, `role`, `aria-*`, non-reserved `data-*`), strict
    bounds (non-empty, at most 64 actor slots, nesting depth <= 32, at most 512
    static nodes, attribute byte limits, no ASCII control characters, no
    executable tags, no `on*` handlers, no inline `style`, and no expressions).
    Legacy `layout <ident>;` remains 100% backwards-compatible.
  - Named actor surfaces (`view in <slot> { ... }`) allow one actor to render
    into multiple disjoint named slots (<= 64 surfaces per actor, < 1024 total
    surfaces/roots across the program) while rejecting mixed bare `view { ... }`
    and named `view in <slot>` declarations on the same actor, duplicate slot
    ownership across actors (including collisions with legacy bare-view `a{idx}`
    slot names), cross-surface anchor cycles, or slots missing from a declared
    static layout, and checking element IDs per surface scope.
  - `headless actor <name> { ... }` declares zero-DOM actors (rejecting `view`,
    `view in`, `ref`, `refs`, `interaction`, and view-owned behaviors at parse
    and check time) that continue to run `state`, `derive`, `resource`,
    `action`, shared store reads/writes, and capabilities.
  - Flow-contract lowering, `wodget fmt`, and `migration::source` traverse
    every named surface view alongside legacy views, preserving source/sink
    enforcement, template formatting, and source migration across multi-surface
    actors.
- **Classic Web parity (`src/backends/web/{bootstrap,dom,document_editor,drag/registry,javascript,lowering,navigation,patch,references,native_runtime,focus_effects,focus_restoration,focus_runtime,interaction_services,recovery,runtime_schemas,control_invalid}.rs`):**
  - Emits `LAYOUT_SCHEMA_VERSION = 60` (and `PN_LAYOUT_SCHEMA_VERSION = 61`
    with provider-neutral bindings) only when Stage 1 layout/surfaces/headless
    features are used, keeping legacy apps byte-identical on prior schema
    versions.
  - Builds static layout trees without `innerHTML`, creates implicit
    `<div data-wodget-slot="...">` containers in standalone mode (and embed mode
    when neither `layout_nodes` nor `environment.surfaces` is provided) for
    accepted named-view programs without a static skeleton while still failing
    closed with `SURFACE_MISSING` whenever a static layout or
    `environment.surfaces` map omits a declared slot, shares aggregate actor
    budgets (render, drag surfaces, document reader/reader-v2 instances and
    nodes, and document editor instances) across all surfaces in
    `refreshSurfaces`, retains document values once across the full `vs`
    surface collection via `contentRetain`, mounts multi-surface actor roots
    into named slots, skips DOM mounting for `headless` actors, scopes
    references, native controls/radios, focus/scroll, image activation,
    anchors, embed `environment.surfaces` validation (including non-nesting
    with `root` and same-actor pairs plus `pnMountedRoots` teardown), and
    recovery across every actor surface, and preserves static execution
    (`--static-execution`) parity.
- **`WIR1` v11, SSR attribute sanitization, & `P7` slot-addressed `WFRM`/`WSRM` (`crates/actor-wasm-runtime/src/{ir_bin,runtime,ssr,vdom}.rs`, `src/backends/wasm/ir_encode.rs`, `crates/actor-wasm-runtime/tests/layout_surfaces_tests.rs`):**
  - `WIR_LAYOUT_VERSION = 11` appends per-actor `headless` flags and named
    `surfaces: Vec<(slot_name, Vec<Node>)>` with strict slot-name grammar
    (`^[A-Za-z_][A-Za-z0-9_-]{0,63}$`), duplicate/bare-view `a{idx}`/bounds and
    headless interaction checks, and full v1..v10 backwards-compatible decoding.
  - `P7` adds slot-addressed `WFRM` opcodes `OP_MOUNT_SLOT_ROOT` (`0x10` /
    `op 16`) and `OP_BIND_SLOT_ROOT` (`0x11` / `op 17`) while preserving
    `OP_MOUNT_ROOT` (`0x00`) and `OP_BIND_ROOT` (`0x0E`) for legacy bare-view
    actors. Multi-surface actors receive collision-free per-surface local/SVG
    IDs (`w-{actor}-s{surf}-{id}`), `ssr.rs` strips reserved host/framework
    attributes (`data-wodget*`, `data-actor-root`, `data-compartment`,
    `data-ifc-actor`) on actor-rendered elements while preserving controlled
    `data-wodget-cid`, `headless` actors emit 0 mount/bind/SSR chunks while
    still executing resources and shared-store writes, and `WSRM`
    `SsrChunk.slot_id` addresses every named slot directly.
- **WASM manifest, `P8` `actor_modules`, & `dom-shell.mjs` (`src/backends/wasm/{mod,bundle,manifest,dom_shell}.rs`, `src/backends/wasm/dom_shell/{core,drag,hydrate,stream_swap}.rs`, `tests/wasm_layout_slots.rs`, `tests/wasm_actor_isolation.rs`):**
  - `WasmManifest` adds optional `surfaces: Vec<SurfaceManifestEntry>`,
    `layout_tree: Vec<LayoutManifestNode>`, `layout_html: Option<String>`
    (rendered via `render_layout_html` under the exact closed 21-tag/attr
    allowlist and depth/node/slot bounds), and `P8`
    `runtime.actor_modules: Option<Vec<ActorModuleRef>>` (all omitted from JSON
    for legacy apps).
  - `dom-shell.mjs` supports multi-root per-actor ownership (`actorRoots` set),
    fail-closed DOM construction from `layout_tree` (zero `innerHTML`, exact
    21-tag/attr allowlist and bounds), blocks reserved host attributes in
    `op 4` `SetAttr` and rejects nested `[data-wodget-slot]` decoys across
    `stream-swap.mjs`, `flushSwaps`, and `op 17`, enforces unconditional
    `slotOwners` + manifest actor-name verification on `op 16` (`MountSlotRoot`)
    and `op 17` (`BindSlotRoot`), validates `hostEnv.surfaces` fail-closed
    (`SURFACE_MISSING`, `SURFACE_CONFLICT`, `SURFACE_NESTED` across all pairs
    and `rootEl`/`mountedRoots`, with cleanup on all hydration fallback paths),
    verifies `P8` `runtime.actor_modules` SHA-256 digests before
    `WebAssembly.compile` (failing closed on multi-module Stage 1 bundles until
    Stage 3 per-actor WASM instantiation), and supports named-slot swaps in
    `stream-swap.mjs`.
- **Tamper-checked SSR Chunk 1 layout flush, headless streaming, & `P8` validation (`crates/wodget-ssr/src/{stream,async_stream,http}.rs`, `crates/wodget-ssr/tests/layout_slots_ssr.rs`):**
  - Validates `WIR1` v1..v11 headers and profile bytes, `manifest.surfaces`
    (up to 1,023 total surfaces across actors and <= 64 surfaces per actor,
    matching the compiler and WASM shell), `manifest.layout_tree` (exact
    21-tag/case-sensitive 64-byte-max attr allowlist, depth/node/slot bounds,
    and exact bijection with `manifest.surfaces`), and `manifest.layout_html`
    fail-closed: Chunk 1 renders directly from `manifest.layout_tree` and fails
    closed if `manifest.layout_html` is set without a matching `layout_tree` or
    disagrees with `render_layout_html(&layout_tree)`.
  - Embeds initial `SsrChunk` HTML into matching `<div data-wodget-slot="<slot_id>" data-compartment="<actor>">...</div>`
    placeholders in Chunk 1 (keeping legacy `<div data-wodget-slot="a{idx}">...</div>`
    output byte-identical), unconditionally validates every streamed
    `SsrChunk.slot_id` against declared or legacy `a{idx}` slot ownership across
    `stream_page`, `stream_page_async`, and `prerender_route`, and executes
    `headless actor` broker-mediated `OP_QUERY` effects updating peer visible
    slots with zero slot/swap HTML emitted for headless actors.
  - Validates optional `P8` `manifest.runtime.actor_modules` fail-closed in
    `PreparedBundle`, `from_wasm_bundle`, `load_from_dir`, and `http.rs`
    (portable `.wasm`/`.wir` paths, strict 64-hex lowercase SHA-256 digests,
    unique in-range `actor_idx`, `manifest.artifacts` and loaded `.wasm`/`.wir`
    header & digest parity, and allowlisted HTTP serving), falling back
    seamlessly to shared `manifest.runtime.actor_wasm` when `None`.

## STAGE-2-FORMAL-KERNELS

Stage 2 extends the two scoped Verus-checked crates (`crates/flow-kernel-checked/`
for `FG-05..07`, 106 verified Verus obligations, and
`crates/fetch-boundary-checked/` for `FM-04..05`, 270 verified Verus obligations)
and wires their executable checks into the compiler, WASM fetch broker, and SSR
engine (verified locally with two clean-context review/fix rounds; compiler
lowering, browser shell, and runtime plumbing remain C1 test evidence
conditional on `F-A1..F-A6` and `W-A1..W-A5`):

- **Flow-kernel checked core & bridge (`crates/flow-kernel-checked/src/{lib,budget,certificate,decide,interning,soundness,transfer}.rs`, `src/flow_contract/{analysis,verified_bridge,evidence/replay}.rs`, `verification/flow-kernel/{gate.json,function-inventory.json,theorems.json}`):**
  - `FG-05`: Executable composed `decide()` / `decide_rules()` combining
    `FG-01..04` over real sink roots supplied by `analysis.rs` (removing
    fabricated slice roots in `verified_bridge.rs`) and replayed in
    `evidence/replay.rs` (requiring every queried probe node to belong to the
    recorded `run.roots`, verifying extended symbol-table injectivity via
    `FG-07`, and invoking `decide::decide` / `decide::decide_rules`),
    executable negative-probe exclusion, witness-to-probe `compatible_spec`
    checking, `Lost`/`Unknown`/`Unseen` gating, and fail-closed `Incomplete`.
  - `FG-06`: Proved transfer algebraic laws (`control_is_sticky`,
    `transfer_compose`, `wrap_widening_subsumes`, `override_push`, `absorb_push`)
    and verified executable `push_step`/`compact` invoked by `verified_bridge.rs`
    when encoding interned graph edge step lists (pre-interning string-step
    compaction in `lower.rs` remains C1).
  - `FG-07`: Certifying byte-table interning injectivity check
    (`check_byte_table_injective`) wired fail-closed into `verified_bridge.rs`,
    plus per-invocation ghost `work_spent <= limit` bound in `budget.rs`
    (`Exhausted` never implies acceptance).
- **Fetch-boundary checked core, broker wire codec, & SSR `query_only` (`crates/fetch-boundary-checked/src/{lib,dispatch,mediation,stream,wire_core,wire_frame}.rs`, `crates/fetch-broker-wasm/src/{broker,wire}.rs`, `crates/wodget-ssr/src/engine.rs`, `verification/actor-fetch/{gate.json,function-inventory.json,theorems.json,runtime-sources.json}`):**
  - `FM-04`: Untrusted broker/provider request fields strictly enforce
    `channel <= 2` (rejecting host credential `channel == 3`), path segments
    (`channel == 0`) additionally reject `?`, `#`, and ASCII space,
    `check_credential_non_override` checks header-name disjointness against host
    credential headers, `StreamState` enforces overflow-safe chunk/byte budgets
    and requires `browser_eof == true` before `Sealed`, `query_only` SSR mode
    enforces `call.grant.kind == 0` across both `Machine::new_with_mode` +
    `Machine::step` and `execute_with_mode` (wired into
    `Broker::init_bytes_with_mode`, `execute_trace_bytes`, and
    `wodget-ssr/src/engine.rs`), and `check_trust_mode` rejects
    `TRUST_CONFINED_ADAPTER` under `wasm_mode`.
  - `FM-05`: Panic-free bounded binary wire codec (`wire_core.rs`,
    `wire_frame.rs`) compiled unmodified into `fetch-broker-wasm` enforcing
    exact encoder/decoder bound parity (`MAX_VEC_LEN = 4096`,
    `MAX_INPUT_BYTES = 1048576`) with Verus biconditional valid-input encoder
    postconditions, round-trip and zero-trailing-bytes theorems for core types
    and `Frame`, optional query `'-'`/`'='` prefix injectivity
    (`opt_query_injective`), mathematical unsatisfiability of
    `unissuable_local_plan()`, and `step_wire` trace preservation
    (`ABI_VERSION = 1` unchanged).

## STAGE-3-UNIFIED-BROKER

Stage 3 adds the Verus-verified unified actor-isolation and mediation crate
`crates/actor-broker-checked/` (`AI-02..06`, `FM-06..08`; `215` verified Verus
obligations, `25` Verus-verified negative mutations, `#![forbid(unsafe_code)]`,
`vstd`-only, `wasm32-wasip1`-compatible) and integrates its unmodified
executable checks into `crates/fetch-broker-wasm/`,
`src/backends/wasm/dom_shell/caps.rs`, and `crates/wodget-ssr/`. All WASM
isolation, broker mediation, and SSR guarantees remain conditional on the
explicit unproved premises `W-A1..W-A5`; no whole-browser, JS-refinement,
Wasmtime, or production-security claim follows:

- **Actor isolation, surface ownership, generational lifecycle, & relay kernels (`crates/actor-broker-checked/src/{host_ops,surfaces,lifecycle,relay}.rs`, `tests/isolation.rs`):**
  - `AI-02`: Dual-approved (`declared ∩ approved`) per-actor host-op and
    `application`-preference mediation requiring live actor identity, plus
    injective 8-byte LE actor-scoped preference key encoding (`encode_pref_key`
    / `pref_key_injective`, `B08`).
  - `AI-03`: Unique-owner non-nested static slot table validation
    (`validate_slot_table` rejecting duplicate `slot_id`, `parent_slot`
    nesting, and `nested_pairs`), live-actor + `target_node_id` DOM op
    ownership admission (`admit_dom_op`), and injective 12-byte
    `scope_local_id` encoding (`scope_local_id_injective`).
  - `AI-04`: `LifecycleMachine` with `Ghost<Seq<LifecycleEvent>>` historical
    non-resurrection (`retired_actor_never_resurrects`), bidirectional
    cross-actor frame preservation (`actor_state_unchanged` /
    `retire_actor_preserves_other_actors`), fail-closed non-wrapping
    `next_id`/`generation` counters, and exact 1:1 one-shot cancel accounting
    blocking late deliveries (`cancel_is_one_shot_and_blocks_delivery`).
  - `AI-05` & `AI-06`: Bounded monotonic `RelayRouter` (`B06` dual-approved
    store writes routed to sorted live approved readers with zero
    reverse-channel dependence on reader state/liveness; `B07` dual-approved
    `late_allowed`-gated invalidations) plus end-to-end flow-graph routing
    coverage over the actual grant tables (`check_store_grants_covered`,
    `check_invalidation_grants_covered`, `check_app_pref_grants_covered`,
    `CheckedRelayRouter`, `routed_store_write_covered_by_flow_graph`,
    `routed_invalidation_covered_by_flow_graph`, and
    `check_relay_table_covered` proving every emitted `B06`/`B07` relay and
    every `B08` pair belongs to `FlowGraphRelays`).
- **Neutral response, host credential policy, & SSR mediation kernels (`crates/actor-broker-checked/src/{neutral_response,credentials,ssr_mediation}.rs`, `tests/mediation.rs`):**
  - `FM-06`: Deterministic unique-match `evaluate_response`, Verus-verified
    batched accumulator & split-equivalence theorem (`EvalBatchAcc`,
    `combine_eval_batch`, `finalize_eval_batches`, `evaluate_batch_split_equiv`),
    `Applied` never admits `Failed`, dispatched `OpKind::Mutation` uncertainty
    settles strictly to `SettledOutcome::Unknown`, and overflow-safe
    `deduct_header_budget`.
  - `FM-07`: Credential policy pre-validation (`origin == dest`, canonical
    HTTPS/loopback, 64-hex lowercase `plan_digest`, disjoint RFC 7230 lowercase
    names), post-Issue exact required/supplied set + printable ASCII +
    per-header/total-request byte budgets, and proved value-oblivious
    non-leakage (`credential_injection_value_oblivious`).
  - `FM-08`: Query-only SSR transport admission (`classify_ssr_effect`),
    strictly monotonic acyclic `EffectDisposition`, non-deferral of
    security/protocol/trust/credential/budget replay errors, broker-admitted
    approved-read `B06` replay gating, 64-hex `source_digest` + `ConfinedWasm`
    + `imports ⊆ allowed_imports` pin admission, and same-origin-only
    `forward_headers`.
- **Unified Broker WASM, DOM shell, SSR production delegation, & CI gate (`crates/fetch-broker-wasm/src/{lib,broker,unified}.rs`, `src/backends/wasm/dom_shell/caps.rs`, `crates/wodget-ssr/src/{capabilities,host,stream,async_stream}.rs`, `verification/actor-isolation/gate.json`, `.github/workflows/ci.yml`):**
  - `fetch-broker-wasm` preserves `ABI_VERSION = 1` and adds 9 panic-free
    bounded C-ABI exports backed by unmodified `actor-broker-checked`
    (`broker_neutral_input_ptr` with a 20 MiB neutral-response ceiling while
    retaining the 1 MiB `broker_input_ptr` cap, `broker_evaluate_neutral_response`
    with `evaluate_neutral_response_batched`, `broker_validate_credentials` with
    input linear-memory zeroization, `broker_admit_host_op`,
    `broker_validate_slot_table`, `broker_admit_dom_op`,
    `broker_check_relay_coverage`, `broker_check_routing_tables_covered`,
    `broker_admit_capability_pin`).
  - `dom_shell/caps.rs` delegates `evaluateNeutralResponse` to
    `broker_evaluate_neutral_response` across bounded batches (512 KiB / 4096
    rules, with `broker_neutral_input_ptr` fallback for single >1 MiB rules),
    requires strict primitive `typeof ... === 'string'` metadata (preventing
    array coercion such as `['indeterminate']`), fails closed without bypassing
    into JS on malformed rule metadata or unknown `completionKind`, consumes
    canonical broker `verdict`/`evalTag`/`settledOutcome`, enforces
    `unknown_completion` on codeless/uncertain dispatched mutations
    (`settledOutcome === 2`), and aligns `typeof r.body_sha256 === 'string'`
    with Rust.
  - `wodget-ssr` delegates `evaluate_neutral_response`,
    `deduct_header_budget`, `validate_wasm_cap_pins`,
    `prevalidate_credential_route`, `validate_and_prepare_credential_headers`,
    monotonic `EffectDisposition` transitions, `classify_ssr_effect`,
    `classify_replay_error`, and same-origin `admit_forward_header` directly to
    unmodified `actor-broker-checked`.

## STAGE-4-OPTION-B-RUNTIME

Stage 4 / 4.5 implements and enables by default the Option B per-actor isolated
WebAssembly runtime, bounded cross-actor `B06`/`B07` relay routing through the
Verus-verified `CheckedRelayRouter` (`AI-05`/`AI-06`), per-actor SSR streaming +
prerendering + boundary replay (`data-wodget-replay="a{r}"`), and the
differential oracle suite (`WasmEmitOptions::per_actor_isolation = true` is the
Stage 4.5 default across API and CLI, with explicit `--no-per-actor-isolation` /
`per_actor_isolation: false` opt-out retaining backwards-compatible shared-VM
emission; all guarantees remain conditional on `W-A1..W-A5`):

- **Per-actor WIR slicing, runtime catalog & isolated actor ABI (`src/backends/wasm/{ir_encode,manifest,bundle,mod}.rs`, `crates/actor-wasm-runtime/`, `crates/wodget-wasm/`, `src/server.rs`, `site/`):**
  - `WasmManifest.actor_isolation` records the explicit mode (`per_actor`,
    `shared`, or `not_applicable` for zero-actor bundles; kept independent of
    `fetch_profile`, `runtime_profile`, and `flow_contract`). In `per_actor`
    mode (the Stage 4.5 default across API, CLI, and browser compiler
    `crates/wodget-wasm/`), aggregate `app.wir` encoding is skipped completely
    (`WasmBundle.app_wir = None`, `manifest.runtime.wir = None`, no `app.wir`
    artifact or preload), WIR version and value profile are derived and
    cross-checked across actual `actor-{0..N-1}.wir` slice headers
    (`WASM_SLICE_HEADER` on mismatch), and `WasmBundle::write_to` cleans stale
    compiler-owned `app.wir` / `actor-*.wir` files while preserving unrelated
    files. Explicit opt-out (`per_actor_isolation = false` /
    `--no-per-actor-isolation`) emits `app.wir` plus one structured
    `WASM_SHARED_ACTOR_VM` warning; value-bearing or conflicting flags and
    non-WASM/discover uses are rejected fail-closed.
  - Runtime provisioning (`--runtime-dir` or versioned `RuntimeCatalog` /
    `RuntimeCatalog::builtin()`) binds every `actor_modules[i].sha256` and
    distinct runtime artifact entry to a real 64-hex SHA-256 digest (supporting
    compatible full-over-core fallback with consistent URL + digest updates,
    failing closed with `WASM_RUNTIME_MISSING` / `WASM_RUNTIME_INVALID` /
    `WASM_RUNTIME_PIN_CONFLICT`, and never emitting empty hashes or implicitly
    downgrading to shared mode). Local serving (`src/server.rs`), `wodget-ssr`
    (`http.rs`, `stream.rs`, `async_stream.rs`, `prerender_route`), and the
    `site/` builder + playground enumerate manifest-declared portable `.wir`
    slices and actor-indexed prerendered replay envelopes without requiring
    `app.wir`.
  - `encode_actor_slice` / `slice_program_for_actor` emit single-actor `WIR1`
    v12 slices (v13 for bundles using nominal UIX currency or zone schemas)
    in `actor-{i}.wir` containing only Actor `i`'s state, views,
    resources, actions, reachable functions/scalars, and read stores/operations
    (never peer actors' code, peer query names in `op.invalidates`, peer
    capabilities, or write-only sibling store initializers), along with
    per-field `store_field_types` schemas. WIR v13 adds scalar tags 8
    (`CurrencyCode`, pinned code set) and 9 (`Zone`, a vector of admitted
    names plus implicit UTC and fixed offsets). In v13 field bindings carry
    an optional scalar name after the property. Invalid edits preserve the
    last admitted model. The actor returns bit 2 (mask 4) for a rejected
    binding. The shell blocks submission until the draft is corrected or
    replaced. An explicit handler sees the model after the binding attempt.
    Parse-only uses omit transition data. Shared WIR uses v13 for these
    schemas. `$currency` carries the fraction and output byte bounds.
    Invalid precision, oversized currency output and rejected nominal text
    results abort the action.
    Earlier versions retain their original scalar meanings.
    Rebuild runtime and WIR together. See [C4](c4-locale-scope.md).
    `manifest.runtime.actor_modules`
    records the unified per-actor runtime `.wasm` (`actor_wasm_runtime.wasm`),
    SHA-256 digests, explicit `required_capabilities` bitmasks, and `headless`
    flags; `manifest.published_files` records the exact local artifacts
    physically materialized by the compiler so independently provisioned files
    (e.g., user `actor-01.wir` or external-catalog `.wasm` runtimes) are never
    pruned on rebuild; and `manifest.relays` records deterministic `cap_ids`,
    `B06`/`B07` grants (with fail-closed `late_allowed: false`), and
    `flow_graph_relays` derived independently from `flow_contract::lower::lower`
    (supplemented by view-only store reads). `WasmBundle::write_to` /
    `write_to_with_outcome` validates packaged `.wasm` binaries via
    standards-compliant `wasmparser` (strict `wasi_snapshot_preview1` allowlist,
    ABI/capability constants, exports, and signatures; bounded
    `(sha256, policy_version)` parse cache plus bounded parallel validation of
    distinct runtime binaries while always validating role/capabilities per
    binding), publishes each generation as a single durable immutable indexed
    archive `.wodget-generations/<gen_id>.wgen` (trailing SHA-256 checksum,
    embedding external `application.json`/`routes.json`/runtime `.wasm`
    snapshots with zero writable aliases between retained generations and flat
    root outputs, bounded to `MAX_RETAINED_GENERATIONS = 4` unpinned
    generations plus a bounded active pin-lease registry of up to
    `MAX_PINNED_GENERATIONS = 16` leases with `DEFAULT_PIN_LEASE_TTL_SECS = 60`
    in `.wodget-generations/state.json`), commits via atomic `state.json`
    replacement with `publish-intent.json` / `flat_sync_pending` crash markers
    and automatic startup/publish restart recovery (`needs_managed_recovery`,
    `recover_managed_bundle`, `recover_flat_from_active_generation`), validates
    retained `.wgen` archives via single-pass sequential integrity + expected
    output verification (`verify_generation_archive_integrity`,
    `verify_archive_matches_expected`) and atomically repairs damaged archives
    on identical rebuilds while preserving rollback backups, coordinates
    concurrent readers via cross-platform `acquire_bundle_read_lock` /
    `acquire_bundle_write_lock` and serializes lease updates across threads and
    processes via a dedicated `PinsLock` (`pin_generation_ms` skips redundant
    rewrites when >= 50% TTL remains and preserves active pins on transient
    read errors; `src/server.rs` runs `recover_managed_bundle` on startup when
    recovery markers are present, reads managed bundles strictly from the
    committed generation snapshot without falling back to mutable flat files,
    caches validated immutable generation metadata and lightweight `assets.json`
    indexes in a bounded 16-entry `WasmGenCache` keyed with 32-byte `.wgen`
    trailer signatures `ArchiveFileSig` so repaired archives immediately
    invalidate stale entries, reads and hashes only the single requested asset
    per request, fails closed with `503 Service Unavailable` instead of issuing
    a pinned document whenever `pin_generation_ms` refuses at capacity or fails
    with an I/O error, caches active leases per generation in memory so a
    multi-actor navigation performs at most one lease write, supports explicit
    opt-in HTTP/1.1 persistent keep-alive, and pins served documents to
    `<base>_wodget_gen/<gen_id>/...`; `SsrBundle::load_from_dir` and
    `PreparedBundle::from_dir` hold the shared read lock across the entire disk
    load and read managed bundles authoritatively from `.wgen` archives while
    preserving flat-only legacy deployments), preserves intact
    `backup_dir` recovery material whenever rollback encounters errors,
    separates post-commit cleanup warnings (`PublishOutcome`) from pre-commit
    publication failures (surfaced on `stderr` by CLI publish paths while
    exiting `0`), and persists failed stale-file deletions durably in
    `state.json` (`pending_cleanup` with prior SHA-256 and byte size) so
    subsequent rebuilds—including identical restarts—safely retry deletion only
    when the file remains unreferenced and matches its recorded compiler-owned
    digest. Frequent exact minified `dom-shell.mjs`
    feature masks use `(bitmask, raw_sha256)`-verified precomputed entries
    (`dom_shell/precomputed.rs`, byte-parity tested against live Oxc
    minification with automatic fallback). In `dom_shell/core.rs`,
    `loadVerifiedWasmModule` / `loadWasmModule` retain zero-copy compilation
    only when exclusive native buffer ownership is established (`typeof src ===
    'string'` fetched via the snapshotted native `fetch` with a full-buffer
    `Uint8Array`), snapshot custom-transport responses and caller-supplied
    `Uint8Array`/`ArrayBuffer` inputs into private storage before asynchronous
    SHA-256 verification and `WebAssembly.compile`, and cache only verified
    `WebAssembly.Module` instances.
  - `actor-wasm-runtime` preserves `ABI_VERSION = 1`, exports capability bit
    `CAP_ISOLATED_BIND = 1 << 4` in `actor_capabilities_flags()` (with zero
    `CAP_DOC_ENGINE` or `actor_doc_call`), and adds
    additive C-ABI exports (`actor_set_isolated_actor`,
    `actor_bind_isolated_actor(actor_idx, name_len)` verifying single-actor
    slice identity `actors.len() == 1 && actors[0].name == expected_name`
    without double-decoding, `actor_load_program_for_actor`,
    `actor_deliver_store_update`, `actor_deliver_store_update_batch`,
    `actor_deliver_invalidation`), explicit monotonic non-wrapping transaction
    identities (`tx_counter: u32`, fail-closed `ERR_LIMIT_EXCEEDED` at
    `u32::MAX`) with deterministic boundaries at synchronous turn completion,
    `Stmt::Await` suspension, continuation resumption, rollback, and nested
    synchronous actions, and versioned outbound relay intent tags
    (`EFFECT_RELAY_STORE_TX = 0x06` carrying `(actor_idx, tx_id, capability,
    store, field, value_json)` for `tx_id > 0`, preserving backwards-compatible
    `EFFECT_RELAY_STORE = 0x04` for legacy `tx_id = 0`, plus
    `EFFECT_RELAY_INVALIDATE = 0x05`). Repeated writes to one `(store, field)`
    within one transaction preserve ordered last-write-wins semantics before a
    single recipient reconciliation. Inbound batch and single deliveries
    validate store read grants, monotonic `relay_seq` (with hydration-to-live
    epoch reset), exact per-field `TypeSpec` schemas via
    `parse_and_validate_json_with_profile`, using delta journals (`run_store_update_transactional`
    with `StoreBatchJournal`, `ResourceFlushJournal`, and `precheck_staged_commit`,
    falling back to a bounded commit snapshot only for `on:observe`, dead-scope
    pruning, or near-`u32::MAX` ID headroom) to commit multi-field batches
    atomically within each recipient with zero echo loop. Note that atomicity
    applies per recipient actor instance; simultaneous cross-instance
    visibility across independent WASM linear memories is not claimed without a
    distributed commit protocol.
- **Stateful `CheckedRelayRouter` Broker ABI (`crates/fetch-broker-wasm/`):**
  - Preserves `ABI_VERSION = 1` and adds additive C-ABI exports backed by
    unmodified `actor_broker_checked::relay::CheckedRelayRouter`
    (`broker_init_relays` failing closed on uncovered `AI-06` tables and
    clearing any prior relay session on entry, `broker_begin_relay_drain`
    resetting only the per-drain `relay_passes` counter while preserving
    monotonic `relay_seq` and retired actors, `broker_retire_actor`,
    `broker_route_store_write`, `broker_route_store_write_batch` performing
    zero-mutation preflight admission over single-writer transactions so
    insufficient allowance or invalid grants consume zero broker state and
    publish zero partial prefixes, and `broker_route_invalidation`), clearing
    `relay_session` on `broker_reset`, `broker_init`, and `Observation::Disposed`.
- **Multi-instance browser shell & Option B SSR (`src/backends/wasm/dom_shell/`, `crates/wodget-ssr/`):**
  - Compile-time admission pre-indexes readers by store and invalidations by
    `(operation, when_tag)`, enforces `MAX_RELAY_TABLE_LEN = 4096` and
    `MAX_RELAY_INIT_WIRE_BYTES = 1 MiB` (`WASM_RELAY_BUDGET`) incrementally
    during construction BEFORE Cartesian expansion and BEFORE per-actor WIR
    slice encoding, enforces `O(E log E)` `AI-06` coverage (`WASM_RELAY_AI06`),
    exposes compatible lowered-graph reuse hooks, and tree-shakes Option B
    shell machinery out of legacy single-VM bundles
    (`has_per_actor_isolation: false`).
  - `dom-shell.mjs` captures `hostEnv.confirmReplay` once at `mount()` entry
    across all emitted shells (including non-SSR builds), rejecting non-function
    callbacks with `TypeError` and rejecting unavailable hydration, missing SSR
    markup, stale context, or incompatible runtime support before CSR, provider
    activation, or application dispatch (never invoking `confirmReplay` on a
    failed prerequisite; only synchronous literal `true` approves a frozen v1
    receipt). During strict hydration, `strictHydrationHold` gates all
    application event ingress, host views, timers, history, relay delivery, and
    provider callbacks, coordinates pre-hydration edits (`preHydrateJournal`),
    deferred DOM activations (`FocusNode`/`SyncDialog`/`SyncPopover`/`SyncHost`),
    and post-bind user events in one unified causal queue bounded by both entry
    count (`MAX_PENDING_STRICT_EVENTS = 256`) and retained bytes
    (`MAX_PENDING_STRICT_BYTES = 65536`, failing closed with
    `STRICT_HYDRATION_QUEUE_OVERFLOW` and zero partial dispatch on overflow
    before confirmation, during reentrant confirmation, or during delayed
    capability loading), classifies matching replay scripts once per mount
    (`indexReplayScripts`) enforcing canonical actor tags (`^a(0|[1-9]\d*)$`),
    exact prefix ownership, and consistent `tx_id` within each `relay_batch`
    while rejecting malformed JSON, invalid rows, unknown tags, mismatched actor
    identity, unsupported schemas, and duplicate per-actor envelopes, binds all
    required actors before requesting one frozen v1
    receipt (`pending = deferredEffects + hydrateEffects`), and releases all
    listeners, hostViews, timers, actor/broker state, retained buffers, and
    `mountedRoots` on rejection so clean remounts succeed. `dom-shell.mjs`
    returns a frozen lightweight forwarding handle (`createDetachedAppHandle`,
    constructed outside `mount()`'s lexical scope) whose forwarding reference to
    the live mount runtime is deterministically cleared in `unmount()`'s
    `finally` block after actor disposal, broker retirement/disposal, host-view
    teardown, timer/controller abort, DOM cleanup, and internal reference
    clearing (`clearMountReferences`, preserving `compiledWasmModuleCache`
    immutable `WebAssembly.Module` reuse). Post-disposal `getStats()` returns a
    fresh plain-data clone with live memory/mapping/timer/in-flight counters set
    to `0` (`actorMemoryBytes = 0`, `brokerMemoryBytes = 0`) while preserving
    historical cumulative totals (`actorWasmBytes`, `brokerWasmBytes`,
    `wirBytes`, `actionsTotal`, `rendersTotal`, `stateCommitsTotal`,
    `brokerSteps`, `lastErrors`); post-disposal security probes return
    `{ denied: true, observation: 'Denied', brokerUs: 0 }` with zero broker
    steps. `unmount()` clears `globalThis.__WODGET_WASM__` identity-sensitively
    only when `globalThis.__WODGET_WASM__ === handle`, `disableAmbientFetch`
    assigns a top-level `ambientFetchDisabled` function without capturing
    `mount()`'s closure, partial/concurrent WASM instantiation failures abort
    and dispose already-instantiated and late-resolving instances while leaving
    `rootEl` reusable, and WASM memory allocation `RangeError`s surface
    `WASM_MEMORY_ALLOCATION_FAILED` (preserving `cause`, `role`,
    `requestedActors`, and `instantiatedActors` without misclassifying unrelated
    WASM or JS exceptions). `dom-shell.mjs` also
    resolves actor `.wir`/`.wasm` and broker `.wasm` pins from
    `manifest.artifacts` independently of host URL relocation, rejects
    conflicting expected digests/sizes for any canonical URL before loading,
    rejects opaque precompiled `WebAssembly.Module` overrides on pinned broker
    and actor paths (migrating `site/` first-party hosts onto verifiable
    `fetchBytes` inputs), compiles each distinct actor `.wasm` once under
    digest-keyed caches, enforces broker and actor export, ABI (`=== 1`),
    `actor_deliver_store_update`, and explicit `required_capabilities`
    bitmasks before activation, binds every isolated slice via
    `actor_bind_isolated_actor(actor_idx, name_len)` before mount/hydrate,
    instantiates disjoint `aInst[0..N-1]` linear memories, partitions DOM state
    into per-actor `nodes`/`listeners`/`hostViews` Maps (`P7`), stamps physical
    `actorId = i + 1` on broker calls, suppresses replay-phase outbound relays
    (`ek === 4` and `ek === 6`) during `actor_hydrate_prepare()` (`P9`),
    enforces unified `MAX_ACTOR_REPLAY_STEPS = 1024` accounting across both
    `store_updates` and `entries` while grouping hydration store updates ONLY by
    explicit valid positive `relay_batch` (never coalescing on bare writer-local
    `tx_id`), releases completed one-shot hydration effect metadata and
    post-hydration `.wir` buffers, fails closed on isolated fallback snapshot
    synchronization errors (`hydration_snapshot_sync` retiring only the failing
    actor without advancing `storeRelaySeqOffset` or dispatching stale
    effects), and runs an O(1) head-indexed FIFO live relay pump with
    `Map`-indexed `(actor, tx_id)` buckets and pre-indexed declared/approved
    store-write grant `Map`s calling `broker_begin_relay_drain` per drain,
    admitting each transaction atomically through
    `broker_route_store_write_batch`, retiring the writer (`relay_tx_denied`)
    if propagation is denied so local state never silently diverges from peers,
    and delivering admitted updates atomically per recipient via
    `actor_deliver_store_update_batch` with per-recipient fault retirement.
  - `wodget-ssr` instantiates fresh per-request per-actor engines (`aInst[0..N-1]`)
    for Option B bundles across `stream_page`, `stream_page_async`,
    `stream_page_prepared_async`, and `prerender_route` (which populates
    isolated `PrerenderedPage::per_actor_replay_json` per actor with
    `replay_json: None`, uses sparse accounting so omitted empty envelopes are
    never charged, and supports `history_watch` + atomic `B06` relays), binds
    every disk/in-memory slice via `bind_isolated_actor` before mount/dispatch,
    admits mandatory streaming replay framing BEFORE the first irreversible
    shell chunk write, groups SSR `B06` writes strictly by `(writer_idx, tx_id)`
    using an O(1) indexed `PendingEffectQueue` and pre-indexed declared/approved
    write-grant maps, admits each transaction atomically through
    `CheckedRelayRouter::route_store_write_batch` (retiring the writer on denial
    with zero partial delivery or broker consumption) + Verus-verified
    `O(log G)` `FM-08` `admit_ssr_replay_store_entry_sorted_counted` over
    pre-sorted approved read grants (`RelayWorkCounters` tracks queue, bucket,
    grant, and read-grant comparison work; Verus verifies membership equivalence
    and comparison bounds given sorted inputs, while initial grant-table
    construction, sorting, and deduplication in `wodget-ssr` remain unproved
    C1 host code under `W-A2`/`S-A2`), assigns a unique checked positive
    `relay_batch` ID to every emitted store-update delivery with exact
    pre-admission byte accounting, shares `Arc<str>` payloads and encodes
    borrowed `StoreUpdateRef` slices into a bounded reusable `wire_scratch`
    buffer, enforces unified per-actor (`MAX_ACTOR_REPLAY_STEPS = 1024`),
    aggregate (`MAX_SSR_REPLAY_STEPS = 16_384`), and exact HTML-script-escaped
    serialized byte limits (including escaped prefixes, envelope framing,
    commas, and `store_revisions` deltas) BEFORE fan-out delivery, and emits
    prefix-scoped per-actor replay scripts (`data-wodget-replay="a{r}"`).
  - Differential parity and live Chromium E2E tests live in
    `crates/wodget-ssr/tests/option_b_differential.rs`.

## STAGE-5-FLOW-LOWER-AND-COVERAGE

Stage 5 adds the scoped flow-lowering verification crate
`crates/flow-lower-checked/` (`FL-03` as `verified_shared_core`, and `FL-01`,
`FL-02`, `FS-01` as `verified_reference_model`; obligation status tracked in
`verification/flow-lower/theorems.json` and `verification/flow-lower/gate.json`,
conditional on `L-A1..L-A3` and `W-A1..W-A5`/`F-A1..F-A6`), wires authoritative
real-schema `FL-03` endpoint resolution into `src/flow_contract/analysis.rs`,
enforces `--flow-contract` on `--target=wasm providers-compile` and uniform
`AI-06` relay coverage across all Option B WASM emit paths, adds the
machine-checked coverage ledger (`docs/coverage-ledger.json`), and adds the
Layer 4 paired-execution differential noninterference fuzzer (C1 test evidence
only; no whole-compiler, whole-browser, or noninterference claim follows):

- **Flow-lowering checked model & authoritative real-schema `FL-03` delegation (`crates/flow-lower-checked/`, `src/flow_contract/analysis.rs`, `verification/flow-lower/`):**
  - `crates/flow-lower-checked/` defines the Verus-checked abstract lowering
    model (`model.rs`), expression/control lowering (`expr.rs`, `FL-01`,
    `verified_reference_model`), actor/state/store lowering (`actor.rs`,
    `FL-02`, `verified_reference_model`), bounded type-path walker and
    multi-actor `PlaceTable` endpoint resolution (`resolve.rs`, `FL-03`,
    `verified_shared_core`), and composed exclusion bridge (`compose.rs`,
    `FS-01`, `verified_reference_model`). `FL-01`, `FL-02`, and `FS-01` remain
    `verified_reference_model` pending production lowering correspondence with
    `src/flow_contract/lower.rs` and graph-model unification with
    `crates/flow-kernel-checked/`.
  - `src/flow_contract/analysis.rs` pre-indexes declarations and unions once in
    `Resolver::new`, interns the real admitted schema graph (`Record`, `List`,
    `Option`, `Union`, primitives, with cycle-safe named-type memoization,
    `List`/`Option` slot deduplication, and bijective segment-name interning
    reserving `OPTION_SOME_VARIANT = 1` for `"some"`) into
    `flow_lower_checked::resolve::TypeTable` (with `max_depth =
    crate::limits::flow_contract_path()`), stores real `root_ty` IDs on every
    `PortEntry` and `RequestEntry` of the full un-prefiltered `PlaceTable`,
    passes real encoded segment paths through `resolve_source_endpoint`,
    `resolve_sink_endpoint`, and `walk_type_path` on cache misses (with
    direct `port_role` calls, bounded per-analysis `BTreeMap` caches capped at
    `flow_contract_nodes()`, empty-path `PlaceTable` probes on already-validated
    paths, and Rust adapter `Seed`/`(NodeId, Vec<Seg>)` reconstruction tracked
    explicitly under premise `L-A2`, backed by a `#[cfg(test)]` cached-vs-uncached
    differential harness), while preserving distinct rejected, unseen, and
    unsupported endpoint semantics.
  - **Confinement-inventory scope decision:** `crates/flow-lower-checked/` and
    `src/flow_contract/` are governed by `verification/flow-lower/gate.json`
    (immutable source snapshot + `verification/flow-lower/function-inventory.json`)
    rather than `actor-fetch`'s runtime fetch-confinement inventory
    (`verification/actor-fetch/runtime-sources.json`).
- **Provider-neutral WASM `--flow-contract` & uniform `AI-06` enforcement (`src/backends/wasm/{bundle,mod}.rs`, `src/main.rs`, `tests/wasm_neutral_flow_contract.rs`):**
  - `--target=wasm providers-compile` enforces `--flow-contract` via
    `compile_wasm_neutral_linked_with_contract`, failing closed on violation,
    unsupported, or incomplete verdicts (non-WASM `providers-compile` remains
    rejected when `--flow-contract` is passed).
  - `emit_bundle_scoped` (`src/backends/wasm/bundle.rs`) enforces
    `verify_relay_ai06_coverage` whenever `options.per_actor_isolation` is
    `true`, covering `compile_wasm`, `compile_wasm_with_contract`,
    `compile_wasm_linked`, `compile_wasm_neutral`, and
    `compile_wasm_neutral_linked_with_contract` uniformly.
- **Machine-checked coverage ledger (`docs/coverage-ledger.json`, `src/boundary/catalog.rs`, `tests/boundary_model.rs`, `registry-check`):**
  - Classifies all 34 boundaries (`B01..B34`) and all 116 flow-path families in
    `docs/flow-path-inventory.md` under closed dispositions (`proved`,
    `eliminated_by_option_b`, `c1_tested`, `explicit_exclusion`), rejecting
    missing/extra/duplicate IDs, malformed `c1_tested` `::` symbol suffixes,
    missing test files, invalid premises, and any `proved` obligation whose
    status in `verification/*/theorems.json` is not verified.
- **Layer 4 paired-execution differential noninterference fuzzer (`crates/wodget-ssr/tests/flow_noninterference_fuzz.rs`):**
  - Deterministically synthesizes multi-actor `.wodget` programs across `Let`,
    `UserCall`, `If`, `Match`, `Record`/`List`, `Fold`, `For`, `B06`/`B07`
    relays, multi-surface layouts, and `headless` actors, compiling passing
    programs as Option B isolated WASM bundles and asserting bit-for-bit public
    equivalence across SSR queries, initial + streamed `<template data-wodget-swap>`
    slot HTML, replay JSON, broker calls, relay frames, and public WFRM DOM
    patches alongside non-vacuity checks confirming secret execution diverges
    under paired secret inputs.
  - **Runtime-driver scope:** The fuzzer's in-process Option B runtime driver
    substitutes deterministic synthetic query/mutation responses, uses the
    default `B07` invalidation tag (`when_tag = 0`, `is_late = false`), and
    does not exercise cancellation or timer effects (`EffectIntent::Cancel` /
    `EffectIntent::Timer`); it is **C1 test evidence only**, not a
    whole-runtime or whole-browser proof.

## FUNCTIONAL-PURE-CORE

The compiler resolves immutable expression locals, shallow nominal record
copies, inline collection callbacks and checked scalar operations. Copies
evaluate the base once and preserve untouched field dependencies. Flow
lowering distinguishes implicitly present record fields from option presence,
group membership and output length. Inferred grouping uses the caller's
visible records. Web and WASM enforce ordered evaluation, per-value limits
on nested callback outputs in bounded mode, aggregate result budgets
and explicit overflow behavior. No new clock, network or storage authority is
introduced. The [language rules](functional-language.md) and the Rust and
Chromium tests give C1 evidence only. Cross-browser qualification is separate.

## STD-OFFLINE-RESOLUTION

The WASM embed compiler resolves a bounded manifest and entry prelude against
a closed toolchain catalog. Only exact module bytes, zero imports, no start,
local query ports and bounded contracts are admissible. The compiler adds
typed declarations and provider metadata. It never extends actor `uses`.
The existing neutral admission and flow-contract checks still apply.
The entry may select Markdown, Sankey charts or both. Package declarations
enter only the entry's scope before module renaming. Multiple selections
combine distinct pinned bindings. After behavior expansion each resource or
action that references a standard query requires both the actor's declaration
and its policy grant. Unused standard grants and declarations add no runtime
routes or approved capabilities. All selected pins are checked, even when
unused. Imported libraries receive no implicit package names. The common
local query builder admits only the built-in contracts and supplies no
transport plan. Unselected modules add no application payload.
The embedding host supplies the matching bytes at mount. Engine behavior,
host behavior, module termination and side channels remain outside this C1
contract. [Limits and evidence](functional-package-decisions.md#p2-offline-standard-packages)
describe Markdown. [Package comparisons](standard-package-examples.md)
cover both engines, the local actor grants and the supported targets.

## IDE, Language Server (`wodget lsp`), and Agent MCP Server (`wodget mcp`) Boundary

- **Language call metadata (L5, C1).** The [free call catalog](../src/language/calls.rs)
  supplies callback shape, binding rules, signatures and profile availability
  to the frontend, IDE and read-only MCP resource `wodget://docs/builtins`.
  Schema 1 reports source arity including the callback as one argument.
  A supported profile still requires a well-typed program, approved bindings
  and the corresponding host features. Anchor calls require a registered target.
  Declarations and import aliases precede fallback names. An inline callback
  cannot bypass that binding. Typed overload resolution remains authoritative.
  No new syntax, wire tag, runtime import or policy grant follows from the catalog.
- **Shared pure-Rust incremental analysis core (`src/ide/`, `crates/wodget-ide/`):**
  - `wodget::ide` (re-exported by standalone IO-free crate `crates/wodget-ide/`)
    operates exclusively on in-memory `WorkspaceSnapshot` values with SHA-256
    content-keyed memoization, multi-error parser/checker/linker recovery
    (`parser::parse_unit_recovering`, `check::check_profile_recovering`,
    `modules::link_recovering`), UTF-8/UTF-16 source mapping, deterministic
    quick-fixes, `wodget-dom-vocab` introspection, policy/capability schema
    reporting, flow-contract endpoint/witness queries, deterministic
    in-memory `compile_summary`, and compiler-generated documentation resources.
  - Batch CLI fail-fast semantics (`parser::parse`, `check::check_profile`,
    `modules::link`) remain unchanged.
  - **Skipped checks vs. validation:** App workspaces without a valid policy
    emit `POLICY_MISSING` (`valid: false`, `semantic_checks_run: false`,
    non-empty `checks_skipped`) while preserving parse and link diagnostics;
    missing-entry workspaces emit `ENTRY_MISSING` (`valid: false`); standalone
    library-only workspaces validate syntax and module links without requiring
    an app policy (`semantic_checks_run: false`, `checks_skipped: ["policy_and_app_checks"]`).
  - **Declaration-identity symbols, capture-safe rename, and scoped flow fixes:**
    Reference resolution and workspace-wide rename track module imports,
    re-exports, aliases, lexical scopes, and exact AST token spans for
    component opening/closing tags (never raw text replacement); ambiguous
    short names (`AMBIGUOUS_SYMBOL`), unresolved import chains
    (`UNRESOLVED_IMPORT`), sibling/module collisions, and bidirectional
    lexical captures (`RENAME_COLLISION`, verified statically and by
    speculative post-edit re-indexing) fail closed before producing edits.
    Flow-contract quick fixes reuse a single `PreparedFlowAnalysis` per
    failing check pass, emit exact narrow endpoints (`field_path` including
    list segments or `capability_occurrence`), and suppress unrepresentable,
    ambiguous, `forbid`, `allow_ref`, grouped `from`, and list-structure cases.
  - **Snapshot-bound diagnostic selectors, strict JSON formatting & syntax-aware quick fixes:**
    Every diagnostic carries a deterministic snapshot-bound `diagnostic_id`
    (binding active entrypoint and effective configuration paths);
    `apply_quick_fix_targeted` requires `fix_index` plus either a nonempty
    `diagnostic_id` or both nonempty `file` and `diagnostic_code`, rejecting
    incomplete/empty selectors (`INVALID_SELECTOR`), stale IDs
    (`STALE_DIAGNOSTIC`), mismatches (`DIAGNOSTIC_MISMATCH`), and ambiguous
    legacy `(file, diagnostic_code)` calls (`AMBIGUOUS_DIAGNOSTIC`) while
    retaining unique legacy lookups. Missing-capability `uses` quick fixes
    resolve the enclosing actor by AST span and locate insertion points via
    real lexer tokens (preserving comments, strings, indentation, and CRLF,
    and suppressing duplicates or uncertain/malformed edits). `format_source`
    parses JSON with a duplicate-key-detecting visitor (`JSON_DUPLICATE_KEY`
    across every nesting level, escaped key spellings, and objects in arrays)
    before formatting or staging any file. `WorkspaceSnapshot::effective_policy_path`
    and `effective_flow_contract_path` preserve the real path of unsaved
    alternate configuration drafts separately from persisted configuration
    identity so diagnostics and flow quick-fixes target the actual buffer URI
    and closing an unrelated alternate buffer never clears the active config.
  - **Compiler-derived web fetch eligibility:** `compile_summary` derives
    `CompileTarget::Web` fetch-profile eligibility from the shared compiler
    classifier (`providers::neutral::fetch_profile::classify_ses_checked` /
    `classify_ses_inputs`). When independent provider-neutral admission
    evidence is unavailable, `compile_summary` reports `status: "incomplete"`
    with reason `"provider_admission_unavailable"` (or `"ineligible"` when a
    disqualifying host adapter or legacy transport is present) and never
    claims `"applicable_conditional"` from source pins alone.
  - Resource bounds: portable relative paths rejecting `..`, absolute paths,
    and NUL bytes; single-counted active overlay total capped at `4 MiB`;
    workspace file count capped at `1,024`; parser recovery capped at `256`
    diagnostics per file.
- **Stdio LSP (`wodget lsp`) and Agent MCP (`wodget mcp`) frontends (`src/lsp/`, `src/mcp/`, `src/main.rs`):**
  - Core `wodget lsp` and `wodget mcp` are 100% pure Rust (`unsafe_code = "forbid"`),
    strictly local and offline with zero network sockets and zero credential
    access.
  - All filesystem reads and writes are canonicalized and verified per path
    segment (rejecting symlinks, Windows reparse points, and `..` escapes) to
    remain strictly inside `--workspace`.
  - **MCP per-request refresh & transactional multi-file persistence:**
    `wodget mcp` refreshes a coherent snapshot of workspace sources, policy,
    and flow contract from disk before every workspace-dependent request
    (including `verify_synthetic_preview`) while preserving the SHA-256
    `AnalysisCache` and scoping request overlays and optional `entry`
    overrides (`diagnose` / `apply_quick_fix`) strictly to that request
    without persisting speculative overlays or mutating the default entry.
    `rename_symbol`, `format_source(write: true)`, and `apply_quick_fix(dry_run: false)`
    share a staged multi-file persistence path (`write_batch_transactional`):
    all targets are preflighted for confinement, writability, path-specific
    UTF-8 byte limits (`source_file_bytes()` for `.wodget`/`.ifc` and `4 MiB`
    for `.json`, rejecting oversized outputs with `FILE_TOO_LARGE` before
    staging), and expected content, staged into synced sibling temp files
    before any replacement, checked again immediately before each rename, and
    cleaned up on failure. Post-commit snapshot refresh failures are reported
    distinctly as `POST_COMMIT_REFRESH_FAILED` with `committed: true` and
    `committed_paths` so callers know the mutation already committed on disk.
    **Filesystem durability/atomicity limit:** standard OS filesystems do not
    provide cross-file atomic commits; if a later replacement fails after
    earlier files were replaced, `wodget mcp` attempts safe reverse rollback
    only for files whose disk content still matches what it wrote (never
    clobbering concurrent external edits), reports any `rollback_conflicts`
    and `unrecovered_paths` explicitly in the structured error, and reconciles
    the session snapshot with disk.
  - **LSP transactional synchronization, unavailable-source blocking, discovery completeness & JSON limit parity:**
    Path-specific file limits (`source_file_bytes()` for `.wodget`/`.ifc`,
    `4 MiB` for policy and flow-contract JSON including recognized alternate
    filenames) apply consistently across startup discovery, `didOpen`,
    `didChange`, `didSave`, and `didClose`, while active JSON buffers are
    single-counted against the separate `4 MiB` aggregate overlay budget and
    updated all-or-nothing. Startup discovery counts distinct eligible source
    and selected configuration files against the `1,024`-file cap (ignoring
    skipped/non-eligible files), propagates configuration registration errors,
    and fails `initialize` visibly with `WORKSPACE_FILE_LIMIT` on genuine
    overflow across both CLI-pinned and client-selected roots so partial
    workspace-wide renames cannot execute. Oversized active configuration and
    source files surface explicit `FILE_TOO_LARGE` diagnostics instead of
    being silently treated as absent or retaining discarded overlays; closing
    an oversized source invalidates both the overlay and stale persisted copy
    and retains an explicit unavailable-source state blocking direct edits and
    dependent cross-file renames/code actions until valid content is loaded
    while keeping unrelated synchronized files usable. Rejected `didOpen`/`didChange`
    notifications emit visible `window/showMessage` and `window/logMessage`
    notifications, preserve prior consistent state, and mark the document
    desynchronized so subsequent incremental ranged edits and stale edit
    requests (`prepareRename`, `rename`, `formatting`, `codeAction`) fail
    closed (`DOCUMENT_DESYNCED`) — and cross-file workspace edits are rejected
    as a unit (`rename`) or suppressed in full (`codeAction`) if any target
    file is desynchronized — until full-text `didChange`, `didSave`, or
    `didClose`/reopen restores synchronization. `didClose` reconciles with
    disk and clears discarded unsaved or externally deleted policy and
    flow-contract state. `textDocument/codeAction` deduplicates by canonical
    edits so identical titles at distinct ranges survive.
  - `--readonly` disables write modes for `apply_quick_fix`, `format_source`,
    and `rename_symbol` while preserving read/dry-run queries.
  - Stdio JSON-RPC framing validates `<= 8 MiB` frame limits before allocation
    and isolates internal panics at the request boundary (`-32603`) without
    corrupting session state.
- **Opt-in synthetic browser preview (`src/mcp/browser_preview.rs`, `--enable-browser-preview`):**
  - `verify_synthetic_preview` is hidden from `tools/list` and rejected on call
    unless `wodget mcp` is explicitly launched with `--enable-browser-preview`.
  - Compiles in-memory, serves only ephemeral loopback (`127.0.0.1:0`) assets
    and local synthetic fixture responses with strict `self`-only CSP, blocks
    all non-loopback requests via Chromium host resolver rules and CDP
    `Fetch.enable` interception (`BlockedByClient`), and enforces bounded
    timeouts with RAII browser/profile teardown.
  - All IDE/LSP/MCP/browser-preview guarantees are **C1 test evidence only**;
    no formal proofs or whole-browser security claims apply.

## STATIC-CSS-AND-WCAG-TOOLING

[C4 document metadata](c4-locale-scope.md) is fixed at build time.
`document.language` and `document.direction` select the standalone HTML
root independently of UIX numeric formatting. The checked program, ledger
and WASM manifest carry the same selection. SSR applies it before bootstrap.
Hosts own the enclosing language and direction of embedded output. Omitting
the option preserves the English root and effective LTR direction.

For Web/SES and static Web, a UIX-13 formatter failure during candidate
view evaluation restores the current action's local actor and component
writes since the previous render. Each cell keeps its first value, and a
newer independent write takes precedence. Revisions advance on restoration.
The rejected candidate drops queued outputs and the scheduler refreshes
the restored view. This does not undo store writes, external effects or
earlier committed renders. Other view faults retain the existing UIX
recovery behavior.

C1 static CSS containment/security tooling and 3-tier WCAG 2.2 AA compliance
tooling (`docs/css-i18n-a11y-spec.md`, Parts A and C; strictly C1 test evidence
only, carrying no whole-browser, whole-compiler, or formal accessibility proof
claim):

- **Compile-time `scoped style { ... }`, `isolated_style`, typed `tokens { ... }`, and `--strict-css` (`crates/wodget-dom-vocab/src/lib.rs`, `src/backends/web/styles/{scoped,tokens,strict}.rs`, `src/backends/web/styles.rs`, `src/backends/web/admission.rs`, `src/backends/web/css.rs`, `src/backends/wasm/{bundle,mod}.rs`):**
  - `crates/wodget-dom-vocab` admits the controlled `data-w-s` compile-time
    scope token attribute under strict ASCII token validation
    (`is_safe_scope_token_value`, max 32 bytes, lowercase alphanumeric + `-`/`_`),
    preserving `DOM_VOCAB_ABI_VERSION = 1` and all reserved `data-wodget*`
    protections. Author-authored `data-w-s` attributes (static or dynamic,
    ASCII case-insensitive) are rejected fail-closed before compiler scope
    stamping (`STYLE_SCOPE_RESERVED_ATTR`) and in dynamic admission.
  - `scoped style { ... }` inside components and actor `style`/`scoped style`
    blocks (for non-isolated actors) stamp deterministic SHA-256
    `data-w-s="s<10-hex>"` attributes onto owned AST elements (including
    component-owned `<slot>` fallback descendants while preserving caller
    ownership of supplied fills) before IR lowering, producing identical DOM
    attributes in SSR HTML, WASM VDOM, and Classic Web with zero runtime JS
    cost. Selectors are rewritten cleanly across combinators, pseudo-classes,
    pseudo-elements, `@media`, `@container`, and `@keyframes`, while
    global-targeting selectors (`:root`, `html`, `body`) and `@parameter`
    declarations inside scoped/actor style blocks are rejected
    (`SCOPED_STYLE_GLOBAL_SELECTOR`).
  - Actors declaring `isolated_style` emit `contain: layout style paint;` on
    their static `[data-wodget-slot="..."]` (or `[data-compartment="..."]`) root
    and confine actor CSS rules to their slot root, ordered before child
    component `scoped style` rules so parent slot styles cannot clobber child
    component scoped rules.
  - Typed `tokens { light { ... } dark { ... } }` blocks statically parse hex
    (`#rgb`, `#rrggbb`) and `rgb(...)` color tokens, enforce declaration
    budgets and validated `var(--...)` resolution (`STYLE_VALUE`), resolve
    `var(--alias[, fallback])` chains transitively per effective theme (`light`
    and `dark = light overlaid with dark` in cascade order, clearing inherited
    light colors whenever dark overrides a token to a non-color/unresolved value
    and recording unresolved contrast honestly as `"unresolved"` in the WCAG
    ledger rather than `"pass"`), and emit `:root` and
    `@media (prefers-color-scheme: dark)` CSS custom properties identically in
    Classic Web and WASM.
  - Opt-in `--strict-css` (enforced uniformly across Classic Web and all public
    WASM emit entry points including `emit_bundle`, `emit_bundle_with_approval`,
    `emit_neutral`, `emit_wasm_linked_checked`, and `compile_wasm_neutral`)
    rejects attribute-value exfiltration selectors (`[attr^=...]`, `[attr*=...]`,
    `[attr$=...]`, `[attr~=...]`, etc.), external unapproved `url(...)`, and
    unconfined `position: fixed` / non-trivial `z-index` layering outside
    explicitly declared `<actor-slot name="..." overlay="true" />` slots (with
    multi-surface actors permitted only when every targeted slot is declared
    `overlay="true"`, never via slot-name heuristics) or positive top-level
    native `dialog` / `[popover]` (`[popover]`, `[popover="auto"|"manual"|"hint"]`,
    admitted through the regular CSS selector grammar across global, scoped, and
    isolated styles) rightmost target compounds (rejecting `:not(dialog)`,
    `:not([popover])`, `:has([popover])`, invalid popover values, quoted
    attribute values, and descendant escapes; evaluating BOTH all case-sensitive
    custom property definitions AND any `var(--name, fallback)` fallback with
    fail-closed bounds), while admitting `@keyframes`, `transition`,
    `@container`, and CSS logical properties.
  - A shared custom-property definition model (`collect_custom_properties`)
    unifies light/dark `tokens {}`, ordinary and scoped `style {}` custom
    properties, and typed `@parameter` declarations across variable-reference
    validation, `translate` Z-component expansion, typed-parameter alias
    propagation / redefinition rejection, and `--strict-css` indirection checks.
    Typed `@parameter` declarations are restricted to top-level global scope
    and rejected inside `@media`, `@container`, mixed `@media`/`@container`
    nesting, `@keyframes`, and scoped/actor blocks across Classic Web and WASM.
  - The syntax-only formatter (`src/language/formatter/mod.rs`) supports global
    `style`, component `scoped style`, actor `style`/`scoped style`,
    `isolated_style`, `<actor-slot name="..." overlay="true" />`, and flat or
    nested `tokens { light { ... } dark { ... } }` blocks with semantic
    round-trip and idempotency checks.
- **Tier 1 Static WCAG 2.2 AA Checker, Tier 3 `wcag-ledger.json`, Accessible Primitives, and Tier 2 Real-Chromium Suite (`src/analysis/{a11y,a11y_contrast,a11y_keyboard,a11y_names}.rs`, `src/main.rs`, `libraries/ui/{dialog,accordion,menu,tree-view,live-announcer,a11y}.wodget`, `src/backends/wasm/dom_shell/{core,hydrate}.rs`, `src/backends/web/dialogs.rs`, `tests/{wcag_a11y,a11y_primitives,css_wcag_browser}.rs`, `crates/wodget-ssr/tests/css_wcag_ssr_browser.rs`):**
  - Static checker evaluates all 11 WCAG 2.2 AA rules (`A11Y_IMG_ALT`,
    `A11Y_SVG_LABEL`, `A11Y_CONTROL_LABEL`, `A11Y_INTERACTIVE_NAME`,
    `A11Y_TABLE_HEADER`, `A11Y_HEADING_ORDER`, `A11Y_CLICKABLE_NON_INTERACTIVE`,
    `A11Y_POSITIVE_TABINDEX`, `A11Y_ARIA_VOCAB`, `A11Y_PAGE_METADATA`,
    `A11Y_TOKEN_CONTRAST`) in both AST and lowered IR across `if`, `match`,
    `each`, and `slot` fallbacks:
    - `A11Y_PAGE_METADATA` reports an authored main landmark inside the
      default generated main. The AST checker also recognizes a static
      `role="main"`. Existing DOM admission rules still apply. Custom
      layouts require one authored main landmark. Web, WASM and SSR use a
      neutral `div#app` in that case so the layout supplies the landmark.
    - `A11Y_TOKEN_CONTRAST` (`src/analysis/a11y_contrast.rs`, UTF-8-safe
      `var(...)` parsing in `src/backends/web/styles/tokens.rs`) parses real
      emitted selectors (including `scoped::rewrite_selector` output), evaluates
      exact CSS specificity `(a, b, c)`, source order, two-layer `:root`/
      `<html>` vs `<body>` inheritance (never collapsing `body` into `:root`),
      real DOM-stack element matching across global/scoped/actor-isolated rules,
      and split foreground/background rules (including ancestor backgrounds),
      uses memoized and work-budgeted conditional variable resolution
      (`DEFAULT_CONTRAST_WORK_BUDGET`, never caching active cycles) to avoid
      exponential blowup, emits source-located diagnostics for statically
      established failures, and records ambiguous conditional
      (`@media`/`@container`), over-budget, cross-selector, or non-opaque/
      unsupported color combinations honestly as `unresolved` in Tier 3 (never
      reporting pass from a stale token value).
    - `A11Y_CLICKABLE_NON_INTERACTIVE` (`src/analysis/a11y_keyboard.rs`) uses
      bounded polarity-, source-, effect-, and focus-aware analysis keyed to
      actual `event.key` / `KeyEvent` / `TextKeyEvent` sources (following
      bounded helper calls): custom clickable controls require interactive
      semantics, reachable keyboard focus (`tabindex="0"` or non-constant-negative
      roving `tabindex`), and positive-polarity Enter/Space activation whose
      effects overlap `on:click` (rejecting negated conditions, unconditioned
      effects, no-ops, and key literals in unrelated data); managed composites
      require both reachable entry and actual DOM focus movement (`focus_requested`
      or `focus` host adapter invocation) or Arrow-key updates to a state
      referenced by dynamic `aria-activedescendant`, with uncertain handlers
      recorded in Tier 3 `composite_widgets` and never granted a verified pass.
    - `A11Y_CONTROL_LABEL` & `A11Y_INTERACTIVE_NAME` (`src/analysis/a11y_names.rs`)
      use three-way accessible-name evaluation (`NonEmpty | Empty | Unresolved`)
      with scoped `aria-labelledby` target resolution (cycle-guarded, rejecting
      conditionally-absent targets and empty referenced subtrees) and DOM-aligned
      `scopeId` boundaries for static `id`/`for` matching (matching
      `src/backends/web/dom.rs` `localId` scoping across components, fragments,
      and `#each` rows while preserving exported ref aliases, keyed refs,
      wrapping labels, and independent `aria-label` fallbacks). Known reachable
      empty names fail; unknown runtime names appear with `"unresolved"` Tier 1
      rule status and `tier3_human_review.unresolved_names` entries, preventing
      `tier1_static.passed` from silently reporting `true`.
    - `A11Y_HEADING_ORDER` and the Tier 3 heading inventory traverse headings in
      composed document order, resolving `<actor-slot name="..." />` to its
      checked actor surface in place and computing a finite 7-bit heading
      fixpoint across repeated `#each` iterations without duplicate diagnostics
      or duplicate Tier 3 entries.
    - Every finding attaches `wcag_sc` and `quick_fix` diagnostic metadata
      (warnings by default; hard compile errors under `--require-wcag-aa`).
  - `--a11y-report <path>` finalizes the ledger via `WcagLedger::finalize_for_mode`
    (stamping `severity: "error"` on genuine violations when `--require-wcag-aa`
    is set and `"warning"` in default mode) and writes deterministic
    `wcag-ledger.json` before `--require-wcag-aa` rejection (only when
    `violation_count > 0`, preserving unresolved-only parity) and before
    publishing output directories across `check`, `compile`, `compile-web`,
    `compile-wasm`, `compile-wasm-embed`, and `--target=wasm providers-compile`.
    It combines Tier 1 static results, Tier 2 structured Chromium layout slots
    (explicit per-check status `pass | fail | partial | unresolved | not_run`
    plus `scope`/`conditions` metadata with strict aggregate rollup that never
    claims `"pass"` when any check is `fail`, `unresolved`, `partial`, or
    `not_run`), and a Tier 3 human-review checklist of actual app `alt` texts,
    headings, link names, error copy, composite widgets, unresolved static
    contrast items, and unresolved dynamic accessible names (`unresolved_names`).
  - The [editor review](accessibility-evidence.md) reads the same effective
    sources as ordinary diagnostics. WCAG criteria and remediation guidance
    travel with source locations. Only explicit requests promote static
    findings or enforce strict CSS. LSP and MCP return reports in memory.
    Only parse errors in reachable files prevent a ledger on an otherwise
    checked entry. Strict CSS uses linked styles even when type checking fails.
    Skipped checks are explicit. CLI static Web compilation runs the same
    gates before emitting files. Report and bundle paths must be disjoint.
    Browser and human results stay separate.
  - Standard accessible composite primitives (`<Dialog>`, `<Drawer>`, `<Tabs>`,
    `<Accordion>`, `<Menu>`, `<Combobox>`, `<TreeView>`, `<LiveAnnouncer>`)
    compose native `<dialog>`/Popover/`inert`, pure actor state, roving
    `tabindex`, Arrow/Home/End/Escape/typeahead navigation, focus restoration
    on modal close, `[hidden] { display: none; }` collapse guarantees on menu
    and accordion panels, an input-driven early-stopping ancestor visibility
    fixpoint with hoisted `visible_rows` in `<TreeView>` (supporting deep
    16+-level hierarchies without a hardcoded depth cap while deterministically
    hiding collapsed subtrees, missing parents, non-expandable parents, and
    cycles and omitting `aria-expanded` on leaf nodes), and live-region updates
    (`aria-live="polite"|"assertive"` plus implicit `role="status"|"alert"|"log"`)
    gated across `OP_SET_TEXT`, `OP_SET_ATTR`, `OP_REMOVE_ATTR`, and
    `OP_INSERT_CHILD` (including newly created live-region roots and ordinary
    subtrees containing nested live regions) behind `HydrationGate === Live`
    with bounded per-parent logical pending child tracking
    (`MAX_PENDING_DEFERRED_NODES = 16384`), unified structural-before-listener/activation
    hydration flush order in both per-actor and legacy paths. Connected text,
    role and aria-live writes coalesce by node and field during the hold.
    The staged publisher checks for unchanged values at release. Actor
    reset, failed confirmation and disposal discard pending writes.
    In `dom_shell/assets/core/control_helpers.mjs`, `canInsertIntoParent`
    allows an actor root as a parent while `canMutatePatchNode` rejects
    direct changes to it. Deferred writes still check disposal, stale
    nodes and actor ownership (`AI-03`).
  - Automated headless Chromium tests verify zero cross-actor style bleed,
    SSR/WASM hydrated computed-style parity, `HydrationGate` live-region
    deferral across both batched production and genuine multi-frame pending
    paths (including 80+ bulk siblings, newly inserted live subtrees, interactive
    controls inside deferred subtrees, negative `confirmReplay => false`, and
    post-disposal controls), independent per-property regression enforcement
    with explicit coverage thresholds and narrowly documented per-element
    baselines on `examples/crm` and `examples/document-editor` (allowing
    improvements and rejecting any newly failing element even at unchanged
    total counts), 320px reflow (1.4.10) separately from independent-baseline
    200% root text scaling (1.4.4 — verifying actual rendered text & control
    scaling with no auto-scaled shortcut) and `640x400@2x` viewport/DPR
    emulation (switched dynamically via CDP after capturing the 100% baseline
    and honestly recorded as `partial` because CDP does not expose native
    browser page zoom), comprehensive `TreeWalker(SHOW_TEXT)` contrast with
    exact nested stacking-group opacity compositing (applying each opacity
    boundary once to both background and text samples, excluding disabled
    incidental controls transparently, and reporting gradients/images/filters/
    blend modes honestly as `unresolved`, 1.4.3), genuine unfocused-baseline vs
    focused delta rejecting unchanged permanent outlines and transparent
    indicators across full CDP `Tab` sweeps beyond 6 stops with honest coverage
    reporting (2.4.7) separately from `elementFromPoint` focus obstruction
    (2.4.11), full visible interactive target population via rendered geometry
    and computed styles including `position: fixed` controls (2.5.8),
    action-triggered status mutation with explicit Tier 3 AT scope (4.1.3), and
    16-level deep `<TreeView>` + primitive keyboard/focus restoration (C1 test
    evidence only; full WCAG compliance cannot be claimed from static checks or
    browser fixtures alone).





