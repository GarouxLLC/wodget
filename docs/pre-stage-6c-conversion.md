# Staged DOM shell conversion and review

This record follows the [source audit](pre-stage-6c-dom-shell-audit.md)
and [snapshot register](pre-stage-6c-dom-shell-register.md) at `bf1f4d1`.
It covers the staged per-actor compiler path. The immediate and shared
VM profiles and the separate web emitter remain available. The original
comparison used immediate execution as the baseline. See the [current
selection rules](wasm-target.md#selecting-the-isolated-runtime).

Use the [measurement record](pre-stage-6c-benchmarks.md#after-the-decision-conversion)
for the cost of the change. C1 evidence covers executable checks and
observations in Chromium. No new proof obligations were discharged.
Correctness still assumes the host supplies truthful observations and
operates on the same objects the broker inspected.

## Find the decision and its remaining host work

Rust paths below are relative to
[the broker source directory](../crates/fetch-broker-wasm/src/).
See the [shell source guide](../src/backends/wasm/dom_shell/ASSETS.md)
for the compiler selectors. The original register groups appear in
source order. A row can have work on both sides of the interface.

| Register area | Rust authority | Browser responsibility |
| --- | --- | --- |
| Mount, host inputs, pins, instance setup, ABI | `host_wire/actors.rs`, shared `host::ACTOR_EXPORTS`, compiler bundle validation | Snapshot inputs, check source conflicts before IO, verify bootstrap bytes, instantiate actual modules, report exports and capability values |
| Controls, resources, error boundary | `host_wire/{controls,range,render}.rs`, shared layout and DOM vocabularies | Observe native validity, disabled options and URL resolution, convert browser numbers and apply CSSOM calls |
| Absent features, handles, startup, closure, probes | Compiler mask selection, `host_session.rs`, `host_effects.rs`, DOM_PREFIX, binding generation and disposal receipts | Acquire entropy, hold identity maps, disconnect observers, release actual resources and report diagnostics |
| Binary codecs, generated events and host channel | Shared command schemas and Rust-generated event codecs, `host_wire.rs` and projection in `host_session.rs` | Snapshot WASM memory, decode checked ranges, echo turns and ordinals, apply commands in order |
| Plan registration, broker calls, slots and layout | `host_wire/{actors,surfaces,render}.rs`, `host_wire/network/registration.rs`, `broker.rs` and the existing grant and relay checks | Supply manifest and native handle facts, install returned tables, build the DOM fragment, recheck actual ancestry |
| Apply, acknowledgements, fault scope and retirement | `host_session.rs`, `dom_broker.rs`, FAULT_SCOPE, nested input and acknowledgement checks | Perform physical removals and listener cleanup, report the applied prefix, shut down locally on lost acknowledgement or unreachable broker |
| Effects, relay, composition and events | `host_effects.rs`, `host_relay.rs`, `host_wire/controls.rs`, projected listener descriptors | Observe composition, timing and modifier bits, synchronously prevent or stop events, retain actual listeners and dispatch the chosen payload |
| Host views, dialogs and popovers | Command tags, validated targets, apply order, admitted adapters and effect ownership | Focus, top-layer API calls, native gesture state, rectangles, fallback lookup and live containment |
| Routes, history, external navigation, preferences and local session | `host_wire/{routes,services}.rs` and shared external URL policy | Report current URL and storage, call history and browser services, maintain synthetic local session data |
| Timers, shortcuts and visibility | `host_wire/timed.rs` and broker handles | Obtain clocks, observe chords and visibility, schedule timers and cancel actual callbacks |
| Wire binding, canonical requests, credentials, failures and response checks | `host_wire/network.rs`, `host_wire/network/registration.rs`, `host_transport.rs`, existing transport lowering and credential admissions | Supply request bytes, preserve response and header observations, acquire credentials and inject only after admission. Raw credential values stay in JS |
| Direct, live, buffered and confined fetch | `host_transport/`, packet and response state, `host_wire/capability.rs` | Fetch, observe normalized headers, handle readers and promises, inspect actual WASM imports and run only admitted modules |
| Trusted provider and data boundary | `host_wire/network.rs`, per-effect credits in `host_effects.rs`, existing atom admission | Inspect JS descriptors and prototypes, detect cycles, snapshot batches, hold opaque values and report observed failures |
| Streaming, early journal, slots, scripts, adoption, confirmation and recovery | `host_wire/{surfaces,scripts,observation}.rs`, `host_session/hydration.rs` and replay plans | Bounded capture and projection before the broker loads, DOM identity, table wrapper observations, script collection, focus, synchronous callback and rollback |
| Lazy loader, document editor, drag and scenes | `host_wire/views.rs`, `host_wire/views/editor.rs` | Browser integrity checks, module registration, selection, clipboard and IME, rendering, hit testing, transient drag geometry, physics and tile image cache |

The cold and hot paths have different constraints. Before a broker can
run, the loader has to authenticate that broker. It checks sources and
duplicate pins before starting concurrent downloads. Rust checks the
actual actor observations before program load. The journal similarly
has to update a swapped input before any broker exists. After binding
the broker decides which control and radio group entries to supersede.

Remaining JS includes generated readers, raw URL and native object
inspection, scheduling and work whose cost depends on crossing frequency.
Examples include geometry and drag previews, native string and event
packing, walking live roots, credential masking, and copying provider
objects. These remain visible in the trusted host. The audit does not
assign a proof to a file or infer one from fewer lines.

## Interface and compatibility

- ACTOR_PLAN precedes program activation. BIND must present the accepted
  names in order. The operation is optional for legacy protocol callers.
  Planned sessions receive attribute and listener descriptors under the
  extension bit 0x200. Counted strings and range references both work.
  FINISH supplies the next turn and ORDERED supplies the next effect
  observation number. BIND, PREPARE and FINISH retain their separate roles.
- Staged adoption compares ordered root, namespace, text and child facts
  to the exact retained inspection. Live objects are checked again when
  bindings are installed. Only a non-strict actor can discard its own
  unsuccessful inspection. A failed strict script or edit check blocks
  confirmation even if a caller discards the response.
- The physical capture bound is 1,024 rows and 1,048,576 charged UTF-16
  units per root. The independent strict replay limit remains 256 rows
  and 65,536 charged UTF-8 bytes on each of three snapshots.
- The new external navigation rule follows the server's raw authority
  rule. Explicit ports, including an explicit HTTPS default port, are
  refused even if a browser would normalize the port away.
- The editor model counts UTF-16 selection offsets and atomic runs.
  Its 64-entry and 256 KiB history limits are per editor. The optional
  broker build omits this model. The normal candidate includes it, and
  the compiler checks the version export when it has local bytes. For
  an externally catalogued binary the loader also checks the export.
  Lazy adapter sources and the streaming bootstrap are repinned with
  the staged shell.

## Review findings and fixes

| Finding | Resolution and regression evidence |
| --- | --- |
| A planner wrote over the common response header | Separate the actor payload. The native protocol fixture checks both rejection and success envelopes, mismatched names and follow-up receipts |
| The first recovery check refused an actor's own uncommitted inspection | Use one replacement predicate for the check and the reset. Exercise loose mismatch recovery and strict refusal in Chromium |
| The staged loader referenced an undeclared cache and the fallback changed function order | Restore the cache and fallback order. Run the module-global and frozen Oxc comparisons |
| Trailing descriptor bytes would have changed existing unplanned packets | Negotiate through ACTOR_PLAN, use distinct tags and retain the original independent range fixture |
| A scene could present an unconnected graph link and repeatedly reauthorize cached image paints | Rust selects graph links. Only tile cache misses authorize loads. Cover link endpoints, marker membership and tile bounds in Rust |
| A small broker could be selected for an editor page | Require the versioned editor export and exercise both rejection and a working editor in the same parity fixture |
| A fresh-context self-review found that draining the last nonempty edit snapshot also deleted the physical overflow latch | Read the latch first, pass it to the final Rust admission, and return a consistent error code. The browser regression preserves an existing edit, attempts an oversized replacement at final focus capture and checks for rejection |
| The application driver required identical JS digests after replacing the modules | Compare the selected names, paths and features, verify each byte length and SHA-256 against both the emitted source and its artifact record, and retain the original exact pins on the immediate path |
| The staged loader reordered the HTTP failure text | Restore the original HTTP status prefix and adapter name. The browser checks the 503, successful retry, refusal of altered bytes and header error decoding |
| Tiny source fragments obscured the lazy loader | Keep complete loader functions for each path and a common pending-load implementation |

The reviewer should distinguish an observed fact from independent
evidence. A browser reporting a valid name, digest or receipt does not
establish that the same bytes or object were used in a later call.
Remote authorization remains server-side.
