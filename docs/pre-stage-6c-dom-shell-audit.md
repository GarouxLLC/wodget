# Remaining DOM shell decision audit

This is the original source audit at `bf1f4d1`. Use the [conversion and review record](pre-stage-6c-conversion.md) to locate current code and remaining browser responsibilities.

**Recommendation.** Move strict hydration admission, replay decoding and
provider outcome selection into Rust first. They determine which work is
allowed and which result the app sees. They do not require a new round trip
for every DOM write. Preserve the single acknowledgement per frame. Measure
the cost of changing how commands cross the boundary separately.

This is a static audit of the last matched 6C candidate at `bf1f4d1`.
The immediate shell remains the default. The [source register](pre-stage-6c-dom-shell-register.md)
links each source input to its responsibilities. The [implementation spec](pre-stage-6c-dom-shell-spec.md)
defines the target. The [paired results](pre-stage-6c-benchmarks.md#current-comparison-with-credential-receipts)
describe this build. No proposed move is counted as implemented here.

## What stays, what moves, what to measure

Classify decisions inside functions. For example, the same listener reads
a real event, applies a value rule and calls the actor. Only the value rule
is independent of the browser. A single percentage of “movable lines”
would assign all three operations to the same owner.

| Area | Keep at the JS boundary | Clearly move to Rust | Decide by timing |
| --- | --- | --- | --- |
| [Startup and lifetime](pre-stage-6c-dom-shell-register.md#startup-binding-and-lifetime) | Fetch, Web Crypto, compile, instantiate, inspect real exports, bind opaque objects, cancel and detach | Compile the expected version, pin, feature and authority tables. Check supplied metadata against them once | Prepacked tables, module cache and per-mount setup |
| [Frame and effects](pre-stage-6c-dom-shell-register.md#abi-registration-and-frame-execution) | Recheck live ownership, execute DOM writes, report failure index, preserve native handles during reentry | Normalize layout and slot plans, operation variants, activation dependencies and fault scope decisions | Command materialization, bulk observations, counters and relay delivery granularity |
| [Input and services](pre-stage-6c-dom-shell-register.md#input-and-built-in-browser-services) | Sample events, IME, validity, focus and user activation. Call browser services | Range, date, selection and form rules, route and link policy, key scopes and reply codes | Input representation, synchronous correction and form observation batches |
| [Transport](pre-stage-6c-dom-shell-register.md#fetch-credentials-and-capabilities) | Inspect JS objects, handle secret values, read streams, abort, invoke the actual provider | Resolve effective limits, driver eligibility, completion shape, error precedence and remaining status rules | Buffer copies, chunk credit granularity, object snapshot batches and incremental decoding |
| [Hydration](pre-stage-6c-dom-shell-register.md#hydration-early-streaming-and-recovery) | Capture early edits and swap nodes, call the confirmation hook, recheck actual node identity, restore focus | Check replay envelopes and strict edit budgets, decide release order and recovery scope | Replay representation, observation sizing, subtree walks and edit summaries |
| [Six optional adapters](pre-stage-6c-dom-shell-register.md#optional-adapters) | Pointer capture, contenteditable, selection, canvas drawing, image objects, module lifetime | Document operations and history, permitted actions, semantic snapping and allowed resource keys | Geometry, physics, hit tests, selection mapping, document deltas and tile cache strategy |

**What “keep” means.** Direct access to browser objects and the event stack
requires a browser binding in this architecture. An imported WASM function
would still call that binding. Memory copies, native exception handling,
descriptor inspection, cleanup and small generated codecs are usually best
kept beside it. They are still part of the trusted host surface. Only the
compiler knows a static feature mask. Only the executing host can observe
which object is connected or whether a browser call actually succeeded.

**Where Rust runs.** Put immutable facts in compiler output, value and
language rules in the actor or shared value crate, and permission, budget,
order and recovery transitions in the broker. Build one executable Rust
decision for native C1 tests and WASM. Carry observations on existing
calls where possible. Before the first trusted WASM instance exists, keep
the checks that authorize its loading in the loader. Never rely on a module
to authenticate itself.

## Highest-value removals

### 1. Strict hydration and early input

[The queue](../src/backends/wasm/dom_shell/assets/events/hydration_events.mjs)
still handles encoded, JSON, focus-within, activation and journal records.
The staged producer enqueues only journal edits. The three activation
producers in [the old interpreter](../src/backends/wasm/dom_shell/assets/core/mount_apply_before_bind_ops.mjs)
still matter to compatibility paths. Staged activation instead uses
[applyFrame](../src/backends/wasm/dom_shell/assets/staged/apply.mjs) and
the deferred activation list. Split by profile before deleting branches.

[The early journal](../src/backends/wasm/dom_shell/assets/stream_swap/shared_prehydrate_journal_js.mjs)
coalesces by control ID and radio group. Its insertion path has no explicit
aggregate cap on distinct IDs or retained value bytes. The later strict
queue checks do not bound earlier retention. Keep a physical capture bound
before WASM loads, account for replacements and superseded radio entries,
and surface overflow explicitly. The shared streaming bootstrap and shell
must agree on that behavior.

At [confirmHydration](../src/backends/wasm/dom_shell/assets/staged_hydration/flow.mjs),
send ordered snapshots before the callback, after it, and after capability
preload. Use kinds and UTF-8 lengths for accounting. Rust should charge
each snapshot independently, cap it at 256 entries and 65,536 bytes and
require the last successful observation for the correct mount before
confirming. Text costs at least 16 bytes, a selection costs 16 plus the
selected value bytes and other controls cost 32. The host must still
observe literal `true`, recheck disposal after awaiting, hold the actual
edits and restore focus. A dropped rejection must never permit release.

Check 256/257 entries, 65,536/65,537 bytes, multibyte input, replacement
during preload, callback rejection, stale generations and disposal.
Observe no listener, native activation or fetch before confirmation.
Preserve listener → host view → image → DOM activation → effects → edit
and focus order.

### 2. Replay decoding and recovery

[Script indexing and validators](../src/backends/wasm/dom_shell/assets/hydrate/flush_swaps.mjs)
and [strict and loose readers](../src/backends/wasm/dom_shell/assets/staged_hydration/scripts.mjs)
still interpret field sets, versions, owner names, revisions and duplicate
envelopes before [Rust replay admission](../crates/fetch-broker-wasm/src/host_session/hydration/replay.rs).
Have the browser supply the associated root, marker attributes and bounded
script bytes. Decode and validate the entire envelope in Rust before
publishing snapshots or actor work. Define duplicate-key, integer and
unknown-field behavior explicitly. Test strict rejection separately from
allowed loose fallback. DOM inspection and live identity checks still
happen at adoption. A prepass may authorize inspection only.

### 3. Provider outcomes and budgets

[trustedFailure](../src/backends/wasm/dom_shell/assets/staged/trusted.mjs)
selects denial, request, credential, response, protocol and evaluator
errors in that order. Both the trusted driver and
[requestException](../src/backends/wasm/dom_shell/assets/staged/one_shot.mjs)
inspect exception text for policy terms. A diagnostic string should not
choose a result. Record the origin and typed outcome of each attempt and
preserve the first failure per stage in [Rust transport](../crates/fetch-broker-wasm/src/host_transport.rs).
Keep free-form text for display only. Test a caught denial, a provider
exception containing a budget phrase, simultaneous reads, refusal before
EOF and unknown completion after a dispatched mutation.

[Route registration](../src/backends/wasm/dom_shell/assets/staged/network.mjs),
[response helpers](../src/backends/wasm/dom_shell/assets/caps/mount_response.mjs)
and the one-shot driver combine overlapping limits. Resolve the effective
route, Wire and stream caps once. Keep absent, bounded zero and complete
neutral unbounded states distinct. Preserve current Rust request charging,
credential masks, packet accounting, response receipts and chunk admission.
The host supplies actual sizes and must keep raw credential values out of
WASM, traces and stats.

### 4. Controls, routes and browser services

- [Range and calendar helpers](../src/backends/wasm/dom_shell/assets/core/wasm_resources.mjs)
  implement decimal range plans, upper midpoint ties, leap years and ISO
  week rules. [Control validation](../src/backends/wasm/dom_shell/assets/core/declared_surfaces.mjs)
  chooses issue priority and missing selections. Move the rules together.
  Report native validity, disabled state, composition, UTF-16 and UTF-8
  lengths separately. Apply the returned correction and synchronous flags
  before the browser event returns.
- [History helpers](../src/backends/wasm/dom_shell/assets/history/mount_history_helpers.mjs)
  interpret two route formats and typed query parameters. Compare
  [the Rust navigation plan](../src/backends/web/navigation.rs) and
  [SSR formatting](../crates/actor-wasm-runtime/src/ssr.rs) on identical
  inputs before sharing them. Cover literal precedence, base paths,
  malformed escapes, duplicate parameters, null and empty payloads.
- [JS external links](../src/backends/wasm/dom_shell/assets/services/top_level_external_url.mjs)
  inspect the parsed port. The SSR helper rejects a colon in the raw
  authority. Add an explicit default port such as `https://docs.example.com:443/`
  to paired tests alongside credentials, escapes and Unicode paths.
  This is a static policy difference to reconcile. Live browser parity
  for this case has not been established.
- [Preferences](../src/backends/wasm/dom_shell/assets/services/host_op_preferences_session.mjs)
  construct keys from scope, approval, namespace, session and version
  and decide byte limits. Preserve existing serialized keys in Rust.
  Keep sessionStorage, current activation, clipboard and print calls
  inside JS. Host session results remain observations. Remote authorization
  stays with the service.

### 5. Manifest binding and fault boundaries

[The loader](../src/backends/wasm/dom_shell/assets/loader/staged_config.mjs)
takes a private copy of host operation tables. That alone does not
establish an immutable snapshot for every route, relay and surface row.
Bind one normalized description of grants, owners and effective limits.
Test changes to the caller's original objects while loading. Make
[default slot construction](../src/backends/wasm/dom_shell/assets/staged/named_slots.mjs)
and layout quotas agree with Rust before installing surfaces.

[The frame session](../src/backends/wasm/dom_shell/assets/staged/session.mjs)
checks actual ancestry before quarantine. Give Rust the observed scope
and status when it can respond. Keep immediate local shutdown when the
broker cannot be reached, the acknowledgement is lost or live ownership
cannot be established. Do not wait on a failed channel to stop callbacks.
Keep the abort listener, moved-root, reentrant focus and interrupted frame
cases as negative tests.

### 6. Optional document and scene logic

The [editor core](../src/backends/wasm/dom_shell/assets/adapters/document_editor_core.mjs)
has 1,368 nonblank source lines. It maintains a document, an outline,
a command sequence and undo and redo stacks with 64-entry and 256 KiB
limits. These are testable model transitions. Preserve text offsets,
atomic inline units and eviction order across both consumers. Keep range
measurement, composition and selection restoration in JS. Move document
semantics into an optional Rust component so a page without an editor
does not pay for it.

For graphics, separate a committed interaction such as a drop, snapped
node position or selected marker from drawing and intermediate movement.
Keep stable IDs, allowed transitions and payload meaning in Rust. Use
the [adapter register](pre-stage-6c-dom-shell-register.md#optional-adapters)
for each independent algorithm. Keep the six modules lazy, pinned and
disposable. A JavaScript reduction that adds compulsory startup work
must be measured against the complete application.

## What requires timing tests

Current evidence supports preserving the two-step frame protocol while
improving data movement. In the [broker control](pre-stage-6c-benchmarks.md#isolating-the-cost-of-a-counter-frame)
a bare version call was 3.6 ns. Warm prepare plus finish added 347 ns
over immediate validation. In the [short replay](pre-stage-6c-benchmarks.md#fresh-broker-replay-after-3f0ea99),
turns 2–10 added 1.11 µs in broker replay and 4.44 µs in a separate
full click run. The figures include different surrounding work. They
cannot be subtracted to price JS, compilation or any one export.

The [latest comparison](pre-stage-6c-benchmarks.md#current-comparison-with-credential-receipts)
passed 57 of 74 individual checks. Two-actor p95 rose from 90 to
100 µs. Dense 32-actor p95 fell from 985 to 790 µs. All seven
application cold transfers passed with increases of 3.52–4.98%.
Canvas Board had only 76 whole compressed bytes left under its
limit. Measure optional code placement as well as runtime latency.

| Experiment | Vary one thing at a time | Preserve and measure |
| --- | --- | --- |
| Startup | Bound manifest versus repeated JS traversal. Separate cold, cached and override loads | Same pins, rejected inputs and instance identity. Measure compressed application bytes, compilation, mount and peak memory |
| Frame | Fresh arrays versus validated offsets and reusable scratch. Separate broker replay, full clicks and paint | One acknowledgement, zero per-node calls, same failure index and publication. Record allocations, bytes copied, p95 and p99 on fresh and warm mounts |
| DOM | Bulk observations versus repeated walks on large lists, grids and disconnected trees | Same actual nodes, anchors and first bad write. Count visits, forced layouts, copy volume and update tails |
| Input | Precompiled listener descriptors versus compact synchronous Rust classification on the event path | Native cancellation, focus order, IME, range ties, invalid drafts and trusted activation. Measure event-to-return and paint |
| Relay | Single cursor replies versus bounded batches of already eligible work | Same per-recipient order, stale checks and mid-drain cancellation. Measure sparse and dense fanout, calls, queue depth and tails |
| Provider | Per-slice versus grouped observations. Separate JS, direct and confined paths | Equal dispatch count, request bytes, refusal, unknown completion, EOF, malformed input, cancellation and zero leaked handles. Record first item, throughput, allocations and peak bytes |
| Hydration | Bounded script bytes versus typed records. Vary subtree and journal sizes | Same strict failure, fallback scope, edits, focus and first activation. Measure first ready, peak bytes and callbacks during preload |
| Adapter | Per-event versus per-frame geometry. Compare editor deltas with full snapshots | Same resulting document, selection, hit, drop and camera state. Measure load cost, input latency, dropped frames, memory and disposal |

Use the [Chromium harness](../crates/wodget-ssr/tests/pre_stage6_browser/host.rs)
for matched local runs and add missing focused cases before deciding.
Alternate order on identical synthetic inputs. Record first actions,
turns 2–10, steady state and independent renderer traces. Reapply
[the existing gates](pre-stage-6c-dom-shell-spec.md#11-evidence-and-completion-criteria)
including 30 paired median samples, 100 p95 samples and 1,000 events
for p99. Do not relax a correctness requirement to win a benchmark.

## Audit coverage and limits

The [selector](../src/backends/wasm/dom_shell.rs) and its Rust modules
determine which profile actually uses a source. I checked the readable
outputs for masks `1000`, `1800`, `17e0` and `1fe0`, the immediate and
legacy selectors, early streaming and the lazy modules. I grouped the
source files by their main responsibility and checked that each one
appears once in the [register](pre-stage-6c-dom-shell-register.md).
Small repeated fragments cannot establish reachability by text alone.

| Source scope | Inputs |
| --- | ---: |
| Candidate shell, including common and generated-code templates | 157 |
| Separate streaming wrapper and body, with shared journal counted above | 3 |
| Six optional adapter modules, including the editor wrapper and core | 8 |
| Compatibility-only inputs for immediate and shared-VM paths | 111 |
| Recording fixture | 1 |
| HTML and CSS under the shell asset directory | 8 |
| Total excluding cached copies | 288 |

The [12 precomputed outputs](../src/backends/wasm/dom_shell/assets/precomputed)
are generated copies. The [23 SSR templates](../crates/wodget-ssr/src/shell)
are rendered separately. Neither is counted as another implementation
of the JS decisions. The pinned third-party SES runtime, user provider
implementations and test drivers are outside the shell.

The [emitter audit](../src/backends/wasm/dom_shell/audit.rs) reports
3,875 handwritten lines for minimal CSR, 5,844 for minimal SSR and
5,856 in their combined source. The larger staged variants have 6,750
and 8,719 lines before loading adapters. Their long enclosing functions
are `mount` and, with hydration, `ensurePreHydrateJournal`. Moving a
declaration outside the enclosing scope changes readability. Removing
a duplicate rule changes what a reviewer must trust.

This is C1 design and source evidence. Rust ownership by itself confers
no proof. The browser must report observations faithfully, preserve
object and instance identity, execute commands in order and deliver
failures. Existing host, engine and server premises still apply.
No new proof, benchmark, production acceptance or rollout is claimed.
