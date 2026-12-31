# DOM shell source register

This is the original source audit at `bf1f4d1`. Use the [conversion and review record](pre-stage-6c-conversion.md) to locate current code and remaining browser responsibilities.

Read the [decision audit and measurement plan](pre-stage-6c-dom-shell-audit.md)
first. This register covers the browser sources at `bf1f4d1`. Each file
appears once under its main responsibility. Decisions within a file
can have different owners. A shared file can run under several profiles.

**JS** includes the native operation and the smallest useful local checks.
**Rust** describes where a decision belongs, including existing decisions to
preserve. Static data goes through the compiler. Runtime decisions go through
the actor or broker compiled to WASM. **Measure** gives a placement or batching
question for the named timing experiment. An omitted measurement means there
is no separate placement question for this row. Standard gates still apply.

[Startup, binding and lifetime](#startup-binding-and-lifetime) · [ABI, registration and frame execution](#abi-registration-and-frame-execution) · [Input and built-in browser services](#input-and-built-in-browser-services) · [Fetch, credentials and capabilities](#fetch-credentials-and-capabilities) · [Hydration, early streaming and recovery](#hydration-early-streaming-and-recovery) · [Optional adapters](#optional-adapters) · [Compatibility paths and other inputs](#compatibility-paths-and-other-inputs)

## Startup, binding and lifetime

### 1. Mount and autostart

`lifecycle/` [`mount`](../src/backends/wasm/dom_shell/assets/lifecycle/mount.mjs), [`require_csr`](../src/backends/wasm/dom_shell/assets/lifecycle/require_csr.mjs), [`require_ssr`](../src/backends/wasm/dom_shell/assets/lifecycle/require_ssr.mjs), [`fresh`](../src/backends/wasm/dom_shell/assets/lifecycle/fresh.mjs)

- **JS** — Own root identity, duplicate mount exclusion, host callbacks, promise readiness, failure cleanup and handle exposure. Keep pre-instance option checks.
- **Rust** — After binding, make allowed activation transitions and release prerequisites explicit broker outcomes.
- **Measure startup** — How much setup can run once outside the per-mount closure?

### 2. Host inputs

`loader/` [`config`](../src/backends/wasm/dom_shell/assets/loader/config.mjs), [`staged_config`](../src/backends/wasm/dom_shell/assets/loader/staged_config.mjs), [`state`](../src/backends/wasm/dom_shell/assets/loader/state.mjs), [`overrides`](../src/backends/wasm/dom_shell/assets/loader/overrides.mjs)

- **JS** — Capture mutable overrides, object identities, early broker startup, byte ownership and host environment before yielding.
- **Rust** — Have Rust emit one immutable table of expected identities. Reconcile actual overrides once with that table at bind.
- **Measure startup** — Copy one compact binding table versus inspect each host override separately.

### 3. Manifest and pins

`loader/` [`validate_config`](../src/backends/wasm/dom_shell/assets/loader/validate_config.mjs), [`pinned`](../src/backends/wasm/dom_shell/assets/loader/pinned.mjs), [`staged_isolation`](../src/backends/wasm/dom_shell/assets/loader/staged_isolation.mjs), [`staged_abi`](../src/backends/wasm/dom_shell/assets/loader/staged_abi.mjs)

- **JS** — Resolve resources, inspect supplied modules, guard fetches before broker availability. Preserve the link between pinned bytes and executed instance.
- **Rust** — Lower actor order, artifact identities, version matrix, pairing, cardinality and allowed overrides into a checked manifest. Reject a mismatch before acting on the table.
- **Measure startup** — Precompiled pin table versus parsing the full manifest per mount.

### 4. Instance setup

`loader/` [`instantiate`](../src/backends/wasm/dom_shell/assets/loader/instantiate.mjs), [`validate_pinned`](../src/backends/wasm/dom_shell/assets/loader/validate_pinned.mjs), [`bind_pinned`](../src/backends/wasm/dom_shell/assets/loader/bind_pinned.mjs) · `core/` [`top_level_per_actor_helpers`](../src/backends/wasm/dom_shell/assets/core/top_level_per_actor_helpers.mjs)

- **JS** — Schedule bounded fetch and instantiate work, track partial failures, dispose partial slots, copy into actual actor memory and call real exports.
- **Rust** — Derive dependency order, slot and program binding requirements, and limits in Rust. Keep actual instance checks.
- **Measure startup** — Parallelism cap and the point at which the broker joins loading.

### 5. Loading and cache

`core/` [`module_validation`](../src/backends/wasm/dom_shell/assets/core/module_validation.mjs), [`slice_validation`](../src/backends/wasm/dom_shell/assets/core/slice_validation.mjs), [`validation_finish`](../src/backends/wasm/dom_shell/assets/core/validation_finish.mjs) · `caps/` [`top_level_sha256`](../src/backends/wasm/dom_shell/assets/caps/top_level_sha256.mjs)

- **JS** — Read config, fetch and privately snapshot bytes, use Web Crypto, check sizes and digests, compile and retain only correctly keyed modules.
- **Rust** — Derive expected digests, lengths and identity tuples during packaging. Keep a trusted check before loading the first broker.
- **Measure startup** — Cache hit, first compile and fallback hashing costs. Never use a module to validate itself.

### 6. ABI and capabilities

`core/` [`staged_exports`](../src/backends/wasm/dom_shell/assets/core/staged_exports.mjs), [`staged_isolation_check`](../src/backends/wasm/dom_shell/assets/core/staged_isolation_check.mjs), [`isolated_actor_validation`](../src/backends/wasm/dom_shell/assets/core/isolated_actor_validation.mjs), [`module_validation_end`](../src/backends/wasm/dom_shell/assets/core/module_validation_end.mjs)

- **JS** — Inspect actual memory and callable functions. Check exported versions and report missing exports prior to use.
- **Rust** — Extend the existing Rust export table to cover actor flags, allowed combinations and required capabilities. Generate the pre-instance checks from it.

### 7. Resource and control helpers

`core/` [`wasm_resources`](../src/backends/wasm/dom_shell/assets/core/wasm_resources.mjs)

- **JS** — Keep WASI imports, callWasm, view refresh, copying, buffer ownership, current location and WHATWG URL observations.
- **Rust** — Move range plan parsing, nearest-step and tie rules, valid date/time/week syntax and post-bind origin/base rules. Require SSR parity and preserve numeric rounding.
- **Measure input and startup** — Compile static range plans versus send value facts on each input. Check cold cost of new helpers.

### 8. Object and error boundary

`core/` [`top_level_core`](../src/backends/wasm/dom_shell/assets/core/top_level_core.mjs)

- **JS** — Keep detached handles, error objects, real allocation failure observations, root registry and stats snapshots.
- **Rust** — Generate reserved attribute and layout allowlists and stable error tags from Rust. Keep browser exception descriptions local.

### 9. Absent features

`absent/` [`bind`](../src/backends/wasm/dom_shell/assets/absent/bind.mjs), [`external`](../src/backends/wasm/dom_shell/assets/absent/external.mjs), [`history`](../src/backends/wasm/dom_shell/assets/absent/history.mjs), [`hydration`](../src/backends/wasm/dom_shell/assets/absent/hydration.mjs), [`js`](../src/backends/wasm/dom_shell/assets/absent/js.mjs), [`relay`](../src/backends/wasm/dom_shell/assets/absent/relay.mjs), [`release_capabilities`](../src/backends/wasm/dom_shell/assets/absent/release_capabilities.mjs), [`release_history`](../src/backends/wasm/dom_shell/assets/absent/release_history.mjs), [`release_hydration`](../src/backends/wasm/dom_shell/assets/absent/release_hydration.mjs), [`routes`](../src/backends/wasm/dom_shell/assets/absent/routes.mjs), [`transport`](../src/backends/wasm/dom_shell/assets/absent/transport.mjs), [`wasm`](../src/backends/wasm/dom_shell/assets/absent/wasm.mjs) · `core/` [`no_lazy`](../src/backends/wasm/dom_shell/assets/core/no_lazy.mjs), [`no_lazy_config`](../src/backends/wasm/dom_shell/assets/core/no_lazy_config.mjs), [`local_only`](../src/backends/wasm/dom_shell/assets/core/local_only.mjs)

- **JS** — Keep compiler-selected stubs and binding constants. Return absent-feature failures without loading resources.
- **Rust** — Rust already chooses the feature set. Derive unsupported-operation outcomes from the same vocabulary.

### 10. Mount state and handles

`core/` [`mount_state`](../src/backends/wasm/dom_shell/assets/core/mount_state.mjs), [`mount_open_stats_per_actor_fields`](../src/backends/wasm/dom_shell/assets/core/mount_open_stats_per_actor_fields.mjs), [`mount_open_stats_suffix`](../src/backends/wasm/dom_shell/assets/core/mount_open_stats_suffix.mjs), [`mount_per_actor_state_and_helpers`](../src/backends/wasm/dom_shell/assets/core/mount_per_actor_state_and_helpers.mjs)

- **JS** — Keep private maps to DOM nodes, slot instances, controllers, listeners, timers, views and pending callbacks.
- **Rust** — Remove inert fields where a profile cannot produce the corresponding work. Derive logical state and limits from the session.
- **Measure frame** — Eager per-slot handles versus allocating on the first observation.

### 11. Startup and prefixes

`core/` [`mount_boot_helpers_per_actor`](../src/backends/wasm/dom_shell/assets/core/mount_boot_helpers_per_actor.mjs)

- **JS** — Load programs into the chosen instance, locate layout, observe DOM prefix, start actual CSR rendering.
- **Rust** — Unify default prefixes and slot naming with the server. Check layout requirements before mounting.

### 12. Closing a mount

`lifecycle/` [`isolated_cleanup`](../src/backends/wasm/dom_shell/assets/lifecycle/isolated_cleanup.mjs), [`release`](../src/backends/wasm/dom_shell/assets/lifecycle/release.mjs), [`release_history`](../src/backends/wasm/dom_shell/assets/lifecycle/release_history.mjs), [`release_hydration`](../src/backends/wasm/dom_shell/assets/lifecycle/release_hydration.mjs), [`release_capabilities`](../src/backends/wasm/dom_shell/assets/lifecycle/release_capabilities.mjs), [`staged_stats`](../src/backends/wasm/dom_shell/assets/lifecycle/staged_stats.mjs)

- **JS** — Fence reentry, detach listeners, cancel native work, clear references, preserve live versus detached stats and run the disposal hook.
- **Rust** — Rust owns logical termination. Derive any remaining once-only release decisions and terminal accounting from its receipts.
- **Measure frame** — Read immutable counter totals at observation versus copying on every update. Retain public identity.

### 13. Diagnostic probes

`core/` [`ambient_probe`](../src/backends/wasm/dom_shell/assets/core/ambient_probe.mjs), [`mount_probes`](../src/backends/wasm/dom_shell/assets/core/mount_probes.mjs)

- **JS** — Invoke the real configured broker and expose existing public diagnostics without synthetic access to extra authority.
- **Rust** — Keep admission in Rust. A probe must use the same rules as a real call.

## ABI, registration and frame execution

### 14. Binary codecs

`core/` [`binary`](../src/backends/wasm/dom_shell/assets/core/binary.mjs), [`request_writers`](../src/backends/wasm/dom_shell/assets/core/request_writers.mjs), [`response_readers`](../src/backends/wasm/dom_shell/assets/core/response_readers.mjs), [`local_observation`](../src/backends/wasm/dom_shell/assets/core/local_observation.mjs)

- **JS** — Write the selected ABI, copy checked snapshots and read only fields consumed on this path. Keep bounds and correspondence checks.
- **Rust** — Generate readers and writers from a shared Rust schema. Keep unused network methods out of local builds.
- **Measure frame** — Fixed numeric fields and scratch reuse versus fresh objects. Preserve bounds and memory growth handling.

### 15. Generated command and event glue

`host/` [`codec`](../src/backends/wasm/dom_shell/assets/host/codec.mjs), [`command`](../src/backends/wasm/dom_shell/assets/host/command.mjs), [`operand`](../src/backends/wasm/dom_shell/assets/host/operand.mjs), [`text_range`](../src/backends/wasm/dom_shell/assets/host/text_range.mjs) · `events/` [`boolean`](../src/backends/wasm/dom_shell/assets/events/boolean.mjs), [`field`](../src/backends/wasm/dom_shell/assets/events/field.mjs), [`fixed`](../src/backends/wasm/dom_shell/assets/events/fixed.mjs), [`fixed_field`](../src/backends/wasm/dom_shell/assets/events/fixed_field.mjs), [`optional`](../src/backends/wasm/dom_shell/assets/events/optional.mjs), [`variable`](../src/backends/wasm/dom_shell/assets/events/variable.mjs)

- **JS** — Execute generated byte copies and native field reads. Audit the generator plus emitted code.
- **Rust** — Rust already supplies tags and layouts. Keep all defaults, widths, field order and reserved tags in that schema.
- **Measure frame and input** — Generated field stores versus one packed input per native event.

### 16. Host channel

`host/` [`bridge`](../src/backends/wasm/dom_shell/assets/host/bridge.mjs), [`hydration`](../src/backends/wasm/dom_shell/assets/host/hydration.mjs), [`network`](../src/backends/wasm/dom_shell/assets/host/network.mjs)

- **JS** — Read, HostChannel and decodeBatch check owner, turn, tag, command index, offsets and lengths, snapshot memory and protect pending tickets from reentry.
- **Rust** — Retain publication, replay and effect acceptance in Rust. Issue sequence values with receipts where the browser only echoes them.
- **Measure frame and provider** — Snapshot representation, cursor echo and overflow handling under reentry. Preserve complete validation before writes.

### 17. Plan and host registration

`registration/` [`common`](../src/backends/wasm/dom_shell/assets/registration/common.mjs), [`install`](../src/backends/wasm/dom_shell/assets/registration/install.mjs), [`local`](../src/backends/wasm/dom_shell/assets/registration/local.mjs), [`network`](../src/backends/wasm/dom_shell/assets/registration/network.mjs), [`staged_host`](../src/backends/wasm/dom_shell/assets/registration/staged_host.mjs) · `core/` [`admit_host`](../src/backends/wasm/dom_shell/assets/core/admit_host.mjs), [`mount_broker_init_relays`](../src/backends/wasm/dom_shell/assets/core/mount_broker_init_relays.mjs)

- **JS** — Capture real bindings. Serialize actual capability and relay facts and retain returned names, IDs and invocation handles. Check live cancellation.
- **Rust** — Compile static grant, plan, relay and replay dictionaries once. Resolve duplicate, missing and conflicting entries in Rust. Preserve all admissions including empty plans.
- **Measure startup** — Prepacked plan versus serializing grant vectors on every mount.

### 18. Broker calls

`core/` [`mount_broker_helpers`](../src/backends/wasm/dom_shell/assets/core/mount_broker_helpers.mjs), [`mount_broker_network`](../src/backends/wasm/dom_shell/assets/core/mount_broker_network.mjs)

- **JS** — Call actual exports, retain opaque identifiers, dispose, report timing and fail closed on missing or malformed replies.
- **Rust** — Keep Open, Issue, Deliver, Return and Cancel authoritative in Rust. Return the next permitted command rather than reconstruct lifecycle in JS.
- **Measure provider** — Combine transport notifications only where no host action or cancellation intervenes.

### 19. Named slots

`staged/` [`named_slots`](../src/backends/wasm/dom_shell/assets/staged/named_slots.mjs), [`slots`](../src/backends/wasm/dom_shell/assets/staged/slots.mjs)

- **JS** — Associate the accepted slot with the real root and pass the same table to streaming and bound paths.
- **Rust** — Move implicit aN creation, collision rules, sequential IDs, quotas and actor association to the compiler or broker.

### 20. Layout and ownership

`core/` [`mount_dom_helpers`](../src/backends/wasm/dom_shell/assets/core/mount_dom_helpers.mjs)

- **JS** — Walk real ancestors and subtrees, inspect mounted roots, stamp live nodes and construct actual elements and anchors.
- **Rust** — Compile the layout skeleton, node and depth bounds, allowed names and actor-to-root expectations into commands. Keep Rust logical ownership separate from live containment.
- **Measure DOM** — Compare one bounded ownership snapshot with repeated subtree walks. Recheck actual ownership at mutation.

### 21. Surfaces and controls

`core/` [`declared_surfaces`](../src/backends/wasm/dom_shell/assets/core/declared_surfaces.mjs)

- **JS** — Observe Element identity, nesting, connectivity, selected options, native validity and composition. Apply CSS, image sources and native custom validity. Observe load and error callbacks.
- **Rust** — Move surface schema and quotas, asset eligibility, style declaration plans, selection matching, validity precedence, draft rules and failure codes into Rust.
- **Measure DOM and input** — Preparsed property commands versus raw style and selection payloads. Include large multi-select inputs.

### 22. Apply and acknowledge

`staged/` [`apply`](../src/backends/wasm/dom_shell/assets/staged/apply.mjs)

- **JS** — Create, insert, update and remove actual nodes, recheck handles, bind listeners, stage activations, record first failed operation and acknowledge once. Publish counters and hooks only after Finish.
- **Rust** — Project attribute and property variants, activation requirements and removal work in Rust. Preserve existing ordered validation, publication deltas and ticket checks.
- **Measure frame and DOM** — Decoded command arrays versus validated offsets. Measure ticket and telemetry copying under nested setters.

### 23. Reentry and quarantine

`staged/` [`session`](../src/backends/wasm/dom_shell/assets/staged/session.mjs)

- **JS** — Snapshot event data before control returns, compare actual listener identities, observe moved roots and fence lost channels before any cleanup callback.
- **Rust** — Keep nested eligibility and queue order in Rust. Give Rust ownership facts to decide actor versus mount retirement when the channel is healthy. Unreachable broker requires local shutdown.
- **Measure frame and input** — Preauthorized listener revisions versus a synchronous query per nested observation.

### 24. Retirement

`core/` [`broker_retire`](../src/backends/wasm/dom_shell/assets/core/broker_retire.mjs), [`mount_retire`](../src/backends/wasm/dom_shell/assets/core/mount_retire.mjs), [`retire_views`](../src/backends/wasm/dom_shell/assets/core/retire_views.mjs)

- **JS** — Detach listeners, dispose views, cancel active drag and clear handles. Read listeners from the actual live node.
- **Rust** — Broker retirement remains authoritative for invalidating logical rows and rejecting stale generations.

### 25. Effects and cancellation

`staged/` [`effects`](../src/backends/wasm/dom_shell/assets/staged/effects.mjs)

- **JS** — Hold native timer and abort handles. Publish all handles before any abort can reenter. Deliver approved actor input and remove physical resources.
- **Rust** — Rust already owns logical handles and ambiguous completion. Generate target selection, persistent effect and failure tags from the receipt. Keep JS diagnostics observational.
- **Measure frame and provider** — Batched reservation versus one handle notification at a time. Abort listeners may reenter.

### 26. Relays

`staged/` [`relays`](../src/backends/wasm/dom_shell/assets/staged/relays.mjs)

- **JS** — Encode static names, decode bounded resource commands, call the selected instance and return its output or failure with the cursor.
- **Rust** — Recipient order, transaction batching, invalidation and eligibility already belong to Rust. Move remaining feature and dictionary derivation to bind time.
- **Measure frame and relay** — Cursor-driven delivery versus transferring batches of already eligible recipients. Preserve cancellation between recipients.

## Input and built-in browser services

### 27. Native event dispatch

`events/` [`capture`](../src/backends/wasm/dom_shell/assets/events/capture.mjs) · `core/` [`mount_listeners`](../src/backends/wasm/dom_shell/assets/core/mount_listeners.mjs), [`mount_json_events`](../src/backends/wasm/dom_shell/assets/core/mount_json_events.mjs)

- **JS** — Read Event and target properties, apply synchronous flags, preserve the original activation event and focus transitions. Attach and remove exact listeners.
- **Rust** — Choose payload kind, modifier mapping, selected values, numeric conversion and form outcome using precompiled descriptors or the actor. Never postpone required cancellation.
- **Measure input** — One encoded event versus bounded control observations plus a returned correction.

### 28. Composition and deferred binding

`core/` [`composition`](../src/backends/wasm/dom_shell/assets/core/composition.mjs), [`stage_listeners`](../src/backends/wasm/dom_shell/assets/core/stage_listeners.mjs), [`csr_listeners`](../src/backends/wasm/dom_shell/assets/core/csr_listeners.mjs), [`gate_live`](../src/backends/wasm/dom_shell/assets/core/gate_live.mjs)

- **JS** — Observe IME and browser lifetime, track listener and element identity, hold until authorized and query gate liveness.
- **Rust** — Keep release eligibility, stale revision rejection and actor retirement in Rust. Generate CSR no-op bindings.
- **Measure input and hydration** — Batched attachment versus individual installation on release, with composition active.

### 29. Views and host commands

`core/` [`mount_host_view_open`](../src/backends/wasm/dom_shell/assets/core/mount_host_view_open.mjs), [`mount_host_op_open`](../src/backends/wasm/dom_shell/assets/core/mount_host_op_open.mjs)

- **JS** — Resolve actual actor-local focus and scroll targets, mount and update real view instances, call native methods.
- **Rust** — Validate adapter tags, arguments, scroll defaults and reply variants before issuing commands.
- **Measure DOM** — Precomputed target descriptors versus repeated scoped lookups in multi-root layouts.

### 30. Popover and dialog

`core/` [`mount_popovers`](../src/backends/wasm/dom_shell/assets/core/mount_popovers.mjs)

- **JS** — Read viewport, anchor bounds, open state and focus. Install dismissal listeners. Use native show, hide, focus and positioning calls.
- **Rust** — Return the activation order, eligible fallback and target handle in the approved command.
- **Measure DOM** — Placement arithmetic in Rust versus computing next to geometry reads. Include forced layout costs.

### 31. Routes and history

`history/` [`mount_history_helpers`](../src/backends/wasm/dom_shell/assets/history/mount_history_helpers.mjs), [`host_op_history`](../src/backends/wasm/dom_shell/assets/history/host_op_history.mjs), [`host_view_navigation_guard`](../src/backends/wasm/dom_shell/assets/history/host_view_navigation_guard.mjs), [`allow_nav_stub`](../src/backends/wasm/dom_shell/assets/history/allow_nav_stub.mjs)

- **JS** — Read current location, call navigation guard callbacks and history API, handle popstate, beforeunload and native link gestures.
- **Rust** — Move routeSpecs, precedence, base stripping, matching, typed query conversion, formatting and watcher order to Rust. Preserve percent decoding and duplicate key behavior.
- **Measure input** — Bulk route descriptors versus a lookup on each link update. Never await before preventing navigation.

### 32. External navigation and activation

`services/` [`top_level_external_url`](../src/backends/wasm/dom_shell/assets/services/top_level_external_url.mjs), [`host_op_clipboard_print`](../src/backends/wasm/dom_shell/assets/services/host_op_clipboard_print.mjs), [`mount_clipboard_print_helpers`](../src/backends/wasm/dom_shell/assets/services/mount_clipboard_print_helpers.mjs), [`top_level_service_replies`](../src/backends/wasm/dom_shell/assets/services/top_level_service_replies.mjs)

- **JS** — Parse URLs with browser semantics, observe activation, invoke clipboard, print and link APIs within the gesture, report actual failures.
- **Rust** — Check raw and canonical URL policy, allowed hosts, length, adapter arguments and stable result codes in Rust. Preauthorize before a gesture where possible.
- **Measure input** — Prevalidated links versus synchronous validation on use. Test actual activation lifetime.

### 33. Preferences and sessions

`services/` [`host_op_preferences_session`](../src/backends/wasm/dom_shell/assets/services/host_op_preferences_session.mjs)

- **JS** — Use actual storage, host callbacks, session state and exceptions. Keep credentials and provider authorization outside app state.
- **Rust** — Move declared key and value policy, fallback semantics, decoding, and reply shapes to a typed service contract. Separate synthetic local defaults.

### 34. Timers, shortcuts and visibility

`timers/` [`host_view_timers_shortcuts`](../src/backends/wasm/dom_shell/assets/timers/host_view_timers_shortcuts.mjs)

- **JS** — Read clock, keyboard target and intersection observations. Own scheduling, observer handles, synchronous preventDefault and disposal.
- **Rust** — Compute delays, defaults, key chords, eligibility rules and threshold normalization in Rust. Prebind shortcut flags.
- **Measure input** — Prebound chords and threshold flags versus one synchronous lookup per key or observer callback.

## Fetch, credentials and capabilities

### 35. Wire and driver binding

`core/` [`mount_wire`](../src/backends/wasm/dom_shell/assets/core/mount_wire.mjs) · `staged/` [`network`](../src/backends/wasm/dom_shell/assets/staged/network.mjs) · `caps/` [`bindings`](../src/backends/wasm/dom_shell/assets/caps/bindings.mjs)

- **JS** — Observe injected capability identity, actual URLs and headers. Capture response facts and transmit broker-selected commands.
- **Rust** — Compile routeTable and registerEvaluators data, driver eligibility, status tables, required header names, completion facts and limit precedence. Rust already decides Wire v2 verdicts and neutral matching.
- **Measure startup and provider** — Transfer a compiled table once versus per-route metadata assembly for the actual driver.

### 36. Canonical requests

`caps/` [`direct_request`](../src/backends/wasm/dom_shell/assets/caps/direct_request.mjs) · `staged/` [`request_budget`](../src/backends/wasm/dom_shell/assets/staged/request_budget.mjs)

- **JS** — Report actual body, field and header lengths. Check integer widths and reply shape. Keep the credential receipt private to one attempt.
- **Rust** — Keep canonicalization, allowance, base charge and exemptions in Rust. Replace duplicated request-plan encoding with bound plan IDs.
- **Measure provider** — Send one canonical request buffer versus multiple passes over header and body measurements.

### 37. Credentials

`caps/` [`credential_origin`](../src/backends/wasm/dom_shell/assets/caps/credential_origin.mjs), [`credential_wire`](../src/backends/wasm/dom_shell/assets/caps/credential_wire.mjs) · `staged/` [`credentials`](../src/backends/wasm/dom_shell/assets/staged/credentials.mjs)

- **JS** — Parse the actual origin. Freeze the callback input, inspect own descriptors without executing getters, mask values, check liveness and inject after Issue. Keep raw credentials out of WASM and diagnostics.
- **Rust** — Compile fixed header names, conflict tables, limits and error mapping. Retain broker policy and masked injection checks. Preserve normalized duplicates until that check.

### 38. Request lifetime

`caps/` [`mount_network_utils`](../src/backends/wasm/dom_shell/assets/caps/mount_network_utils.mjs) · `staged/` [`one_shot`](../src/backends/wasm/dom_shell/assets/staged/one_shot.mjs)

- **JS** — Create Request and AbortController objects, handle parent abort, clock and deadline cleanup, observe response headers, preserve synchronous refusal timing.
- **Rust** — Move requestException string matching, error precedence, max byte selection, header filtering policy and completion mapping to typed receipts. Keep actual header measurement in Rust using reported pairs.
- **Measure provider** — Return one bounded response directive versus a separate broker query for each step.

### 39. Response checks

`caps/` [`mount_response`](../src/backends/wasm/dom_shell/assets/caps/mount_response.mjs), [`mount_response_formats`](../src/backends/wasm/dom_shell/assets/caps/mount_response_formats.mjs), [`mount_direct_broker_fetch`](../src/backends/wasm/dom_shell/assets/caps/mount_direct_broker_fetch.mjs) · `staged/` [`http`](../src/backends/wasm/dom_shell/assets/staged/http.mjs)

- **JS** — Observe header pairs, concatenate actual buffers and decode ABI responses. Keep generated tables auditable.
- **Rust** — Normalize getRouteResponseLimit, complete-neutral zero, header maxima, failure shapes and refusal semantics in Rust. Preserve lexical JSON where typed decoding needs it.
- **Measure provider** — Borrow immutable response ranges versus copying buffered data. Include strict UTF-8 and exact integer values.

### 40. Direct fetch

`staged/` [`direct`](../src/backends/wasm/dom_shell/assets/staged/direct.mjs)

- **JS** — Call fetch, report actual status, abort unread bodies, signal EOF, copy and deliver selected response bytes.
- **Rust** — Keep status selection and empty-body outcome in Rust. Move outstanding generic HTTP and JSON outcome policy there too.
- **Measure provider** — Incremental versus buffered delivery of approved response text.

### 41. Buffered and live packets

`staged/` [`packets`](../src/backends/wasm/dom_shell/assets/staged/packets.mjs)

- **JS** — Read the physical stream, preserve buffer lifetime, cancel and unlock on every exit and observe split or malformed UTF-8.
- **Rust** — Rust owns attempts, credits, cumulative bytes and stream decisions. Return explicit stop reasons. Avoid a second JS budget model.
- **Measure provider** — Per-packet versus per-slice credits. Vary empty packets, backpressure, cancellation and split characters.

### 42. Capability module

`caps/` [`top_level_wasm_caps`](../src/backends/wasm/dom_shell/assets/caps/top_level_wasm_caps.mjs), [`mount_wasm_caps`](../src/backends/wasm/dom_shell/assets/caps/mount_wasm_caps.mjs), [`preload`](../src/backends/wasm/dom_shell/assets/caps/preload.mjs), [`preload_hydrated`](../src/backends/wasm/dom_shell/assets/caps/preload_hydrated.mjs)

- **JS** — Resolve installed capabilities, compile actual bytes, inspect imports, instantiate, copy to and from live memory, preload and release handles.
- **Rust** — Derive authoritative plan, pin, permitted imports, canonical header and capability identity tables in Rust. Check supplied facts against them at bind.
- **Measure startup and provider** — Load plan once versus serialize at invocation. Separate cold compilation from repeated calls.

### 43. Confined execution

`caps/` [`wasm_start`](../src/backends/wasm/dom_shell/assets/caps/wasm_start.mjs) · `staged/` [`confined`](../src/backends/wasm/dom_shell/assets/staged/confined.mjs), [`confined_stream`](../src/backends/wasm/dom_shell/assets/staged/confined_stream.mjs)

- **JS** — Drive start, response and chunk exports synchronously, copy output and observe traps. Release resources on EOF or failure.
- **Rust** — Retain broker cardinality and chunk admission. Move residual completion decoding policy and adapter error categorization into Rust.
- **Measure provider** — Batch decoder observations only between synchronous stop points. Measure EOF and early refusal.

### 44. Provider object boundary

`caps/` [`top_level_js_caps`](../src/backends/wasm/dom_shell/assets/caps/top_level_js_caps.mjs), [`check_data`](../src/backends/wasm/dom_shell/assets/caps/check_data.mjs)

- **JS** — Reflect own keys, prototype, descriptor values, holes, cycles and object identity. Freeze safe copies. Guard recursive traversal locally before any crossing.
- **Rust** — Select data profile and quotas in Rust, bind cross-batch counters to the invocation. Keep the existing broker atom check. It cannot inspect JS objects.
- **Measure provider** — Atom batch size versus full snapshot copy. Include deep and wide objects.

### 45. Trusted provider

`staged/` [`trusted`](../src/backends/wasm/dom_shell/assets/staged/trusted.mjs)

- **JS** — Invoke actual JS callbacks, mediate fetches, capture thrown exceptions and caught rejections, retain parallel attempt handles and construct browser-compatible responses.
- **Rust** — Move trustedCompletion shape rules, trustedFailure priority, budget-message interpretation, repeated Issue disposition and result-versus-receipt reconciliation to Rust. Preserve server authorization.
- **Measure provider** — One result receipt versus several small observations. Include concurrent attempts and provider throws.

## Hydration, early streaming and recovery

### 46. Before WASM is ready

`stream_swap/` [`open`](../src/backends/wasm/dom_shell/assets/stream_swap/open.mjs), [`stream_swap_mjs_body`](../src/backends/wasm/dom_shell/assets/stream_swap/stream_swap_mjs_body.mjs), [`close`](../src/backends/wasm/dom_shell/assets/stream_swap/close.mjs)

- **JS** — Install observers, locate slots, sentinel and template nodes, check root identity, wait for the registered admitter and perform authorized replacements.
- **Rust** — Generate expected markers and prefix rules in Rust. Bind late observations to the mounted epoch before admitting a swap. Early JS needs its own physical limits.
- **Measure hydration** — Incremental slot observations versus one snapshot per ready fragment.

### 47. Early edits

`stream_swap/` [`shared_prehydrate_journal_js`](../src/backends/wasm/dom_shell/assets/stream_swap/shared_prehydrate_journal_js.mjs) · `hydrate/` [`install_journal`](../src/backends/wasm/dom_shell/assets/hydrate/install_journal.mjs)

- **JS** — Capture input, change, selection, focus, form scope, radio group and element identity before the broker exists. Restore focus and dispatch real input later.
- **Rust** — After bind, move coalescing and supersession rules, edit order and replay eligibility to Rust using observed identifiers. Early capture must be independently bounded.
- **Measure hydration** — Summaries versus full values at bind. Include many edits to one control and many distinct controls.

### 48. Early registration

`staged_hydration/` [`early_adoption`](../src/backends/wasm/dom_shell/assets/staged_hydration/early_adoption.mjs), [`swap_registration`](../src/backends/wasm/dom_shell/assets/staged_hydration/swap_registration.mjs)

- **JS** — Register and withdraw the live callback, observe current roots and fragment nodes and check the callback still belongs to this mount.
- **Rust** — Derive synthetic ID allocation and allowed swap scope from the same Rust ownership table. Keep broker scratch validation.
- **Measure hydration** — Named table reuse versus per-fragment serialization during streaming.

### 49. Replay indexing and schema

`hydrate/` [`flush_swaps`](../src/backends/wasm/dom_shell/assets/hydrate/flush_swaps.mjs), [`mount_replay`](../src/backends/wasm/dom_shell/assets/hydrate/mount_replay.mjs) · `staged_hydration/` [`scripts`](../src/backends/wasm/dom_shell/assets/staged_hydration/scripts.mjs)

- **JS** — Locate script elements, capture raw text and attributes, verify live containment, keep rollback nodes and clear consumed elements.
- **Rust** — Move indexReplayScripts eligibility, prefix and actor association, strict key and schema checks, loose-mode compatibility, numeric limits, store revisions and snapshots to one Rust decoder before replay.
- **Measure hydration** — Bounded raw script transfer versus compact typed facts. Track peak memory for long replay logs.

### 50. Adoption

`hydrate/` [`serialize_subtree`](../src/backends/wasm/dom_shell/assets/hydrate/serialize_subtree.mjs), [`top_level_hydrate`](../src/backends/wasm/dom_shell/assets/hydrate/top_level_hydrate.mjs) · `staged_hydration/` [`dom`](../src/backends/wasm/dom_shell/assets/staged_hydration/dom.mjs)

- **JS** — Inspect real nodes in order, check live identity again, preserve opaque boundaries, serialize observations, bind handles and apply approved comment replacements.
- **Rust** — Broker owns adoption. Move remaining expected-versus-observed tag, attribute, root and child decisions to its typed inspection if derivable from observations.
- **Measure DOM and hydration** — Bundle contiguous subtree observations versus finer chunks. Keep a separate read-only pass until validated.

### 51. Strict event queue

`events/` [`hydration_events`](../src/backends/wasm/dom_shell/assets/events/hydration_events.mjs)

- **JS** — Peek and take the actual journal, measure UTF-8 lengths, report kinds, retain browser objects and execute authorized flushes. Keep compatibility-only event variants off the staged path.
- **Rust** — Move edit credits, overflow, phase order, failure latch and final release authorization to the hydration session. Distinguish journal snapshots from new deliveries.
- **Measure hydration** — Batch length-only snapshots versus individual edit admission. Never send the raw values just for accounting.

### 52. Confirmation and release

`staged_hydration/` [`flow`](../src/backends/wasm/dom_shell/assets/staged_hydration/flow.mjs)

- **JS** — Read live focus and edits, freeze host receipt, call confirmReplay synchronously, observe literal true, await real preload, recheck disposal and invoke listeners, activations and work.
- **Rust** — Plan replay, required phases, independently valid receipt facts, allowed activation order and allowed recovery scope in Rust. Confirm only after the last admitted observation.
- **Measure hydration** — One bounded activation list versus per-slot releases. Preserve preloading and listener order.

### 53. Recovery and fallback

`staged_hydration/` [`recovery`](../src/backends/wasm/dom_shell/assets/staged_hydration/recovery.mjs) · `hydrate/` [`reset_slot`](../src/backends/wasm/dom_shell/assets/hydrate/reset_slot.mjs), [`reset`](../src/backends/wasm/dom_shell/assets/hydrate/reset.mjs), [`fallback`](../src/backends/wasm/dom_shell/assets/hydrate/fallback.mjs), [`mount_hydrate_open`](../src/backends/wasm/dom_shell/assets/hydrate/mount_hydrate_open.mjs), [`mount_hydrate_tail`](../src/backends/wasm/dom_shell/assets/hydrate/mount_hydrate_tail.mjs)

- **JS** — Reset the actual instance, reattach a safe slot, run asynchronous context checks and restore current edits and focus. Keep references for rollback.
- **Rust** — Choose strict rejection, local replacement or full fallback, guard generation changes and define when recovery stops retaining the edit journal. Reuse Rust replay snapshots.
- **Measure hydration** — Replay snapshot restoration versus reconstructing observations on replacement.

## Optional adapters

### 54. Lazy module loader

`core/` [`lazy_globals`](../src/backends/wasm/dom_shell/assets/core/lazy_globals.mjs), [`mount_lazy`](../src/backends/wasm/dom_shell/assets/core/mount_lazy.mjs)

- **JS** — Set integrity on the module actually executed, associate registration with the real script, retain host-provided byte identity, observe load, retry, cancellation, pointer captures, update, disposal and stale completion.
- **Rust** — Generate accepted adapter identities and feature-to-pin mapping once. Move lifecycle eligibility, failure category and retry state to Rust using opaque generation IDs.
- **Measure startup and adapter** — Cache reuse and waiting for first adapter versus repeated mount and disposal.

### 55. Document editor

`adapters/` [`documents_open`](../src/backends/wasm/dom_shell/assets/adapters/documents_open.mjs), [`document_editor_core`](../src/backends/wasm/dom_shell/assets/adapters/document_editor_core.mjs), [`documents_close`](../src/backends/wasm/dom_shell/assets/adapters/documents_close.mjs)

- **JS** — Read contenteditable, beforeinput, composition, clipboard and DOM selection. Render DOM, restore focus and caret and observe native history interactions.
- **Rust** — Move block IDs, document and inline normalization, paste/splice meaning, marks, outline, undo and redo transitions and count/byte eviction to a shared Rust document model. Preserve the separate web emitter.
- **Measure adapter** — Transfer edit deltas versus whole document snapshots. Include IME, selection, large documents and undo.

### 56. Drag

`adapters/` [`drag`](../src/backends/wasm/dom_shell/assets/adapters/drag.mjs)

- **JS** — Own pointer capture, hit-test the actual DOM, sanitize and attach an overlay, mutate classes and clean up on release or disposal.
- **Rust** — Move permitted source/target pairs, actor and group eligibility, cancellation and final drop semantics to a typed transition.
- **Measure adapter** — Hit testing and target scoring per move versus once per frame with the final drop rechecked.

### 57. Point canvas

`adapters/` [`canvas`](../src/backends/wasm/dom_shell/assets/adapters/canvas.mjs)

- **JS** — Read real dimensions, pointer and keyboard events, schedule frames and paint the canvas.
- **Rust** — Put scene schema, allowed selections, camera defaults and emitted event meaning in Rust.
- **Measure adapter** — Projection, camera updates and nearest-point search per pointer move versus batched geometry.

### 58. Board

`adapters/` [`canvas_board`](../src/backends/wasm/dom_shell/assets/adapters/canvas_board.mjs)

- **JS** — Draw, measure text, place and focus the actual inline editor and capture native gestures.
- **Rust** — Move permitted edit actions, coordinate constraints, snap rules and final node/edge changes to Rust.
- **Measure adapter** — Transforms, snapping, edge routing and hit tests on every drag versus one geometry batch per frame.

### 59. Force graph

`adapters/` [`force_graph`](../src/backends/wasm/dom_shell/assets/adapters/force_graph.mjs)

- **JS** — Observe viewport and frame times, paint the graph, own pointer and animation frame handles.
- **Rust** — Move data validation, allowed node and link actions and event construction to Rust.
- **Measure adapter** — Simulation integration, spatial lookup and camera geometry per frame, including the cost of copying positions.

### 60. Tile map

`adapters/` [`tile_map`](../src/backends/wasm/dom_shell/assets/adapters/tile_map.mjs)

- **JS** — Create images, observe actual failures, manage image lifetimes, draw tiles and labels and read gestures.
- **Rust** — Move allowed tile sources, key construction, coordinate limits and marker semantics to Rust. Preserve origin checks at the actual load.
- **Measure adapter** — Projection, label collision, tile selection and cache replacement versus one native frame batch.

## Compatibility paths and other inputs

### 61. Previous startup and stats

`loader/` [`immediate_abi`](../src/backends/wasm/dom_shell/assets/loader/immediate_abi.mjs), [`immediate_config`](../src/backends/wasm/dom_shell/assets/loader/immediate_config.mjs), [`immediate_isolation`](../src/backends/wasm/dom_shell/assets/loader/immediate_isolation.mjs), [`immediate_load`](../src/backends/wasm/dom_shell/assets/loader/immediate_load.mjs), [`immediate_plan`](../src/backends/wasm/dom_shell/assets/loader/immediate_plan.mjs), [`immediate_validate_isolation`](../src/backends/wasm/dom_shell/assets/loader/immediate_validate_isolation.mjs), [`immediate_validate`](../src/backends/wasm/dom_shell/assets/loader/immediate_validate.mjs) · `core/` [`immediate_bind`](../src/backends/wasm/dom_shell/assets/core/immediate_bind.mjs), [`immediate_exports`](../src/backends/wasm/dom_shell/assets/core/immediate_exports.mjs), [`immediate_isolation_check`](../src/backends/wasm/dom_shell/assets/core/immediate_isolation_check.mjs), [`immediate_relay_validation`](../src/backends/wasm/dom_shell/assets/core/immediate_relay_validation.mjs), [`shared_program_call`](../src/backends/wasm/dom_shell/assets/core/shared_program_call.mjs), [`unpinned_wasm`](../src/backends/wasm/dom_shell/assets/core/unpinned_wasm.mjs), [`immediate_telemetry`](../src/backends/wasm/dom_shell/assets/core/immediate_telemetry.mjs) · `lifecycle/` [`isolated_stats`](../src/backends/wasm/dom_shell/assets/lifecycle/isolated_stats.mjs), [`immediate_unmount_reset`](../src/backends/wasm/dom_shell/assets/lifecycle/immediate_unmount_reset.mjs), [`release_telemetry`](../src/backends/wasm/dom_shell/assets/lifecycle/release_telemetry.mjs)

- **Current role** — Preserve the existing load, snapshot and unmount behavior as a reference.
- **Disposition** — Use the staged startup and counters after promotion. Preserve independent shared-VM callers.

### 62. Old frame interpreter

`attributes/` [`drag`](../src/backends/wasm/dom_shell/assets/attributes/drag.mjs), [`external`](../src/backends/wasm/dom_shell/assets/attributes/external.mjs), [`remove_href`](../src/backends/wasm/dom_shell/assets/attributes/remove_href.mjs), [`route`](../src/backends/wasm/dom_shell/assets/attributes/route.mjs), [`set_external`](../src/backends/wasm/dom_shell/assets/attributes/set_external.mjs), [`set_hydrated`](../src/backends/wasm/dom_shell/assets/attributes/set_hydrated.mjs), [`set`](../src/backends/wasm/dom_shell/assets/attributes/set.mjs) · `core/` [`immediate_actor_state`](../src/backends/wasm/dom_shell/assets/core/immediate_actor_state.mjs), [`immediate_dom`](../src/backends/wasm/dom_shell/assets/core/immediate_dom.mjs), [`immediate_fault_reset`](../src/backends/wasm/dom_shell/assets/core/immediate_fault_reset.mjs), [`immediate_frame_calls`](../src/backends/wasm/dom_shell/assets/core/immediate_frame_calls.mjs), [`immediate_slots`](../src/backends/wasm/dom_shell/assets/core/immediate_slots.mjs), [`immediate_reset`](../src/backends/wasm/dom_shell/assets/core/immediate_reset.mjs), [`mount_apply_after_bind_ops_prefix`](../src/backends/wasm/dom_shell/assets/core/mount_apply_after_bind_ops_prefix.mjs), [`mount_apply_before_bind_ops`](../src/backends/wasm/dom_shell/assets/core/mount_apply_before_bind_ops.mjs), [`mount_apply_effects_per_actor`](../src/backends/wasm/dom_shell/assets/core/mount_apply_effects_per_actor.mjs), [`mount_apply_frame_hydrate_mismatch`](../src/backends/wasm/dom_shell/assets/core/mount_apply_frame_hydrate_mismatch.mjs), [`mount_apply_frame_open_head`](../src/backends/wasm/dom_shell/assets/core/mount_apply_frame_open_head.mjs), [`mount_apply_frame_open`](../src/backends/wasm/dom_shell/assets/core/mount_apply_frame_open.mjs), [`mount_apply_remove_attr_prefix`](../src/backends/wasm/dom_shell/assets/core/mount_apply_remove_attr_prefix.mjs), [`mount_apply_return_and_wire`](../src/backends/wasm/dom_shell/assets/core/mount_apply_return_and_wire.mjs), [`mount_apply_set_attr_else`](../src/backends/wasm/dom_shell/assets/core/mount_apply_set_attr_else.mjs), [`mount_apply_telemetry_and_dispatch`](../src/backends/wasm/dom_shell/assets/core/mount_apply_telemetry_and_dispatch.mjs)

- **Current role** — Keep real DOM application, cleanup and prior error behavior for comparison.
- **Disposition** — Staged Rust already replaces the WFRM decoder, duplicate topology and projection decisions. Remove superseded isolated use only after promotion.

### 63. Old effects and dispatch

`dispatch/` [`deny_js`](../src/backends/wasm/dom_shell/assets/dispatch/deny_js.mjs), [`deny_wasm`](../src/backends/wasm/dom_shell/assets/dispatch/deny_wasm.mjs), [`deny`](../src/backends/wasm/dom_shell/assets/dispatch/deny.mjs), [`direct_js`](../src/backends/wasm/dom_shell/assets/dispatch/direct_js.mjs), [`direct_wasm`](../src/backends/wasm/dom_shell/assets/dispatch/direct_wasm.mjs), [`js`](../src/backends/wasm/dom_shell/assets/dispatch/js.mjs), [`network`](../src/backends/wasm/dom_shell/assets/dispatch/network.mjs), [`settle`](../src/backends/wasm/dom_shell/assets/dispatch/settle.mjs), [`then_js`](../src/backends/wasm/dom_shell/assets/dispatch/then_js.mjs), [`wasm`](../src/backends/wasm/dom_shell/assets/dispatch/wasm.mjs) · `core/` [`immediate_delivery`](../src/backends/wasm/dom_shell/assets/core/immediate_delivery.mjs), [`immediate_effects`](../src/backends/wasm/dom_shell/assets/core/immediate_effects.mjs), [`immediate_relay_state`](../src/backends/wasm/dom_shell/assets/core/immediate_relay_state.mjs), [`mount_dispatch_and_relays_per_actor`](../src/backends/wasm/dom_shell/assets/core/mount_dispatch_and_relays_per_actor.mjs), [`mount_run_effect_close`](../src/backends/wasm/dom_shell/assets/core/mount_run_effect_close.mjs), [`mount_run_effect_host_op`](../src/backends/wasm/dom_shell/assets/core/mount_run_effect_host_op.mjs), [`mount_run_effect_mid`](../src/backends/wasm/dom_shell/assets/core/mount_run_effect_mid.mjs), [`mount_run_effect_open`](../src/backends/wasm/dom_shell/assets/core/mount_run_effect_open.mjs), [`mount_run_effect_relay_dispatch`](../src/backends/wasm/dom_shell/assets/core/mount_run_effect_relay_dispatch.mjs) · `registration/` [`immediate_host`](../src/backends/wasm/dom_shell/assets/registration/immediate_host.mjs), [`immediate_policy`](../src/backends/wasm/dom_shell/assets/registration/immediate_policy.mjs) · `history/` [`mount_history_per_actor_helpers`](../src/backends/wasm/dom_shell/assets/history/mount_history_per_actor_helpers.mjs), [`remove_watcher`](../src/backends/wasm/dom_shell/assets/history/remove_watcher.mjs)

- **Current role** — Keep actual adapter callbacks and physical resources on the previous path.
- **Disposition** — Use Rust grant tables, effect state and recipient scheduling. Preserve the full previous bundle for rollback.

### 64. Old networking

`caps/` [`immediate_complete`](../src/backends/wasm/dom_shell/assets/caps/immediate_complete.mjs), [`immediate_confirm`](../src/backends/wasm/dom_shell/assets/caps/immediate_confirm.mjs), [`immediate_credential_tokens`](../src/backends/wasm/dom_shell/assets/caps/immediate_credential_tokens.mjs), [`immediate_credentials`](../src/backends/wasm/dom_shell/assets/caps/immediate_credentials.mjs), [`immediate_declarations`](../src/backends/wasm/dom_shell/assets/caps/immediate_declarations.mjs), [`immediate_direct`](../src/backends/wasm/dom_shell/assets/caps/immediate_direct.mjs), [`immediate_evaluator`](../src/backends/wasm/dom_shell/assets/caps/immediate_evaluator.mjs), [`immediate_failure`](../src/backends/wasm/dom_shell/assets/caps/immediate_failure.mjs), [`immediate_http`](../src/backends/wasm/dom_shell/assets/caps/immediate_http.mjs), [`immediate_readers`](../src/backends/wasm/dom_shell/assets/caps/immediate_readers.mjs), [`immediate_request_budget`](../src/backends/wasm/dom_shell/assets/caps/immediate_request_budget.mjs), [`immediate_response`](../src/backends/wasm/dom_shell/assets/caps/immediate_response.mjs), [`immediate_stream`](../src/backends/wasm/dom_shell/assets/caps/immediate_stream.mjs), [`immediate_wasm_call`](../src/backends/wasm/dom_shell/assets/caps/immediate_wasm_call.mjs), [`immediate_wasm_dispatch`](../src/backends/wasm/dom_shell/assets/caps/immediate_wasm_dispatch.mjs), [`mount_js_caps`](../src/backends/wasm/dom_shell/assets/caps/mount_js_caps.mjs), [`mount_stream_start`](../src/backends/wasm/dom_shell/assets/caps/mount_stream_start.mjs)

- **Current role** — Keep trusted and confined adapters and original transport behavior as comparison inputs.
- **Disposition** — Use the staged request, status, attempt, stream and receipt decisions. Keep independent legacy imports working.

### 65. Old hydration

`core/` [`immediate_gate_state`](../src/backends/wasm/dom_shell/assets/core/immediate_gate_state.mjs) · `hydrate/` [`adoption`](../src/backends/wasm/dom_shell/assets/hydrate/adoption.mjs), [`advance_recovery`](../src/backends/wasm/dom_shell/assets/hydrate/advance_recovery.mjs), [`apply_bind_ops`](../src/backends/wasm/dom_shell/assets/hydrate/apply_bind_ops.mjs), [`early_adoption`](../src/backends/wasm/dom_shell/assets/hydrate/early_adoption.mjs), [`immediate_adopt`](../src/backends/wasm/dom_shell/assets/hydrate/immediate_adopt.mjs), [`immediate_call`](../src/backends/wasm/dom_shell/assets/hydrate/immediate_call.mjs), [`immediate_class`](../src/backends/wasm/dom_shell/assets/hydrate/immediate_class.mjs), [`immediate_delivery`](../src/backends/wasm/dom_shell/assets/hydrate/immediate_delivery.mjs), [`immediate_effect_admission`](../src/backends/wasm/dom_shell/assets/hydrate/immediate_effect_admission.mjs), [`immediate_replay`](../src/backends/wasm/dom_shell/assets/hydrate/immediate_replay.mjs), [`immediate_store_admission`](../src/backends/wasm/dom_shell/assets/hydrate/immediate_store_admission.mjs), [`immediate_store_delivery`](../src/backends/wasm/dom_shell/assets/hydrate/immediate_store_delivery.mjs), [`immediate_swap_registration`](../src/backends/wasm/dom_shell/assets/hydrate/immediate_swap_registration.mjs), [`mount_hydrate_per_actor`](../src/backends/wasm/dom_shell/assets/hydrate/mount_hydrate_per_actor.mjs), [`recovery`](../src/backends/wasm/dom_shell/assets/hydrate/recovery.mjs)

- **Current role** — Preserve previous inspection, listener and fallback behavior for compatibility tests.
- **Disposition** — Use Rust staged adoption, replay and replacement. Keep the shared-VM contract separate.

### 66. Shared VM

`legacy/` [`legacy_cleanup`](../src/backends/wasm/dom_shell/assets/legacy/legacy_cleanup.mjs), [`legacy_stats`](../src/backends/wasm/dom_shell/assets/legacy/legacy_stats.mjs), [`mount_apply_effects_legacy`](../src/backends/wasm/dom_shell/assets/legacy/mount_apply_effects_legacy.mjs), [`mount_boot_helpers_legacy`](../src/backends/wasm/dom_shell/assets/legacy/mount_boot_helpers_legacy.mjs), [`mount_dispatch_legacy`](../src/backends/wasm/dom_shell/assets/legacy/mount_dispatch_legacy.mjs), [`mount_hydrate_close`](../src/backends/wasm/dom_shell/assets/legacy/mount_hydrate_close.mjs), [`mount_hydrate_fallback_history_cleanup`](../src/backends/wasm/dom_shell/assets/legacy/mount_hydrate_fallback_history_cleanup.mjs), [`mount_hydrate_fallback_mount_legacy`](../src/backends/wasm/dom_shell/assets/legacy/mount_hydrate_fallback_mount_legacy.mjs), [`mount_hydrate_legacy_decode_and_open`](../src/backends/wasm/dom_shell/assets/legacy/mount_hydrate_legacy_decode_and_open.mjs), [`mount_hydrate_mid`](../src/backends/wasm/dom_shell/assets/legacy/mount_hydrate_mid.mjs), [`mount_hydrate_replay_history_hook`](../src/backends/wasm/dom_shell/assets/legacy/mount_hydrate_replay_history_hook.mjs), [`mount_hydrate_ssr_body`](../src/backends/wasm/dom_shell/assets/legacy/mount_hydrate_ssr_body.mjs), [`mount_legacy_actor_shims`](../src/backends/wasm/dom_shell/assets/legacy/mount_legacy_actor_shims.mjs), [`mount_open_actors_legacy`](../src/backends/wasm/dom_shell/assets/legacy/mount_open_actors_legacy.mjs), [`mount_open_stats_legacy_fields`](../src/backends/wasm/dom_shell/assets/legacy/mount_open_stats_legacy_fields.mjs)

- **Current role** — Maintain opt-out boot, shims, live writes, recovery, stats and cleanup for that profile.
- **Disposition** — Frame, effect, replay and store interpretation are deterministic. A future migration needs its own shared-state and compatibility contract.

### 67. Synthetic host

`host/` [`fixture`](../src/backends/wasm/dom_shell/assets/host/fixture.mjs)

- **Current role** — Keep the test executor and injection of write failures outside production.
- **Disposition** — Exercise the same broker transitions in tests. No shipping reduction credit.

### 68. Static output

`page/` [`base.css`](../src/backends/wasm/dom_shell/assets/page/base.css), [`fetch.html`](../src/backends/wasm/dom_shell/assets/page/fetch.html), [`font.css`](../src/backends/wasm/dom_shell/assets/page/font.css), [`font.html`](../src/backends/wasm/dom_shell/assets/page/font.html), [`index.html`](../src/backends/wasm/dom_shell/assets/page/index.html), [`keyframes.css`](../src/backends/wasm/dom_shell/assets/page/keyframes.css), [`media.css`](../src/backends/wasm/dom_shell/assets/page/media.css), [`parameter.css`](../src/backends/wasm/dom_shell/assets/page/parameter.css)

- **Current role** — The browser parses markup, CSS and preload links. These files contain no separate JS decision engine.
- **Disposition** — Rust already selects and escapes the page and style data. Keep the templates reviewable.
