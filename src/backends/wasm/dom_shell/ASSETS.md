# Auditing the DOM shell

Start at [the Rust selector](../dom_shell.rs). It selects complete fragments
by feature mask and protocol before Oxc runs. The compiler embeds the files
with `include_str!`. No extra fetch, external compiler or runtime template
loader is involved. These files are inputs to the shipped JavaScript, HTML
and CSS. Count the assembled output when assessing browser responsibilities.

For live announcements follow [staged commands](assets/staged/apply.mjs)
through the [hydration queue](assets/core/stage_listeners.mjs) to
[release](assets/staged_hydration/flow.mjs). A pending insertion may be an
anchor for a later frame. Check the actual actor, parent, node and sibling
again before insertion. Disposal, replacement and failed confirmation must
discard pending changes. The CSR-only selector omits the hydration queue.
The [browser cases](../../../../crates/wodget-ssr/tests/css_wcag_ssr_browser.rs)
exercise the local staged runtime when `WODGET_TEST_STAGED_HOST=1` and
`WODGET_BROKER_WASM` points to a `candidate-host` build.

| Review area | Sources under `assets/` | Rust assembly |
| --- | --- | --- |
| Page, CSP, preloads and base CSS | `page/` | [bundle](../bundle.rs) |
| Broker functions required at startup | `core/module_validation*.mjs`, `core/*_exports.mjs` | [validator](core.rs) and [packaging tables](../bundle.rs) |
| Mount, disposal and excluded features | `loader/`, `lifecycle/`, `absent/` | [lifecycle](lifecycle.rs) and selector |
| Isolated host wire, commands and acknowledgements | `host/`, `staged/` | [codec](host.rs), [staged](staged.rs) |
| DOM, native event sampling and writers | `core/`, `attributes/`, `events/` | [core](core.rs), [events](events.rs) |
| Adoption, replay and early edits | `hydrate/`, `staged_hydration/`, `stream_swap/` | [hydration](hydrate.rs), [staged hydration](staged_hydration.rs), [journal](stream_swap.rs) |
| Effect drivers | `registration/`, `dispatch/`, `caps/`, `history/`, `services/`, `timers/` | selector and corresponding Rust modules |
| Lazy modules and document bridge | `adapters/`, `adapters/editor/` | [adapter table](../dom_shell.rs), [editor selection](documents.rs) |
| Editor commands and undo | `adapters/editor/*_staged.mjs` | [document model](../../../../crates/fetch-broker-wasm/src/host_wire/views/editor.rs) |
| Staged decisions | `staged/`, `staged_hydration/` | [WHST dispatch](../../../../crates/fetch-broker-wasm/src/host_wire.rs) |
| Shared VM | `legacy/` and shared fragments | [legacy](legacy.rs) |
| Cached Oxc output by mask | `precomputed/` | [cache index](precomputed.rs) |

The streaming renderer has its own [HTML templates](../../../../crates/wodget-ssr/src/shell/)
and [escaping and replay byte accounting](../../../../crates/wodget-ssr/src/stream.rs).
Review each insertion in context. Manifest and replay JSON require script-safe
encoding. Rendered chunk HTML comes from the validated renderer.

## Where to look for remaining decisions

See the [decision audit](../../../../docs/pre-stage-6c-dom-shell-audit.md)
for migration priorities and the [source register](../../../../docs/pre-stage-6c-dom-shell-register.md)
for the disposition of each asset, including optional and compatibility code.

Use these entry points when reviewing the staged path. The right column
lists work that remains open or requires a specific host assumption.

| Entry point | Keep next to the native object | Decision to check |
| --- | --- | --- |
| [Pinned loader](assets/loader/pinned.mjs), [instance checks](assets/loader/validate_pinned.mjs) and [actor capabilities](assets/core/staged_isolation_check.mjs) | Inspect the actual WASM exports, memory and capability flags | The staged loader parses the optional capability mask once. [Rust packaging](../bundle.rs) lists mandatory relay exports. [Registration cases](../../../../crates/wodget-ssr/tests/pre_stage6_browser/host_registration.mjs) remove exports one by one before publication. |
| [Host snapshot](assets/loader/staged_config.mjs), [registration](assets/registration/staged_host.mjs) and [live calls](assets/core/admit_host.mjs) | Capture both tables before yielding and use the returned IDs for the corresponding names | [Rust registration](../../../../crates/fetch-broker-wasm/src/unified.rs) assigns IDs and checks scoped grants. [Adapter classification](../../../../crates/wodget-dom-vocab/src/host.rs) controls replay. Review the effective manifest's origin and the real adapter invoked. The older JS policy lives in [immediate registration](assets/registration/immediate_host.mjs) and [immediate policy](assets/registration/immediate_policy.mjs). |
| [Native observation](assets/staged/session.mjs) and [listener replacement](assets/staged/apply.mjs) | Sample the event before it expires, report queue length, apply synchronous flags and recheck live listener identity on drain | [Rust nested input](../../../../crates/fetch-broker-wasm/src/host_wire.rs) checks the writer ticket, target, allowed event, cancelability and queue bound. Review synthetic focus transitions and disposal during capture in the [browser fixture](../../../../crates/wodget-ssr/tests/pre_stage6_browser/reentrant_write.mjs). |
| [Live ownership](assets/core/mount_dom_helpers.mjs) and [writes](assets/staged/apply.mjs) | Check the real node, parent, sibling and root immediately before a write | Logical ownership and order come from the broker. A live discrepancy must report failure and fence the affected scope. |
| [Surface registration](assets/staged/named_slots.mjs), [early swaps](assets/staged_hydration/early_adoption.mjs) and [shared subtree observations](assets/hydrate/serialize_subtree.mjs) | Match live elements and observe their attributes, text and children | Rust resolves prebind ownership from the observed slot name. [Mounted swaps](assets/staged_hydration/swap_registration.mjs) carry an actor binding. Check implicit slot selection, callback lifetime and physical root identity. |
| [Replay scripts](assets/staged_hydration/scripts.mjs) and [delivery](assets/staged_hydration/flow.mjs) | Report script attributes, text and other roots, deliver admitted rows unchanged | [Rust decoder](../../../../crates/fetch-broker-wasm/src/host_wire/scripts.rs) selects scripts, checks envelopes and derives recovery rows and plan bytes. [Rust preflight](../../../../crates/fetch-broker-wasm/src/host_session/hydration.rs) checks strict transaction grouping before the first actor starts. |
| [Early edit journal](assets/stream_swap/shared_prehydrate_journal_js.mjs) and [observations](assets/staged_hydration/edits.mjs) | Capture edits, measure UTF-8, replay on real controls | The hydration session requires three ordered snapshots within both quotas before strict release. Check registration on late mounts and edits during confirmation and preload. |
| [Trusted provider](assets/staged/trusted.mjs), [data check](assets/caps/check_data.mjs) and [response budgets](assets/caps/mount_response.mjs) | Invoke the provider, capture failures and enforce data-only snapshots | Rust [matches completions](../../../../crates/fetch-broker-wasm/src/host_transport/response.rs) and [classifies uncertain mutations](../../../../crates/fetch-broker-wasm/src/host_transport.rs). The [older provider driver](assets/caps/mount_js_caps.mjs) remains in the immediate and legacy profiles. |
| [Staged credentials](assets/staged/credentials.mjs), [origin](assets/caps/credential_origin.mjs) and [wire format](assets/caps/credential_wire.mjs) | Acquire host data, inspect descriptors without reading accessors, mask values and build outbound headers after Issue | Rust [checks policy and injection](../../../../crates/fetch-broker-wasm/src/unified.rs). Preserve duplicate names for checking. Compare the [immediate driver](assets/caps/immediate_credentials.mjs) only on a separate mount. |
| [Direct](assets/staged/direct.mjs), [confined WASM](assets/staged/confined.mjs) and [shared dispatch](assets/staged/one_shot.mjs) | Prepare credentials, materialize headers, call fetch, observe the actual receipt and release the deadline | Check Open, Issue and Return order. The [plain HTTP table](assets/staged/http.mjs) comes from [the Rust vocabulary](../../../../crates/wodget-dom-vocab/src/host.rs). For Wire v2 follow the [status and body observations](#following-one-wire-mutation). Only Rust overrides failures for uncertain mutations. |
| [Physical reader](assets/staged/packets.mjs), [confined streams](assets/staged/confined_stream.mjs) and [direct NDJSON](assets/staged/direct.mjs) | Read packets, drive the synchronous capability ABI, cancel unread bytes and release the lock | Rust issues direct item credits and confined slice and item credits. It checks buffered packet lengths per dispatch and single-result decoder cardinality after browser EOF. Review [buffered](../../../../crates/wodget-ssr/tests/pre_stage6_browser/transport.mjs) and [live](../../../../crates/wodget-ssr/tests/pre_stage6_browser/transport_stream.mjs) cases separately. |
| [Shared channel](assets/host/bridge.mjs), [hydration](assets/host/hydration.mjs) and [network](assets/host/network.mjs) | Encode request fields and copy checked replies | The compiler selects whole optional functions at assembly. The channel and its memory stay inside the shell. |
| [Resource release](assets/staged/effects.mjs) and [relay delivery](assets/staged/relays.mjs) | Clear native handles and deliver bytes to the selected instance | Check cancellation during a batch, stale revisions and exact recipient order against the Rust trace. |

## Binary helpers by feature

[The core selector](core.rs) formats [the two classes](assets/core/binary.mjs)
with whole [request methods](assets/core/request_writers.mjs) and
[response methods](assets/core/response_readers.mjs) for network-capable
or immediate profiles. A staged profile without either network driver
still writes grants and native events. Its [local reader](assets/core/local_observation.mjs)
consumes the tag for ambient denial and disposal, plus a slot for Enter.
The [WASM resource helpers](assets/core/wasm_resources.mjs) follow the
classes on both paths. Review the formatted module in the shell audit.
The reference build must remain byte-identical.

## Following a credentialed request

Start with [the declaration and acquisition steps](assets/staged/credentials.mjs).
[The budget adapter](assets/staged/request_budget.mjs) reports lengths
and the canonical URL to [Rust](../../../../crates/fetch-broker-wasm/src/transport.rs)
before acquisition. The browser stores the returned base charge and
unbounded flag on this request's private policy record. The masked
injection check consumes that record. The [immediate budget check](assets/caps/immediate_request_budget.mjs)
belongs to the reference profile.

## Following one Wire mutation

The [compiler](../../../providers/wire.rs) and
[broker](../../../../crates/fetch-broker-wasm/src/host_transport/response.rs)
use the [same status vocabulary](../../../../crates/wodget-dom-vocab/src/host.rs).
The [route writer](assets/staged/network.mjs) encodes rows in manifest
order at Bind. The [direct driver](assets/staged/direct.mjs) submits the
status before reading a body. A matched refusal resolves uncertainty
even if the body later fails. The [reader](assets/staged/packets.mjs)
charges packets to attempt one. After strict UTF-8 decoding the driver
reports the trimmed-empty flag. Check that the broker returns a one-based
row only once and that the driver preserves the original JSON bytes
through the tagged actor call. The actor checks the exact numeric value.
Compare the [paired receipt cases](../../../../crates/wodget-ssr/tests/pre_stage6_browser/wire_receipts.mjs).

## Following one confined result

Start in [dispatchConfined](assets/staged/confined.mjs). A chunk-only
capability serving a query or mutation takes the buffered path.
[readPackets](assets/staged/packets.mjs) reports each native read
before copying it. At EOF [bufferConfined](assets/staged/confined_stream.mjs)
passes the joined length to the broker and feeds only the indicated slices.
[Effects::body](../../../../crates/fetch-broker-wasm/src/host_effects.rs)
selects the protocol by registered driver and actor operation kind.
[Attempts::decode_single](../../../../crates/fetch-broker-wasm/src/host_transport.rs)
authorizes slice lengths, charges items and withholds value delivery
until exactly one item and decoder completion. The browser reports the
decoder outcomes, including items produced by empty input, and keeps the
first item's text. An applicable [response rule](../../../../crates/fetch-broker-wasm/src/host_transport/response.rs)
can still deny delivery. Live actor streams instead use `Body::confined`
to earn one delivery credit per item.

## Reviewing a publication

Use the [language and host split](../../../../docs/pre-stage-6c-dom-shell-spec.md#31-which-decisions-belong-in-rust)
when assigning behavior. For example, trace publication from
[`HostSession::finish`](../../../../crates/fetch-broker-wasm/src/host_session.rs)
through the [wire writer](../../../../crates/fetch-broker-wasm/src/host_wire.rs),
[acknowledgement reader and hook](assets/staged/apply.mjs) and
[stats snapshot](assets/lifecycle/staged_stats.mjs). The browser reports
its live node handles. The broker calculates the counter deltas.

## Validation and fault handling

Read the [staged broker validator](assets/core/staged_exports.mjs)
and [actor validator](assets/core/staged_isolation_check.mjs) as full
functions. The one identifier `__BROKER_FUNCTIONS__` is replaced with
the Rust packaging table serialized as JSON. The [ABI helpers](assets/core/module_validation_end.mjs)
are shared. The immediate profile carries its own complete validators
until promotion so the pinned reference source remains stable.

Follow [an isolated fault](assets/core/mount_retire.mjs) through the
[broker retirement call](assets/core/broker_retire.mjs) and local
resource cleanup. The [immediate profile](assets/core/immediate_fault_reset.mjs)
also resets the old DOM interpreter. An independent parser test covers
each of these source files before assembly.

## Editing

Some files are fragments of a function or document. Read them at the
`include_str!` call site. Files passed to Rust formatting macros use
`{name}` or `{}` for substitutions and double literal braces. Other files
are inserted verbatim. Leading spaces and final newlines affect source
digests. Wire tags, payload layouts and limits come from the Rust vocabulary.

1. Change the source fragment and its Rust selector or typed arguments together.
2. For cached masks, refresh with
   `cargo test --locked --lib regenerate_precomputed_shell_variants -- --ignored`.
   The cache parity test checks the raw digest and live Oxc output for each mask.
3. Review the source diff and regenerate the candidate source inventory with
   `cargo run --locked --manifest-path harnesses/release-hardening/Cargo.toml -- fetch-inventory .`.
   Both asset trees are included. A matching digest is evidence of identity only.
4. Run the emitter, inventory and affected real-browser cases. The ignored
   `export_shell_audit` test writes assembled modules under `target/6c-audit/`
   for comparison. Keep browser behavior claims at C1.
