# Pre-Stage 6C — Thin DOM shell implementation specification

See the [conversion and review record](pre-stage-6c-conversion.md) for the implementation, additional packets and review findings.

**C1 implementation in progress.** See the [implementation evidence and open gates](pre-stage-6c-benchmarks.md#promotion-ledger). This specification expands the [WIR and WASM roadmap](wir-wasm-verification-plan.md). It applies to the isolated per-actor profile after Pre-Stage 6B. The owner selected [6C for isolated authoring builds](wasm-target.md#selecting-the-isolated-runtime) before closing the historical performance gates. Compatibility, browser qualification and proof work remain separate. The historical proposal below records the original promotion criteria.

Start with the [migration reviews](#required-migration-reviews) for sequencing, the [host ABI](#42-candidate-host-abi-v1) for interface work, the [worked turn](#a-worked-turn) for the first fixture and the [promotion record](#promotion-record) for release evidence.

## 1. Scope and baseline

Implement one stateful coordinator in the existing Rust broker per mount. The actor VM owns rendering. The broker validates the entire actor frame and returns only the browser operations it admits. The host reports outcomes. Only the broker can publish the corresponding ownership changes, enqueue relays and make intents eligible for dispatch. The host retains live DOM checks, synchronous event behavior, external IO and object cleanup.

Keep the current public mount and app handle APIs, WIR1 and WFRM encodings, separate actor memories, native SSR frames, manifest feature masks, adapter identity checks, SES runtime and server authorization responsibilities. Preserve shared-VM execution via the explicit `--no-per-actor-isolation` choice and the existing no-actor profile. Do not introduce a virtual DOM, a second actor runtime, a general JavaScript interpreter or a new build language.

### Starting measurements

Use the committed Pre-Stage 6B report at `d0a3b10:docs/pre-stage-6b-benchmarks.md` as the reference for this proposal. The numbers below are historical. Record the exact integrated revision and remeasure it in 6C.0 before comparing candidates.

| Artifact | 9cb6acb | d0a3b10 | Provisional 6C goal |
|---|---:|---:|---:|
| Minimal isolated CSR, mask `0x1000`, minified bytes | 125,989 | 130,156 | Report bytes and change |
| Same CSR, gzip bytes | 36,215 | 38,177 | 15,000 |
| Minimal isolated SSR, mask `0x1800`, minified bytes | 188,585 | 187,235 | 65,000 |
| Same SSR, gzip bytes | 51,122 | 52,151 | Report separately |
| Broker, wasm32-wasip1 release bytes | 244,544 | 312,317 | Measure total bundle cost |
| Broker, wasm32-unknown-unknown release bytes | 223,142 | 292,050 | Measure total bundle cost |

The owner retired the 40,000-byte CSR target. Prefer a single deterministic Rust decision with a bounded input, explicit rejection and direct tests. Document which browser facts Rust still trusts. Extracting templates improves reviewability but earns no reduction in JavaScript or policy complexity. The frame interpreter accounts for about 11% of `core.rs` by source bytes at the reference revision. Top-level helpers, startup and loading account for about 30%. These weights only guide investigation. Attribute emitted bytes per mask after minification and measure the full application, including generated code and lazy modules.

## 2. Where decisions are made today

Locate these symbols at the 6B reference revision. Capture each transition in the reference trace before replacing its owner.

1. `src/backends/wasm/dom_shell/core.rs` — `installDomListener` samples native state and invokes `actor_dispatch_event`. The return value carries synchronous event flags.
2. `crates/actor-wasm-runtime/src/runtime.rs` — `run_transactional` ends a successful turn before `write_frame` drains effects and serializes patches and seven telemetry counters. Actor error recovery covers the actor turn. A later browser failure is outside that transaction. Delivery, store updates, hydration preparation and native SSR have related but distinct paths.
3. `crates/actor-wasm-runtime/src/ir_bin.rs` — `PatchOp`, `EffectIntent` and `encode_response_frame` already express rendering intent in WFRM. Keep WIR1, actor memory isolation, actor return flags, existing delivery encodings and native SSR output intact.
4. `crates/fetch-broker-wasm/src/dom_broker.rs` — `validate_frame_with_mode` validates the complete frame using a borrowed decoder and a staged overlay. It checks the effects structurally, consumes telemetry, rejects trailing bytes and **commits the ownership delta**. Admission of a particular network operation still comes later.
5. `core.rs` — `applyFrame` calls that export, receives status/count, then reads WFRM again. It maintains parent/child indexes, mutates nodes, handles browser quirks, schedules host views, allocates effect identities and dispatches work. Some live DOM discrepancies are logged and skipped. An exception can interrupt a partially applied frame.
6. `hydrate.rs` — `adoptSubtreeBeforeHydrateFrame` also reads WFRM for roots and bind positions. `decodeHydrateEffects` interprets replay-time effects. `caps.rs` still connects many broker calls, awaits and failure paths in each capability driver.

Treat producer completion, ownership publication and browser application as distinct milestones. Actor success can precede a failed browser insertion. The protocol must prevent continuation against divergent state.

## 3. Target ownership

The [remaining decision audit](pre-stage-6c-dom-shell-audit.md) separates
browser obligations, Rust decisions and placement experiments for the
measured candidate. Its [source register](pre-stage-6c-dom-shell-register.md)
maps mixed responsibilities to the implementing files and distinguishes
the immediate and shared-VM compatibility paths.

```text
 Rust compiler ── bundle, pins, feature mask, versioned configuration
                       │
 Browser event ── host bridge ── actor A WASM  ── WFRM ─┐
                      │          actor B WASM  ── WFRM ─┤
                      │                                 ▼
                      │                    Rust broker per mount
                      │                    ├─ frame and ownership
                      │                    ├─ effects and dispatch
                      │                    ├─ relay delivery order
                      │                    └─ hydration and release
                      │                                 │
                      ├──────── bounded commands ◀──────┘
                      └──────── observations and results ──▶ broker
```

Arrows between WASM instances denote host-mediated byte transfer. Each actor has its own memory. The broker contains no actor VM, executable app code or replica of each actor’s state. Keep the existing broker binary and its Rust library build. Add ordinary Rust modules under `crates/fetch-broker-wasm/src/` as responsibilities become clear.

| Owner | State it alone changes | Boundary |
|---|---|---|
| Actor runtime | App state, view reconciliation, local effect IDs, turn result | Existing actor inputs and WFRM outputs |
| Broker frame module | Actor generation, namespace, slot ownership, node identities, staged delta | A checked batch of browser actions and a pending ticket |
| Broker effects module | Correlation, allowed next operation, dispatch status, credits, cancellation and completion | Existing broker admission and transport functions, typed host requests |
| Broker relay module | Queue order, transaction grouping, recipient selection, sequence and pass budgets | Existing route admissions and encoded actor deliveries |
| Broker hydration module | Replay cursor, matching, binding status and release permission | Existing HydrationGate and replay admission |
| Browser bridge | Actual WebAssembly instances, DOM handles, event callbacks, focus, composition, readers, timers, abort handles and opaque adapter instances | Execute one request, report outcomes and dispose resources |
| Host application | Credential material, replay approval, provider access and authorization | Existing host callbacks and server responsibilities |

Use a small coordinator that dispatches to these modules. Keep per-domain transitions independently callable with plain Rust inputs. The existing `Broker` already holds session, relay, host-op, DOM and gate state. Reuse it and its admission functions. Avoid a second copy of their grant or lifecycle rules. The current global broker uses `try_lock` inside the WASM instance. Return to the host before any browser call or callback. Never wait for an external operation while holding that lock.

### 3.1 Which decisions belong in Rust

The criterion is authority over observable Wodget behavior. When a choice
can be made from the admitted program, previous state and bounded observations,
make it in the compiler, actor or broker. Write down the rule independently
of the implementation. Given the same observations, two conforming hosts
must agree on the actor state, permitted commands, recipients, order and
terminal outcomes. A host observation can be false. The broker must still
check everything decidable from its own state.

The [language guide](developers/language.md) describes the author model.
These are the host-facing rules used for this stage. They narrow that model
to actor turns, observable work and failure. They leave browser scheduling,
pixels, accessibility APIs and remote server behavior outside the model.
They do not constitute a complete language specification.

| Language observable | Required behavior for a fixed input trace | Rust owner and future verification scope |
| --- | --- | --- |
| Action on actor state | A turn uses the bound generation and the current event. A retired listener cannot drive a replacement actor. Actor transaction success and DOM publication are separate events. | Actor action semantics and event admission, Stages 6 and 7A |
| Render | Applying the ordered accepted patches to the prior abstract tree must yield the reconciled view, preserving identity, ordering, slot ownership and opaque boundaries. Reject the entire invalid frame before exposing any writes. | Actor reconciliation and broker projection, 7C |
| Publication | A matching full acknowledgement publishes exactly once. A partial failure retires the affected scope without releasing its work. A stale acknowledgement has no effect. Earlier browser writes may remain visible. | Broker frame session, 7C |
| Effects | For each invocation, require its grant and a current attempt. One Issue permits one external dispatch. An uncertain mutation stays Unknown until reconciled. No automatic retry may duplicate it. | Effects, capability and transport coordinators, 7B |
| Shared state | A transaction becomes one ordered admitted batch per eligible recipient. A malformed row cannot publish a prefix. Cancellation, exhaustion and stale generations must preserve the declared delivery rules. | Relay and resource coordinators, 7B and 7E |
| Hydration | A held actor cannot release live effects or listeners. Require valid adoption, complete admitted replay and explicit confirmation. Rejection must follow the specified failure or recovery transition. | Hydration and replay, 7D |

For each row retain an independent input, expected transition and failure
trace. Test the executable Rust transition directly, then compare the
same trace through WASM and the named JS executor. A future proof would
have to connect the Wodget program to WIR, WIR to actor steps and each
accepted step to the abstract host trace. Showing only that a decoder
accepts its own encoder would leave those obligations open. All new work
here remains C1 under the repository scope rules.

### 3.2 What to keep in the auditable browser layer

**Direct browser access.** The current WASM ABI cannot directly operate on
DOM nodes, native events, JS promises or browser resource objects. A Rust
binding would still require host imports for these operations.

**Local timing and identity.** Keep the following operations next to their
real objects. Each handler should expose the observation it captures, the
bounded command or preauthorized flag it consumes, the browser call it makes
and the result it reports. Document synchronous reentrancy and the release
path for every retained handle.

| JS responsibility | Rust decision that bounds it |
| --- | --- |
| Instantiate verified bytes, retain real instance identity, copy memory before reentry, enforce buffer bounds and check reply correspondence | Select the profile, version, required exports, features and permitted registrations |
| Resolve actual nodes and anchors, check live containment at the write, apply DOM changes and report the first failure | Decide ownership, permitted operations, patch order, releases and recovery scope |
| Read event fields, call preventDefault synchronously, track IME composition, native selection, focus and user activation | Set listener revision and synchronous flags, decide eligibility, ordering and stale-event handling |
| Read scripts and live form edits before WASM is ready, retain a bounded journal and invoke the host confirmation callback | Validate records, match grants and turns, reconcile edits and authorize activation |
| Drive fetch, streams, timers, aborts, history and pinned lazy modules, retain native handles and dispose them | Decide attempts, credits, deadlines, cancellation, retries, classification and terminal mapping release |
| Report snapshots and call application hooks | Calculate publication, reconciliation, actor counter deltas and aggregate totals |

Keep pre-WASM checks necessary for safe bootstrap, byte integrity, bounded
capture and failure containment. Recheck semantic claims when the broker
is available. Avoid introducing a WASM crossing per property read or DOM
write. Keep codecs generated from typed layouts where practical and audit
their emitted source. JS remains trusted for sampling, timely synchronous
actions, faithful delivery and physical execution. The Rust model can
constrain a command without establishing that the browser executed it.

Remaining review areas include replay envelope checks, activation and early
edit scheduling, JS capability error classification, manifest provenance
and nested input policy. Mark each as moved, mechanically enforced or retained
with an explicit host dependency and a browser fixture before promotion.
Removing lines, compressing syntax or extracting files alone cannot close
a decision. Use the [audit guide](../src/backends/wasm/dom_shell/ASSETS.md)
to locate the executed fragments.

## 4. Host interface and data movement

### 4.1 Integration points

| File or proposed module | Implementation responsibility |
|---|---|
| `crates/fetch-broker-wasm/src/dom_broker.rs` | Factor preparation from commit. Produce browser records while validating the existing patch walk. |
| `broker.rs` and new `host_session.rs` in that crate | Own one protocol mode, binding table, generation counters, pending frame, domain queues and limits. Keep the locking wrapper in `lib.rs`. |
| New `host_wire.rs` and a small shared Rust schema module | Define version, tags, field widths, limits and errors once. Generate the host codec at compiler build or emission time. Keep compiler dependencies out of the shipped broker. |
| New `effects.rs` and `relay_drain.rs`, existing `transport.rs` and `hydration.rs` | Implement deterministic steps over typed state and observations. Invoke existing admission functions directly. |
| `src/backends/wasm/{manifest,bundle,mod}.rs` | Advertise the mode and ABI, validate the catalog and actual module signatures, record artifact identity, reject incompatible pairs. |
| `src/backends/wasm/dom_shell.rs` and `dom_shell/` | Select complete functions, generate bridge codecs, execute commands, capture observations and maintain browser handles. |
| `crates/actor-wasm-runtime/src/ir_bin.rs` | Use existing encoders as compatibility references. Extract small shared field definitions if required. Keep actor and broker dependency graphs independent. |

### 4.2 Candidate host ABI v1

Add `host_abi_version` alongside the manifest broker version fields. Require an exact match among the selected shell, manifest, runtime catalog and broker export. Validate WASM signatures during packaging and check runtime overrides before use. A missing field selects the previous protocol only for explicitly compatible old artifacts. A new shell requiring v1 must reject a missing field. Never downgrade or switch profiles after a failure.

Use three new exports and the existing output accessors. All values crossing a WASM scalar boundary below are 32-bit.

```text
broker_host_abi_version()            -> u32
broker_host_input_ptr(len)           -> ptr or 0
broker_host_step(len)                -> i32
broker_output_ptr(), broker_output_len()
```

The single step entry decodes a closed request and calls a typed Rust method. Return 1 with one valid response envelope for handled requests, including domain rejection and stale observations. Return a negative status and clear prior output for invalid framing, unavailable state or internal failure. Treat zero, a trap or a malformed reply as an unusable channel. If execution may have advanced, retire the affected scope. Use bounded reserve with checked arithmetic. Copy output to stable host storage before another mutating export, memory growth, callback or await.

**Wire format.** Use little-endian fixed-width integers. Start with four ASCII bytes `WHST`, version u16, tag u16 and body length u32 excluding this 12-byte header. Follow with the exact body. Encode sequences and byte strings with u32 counts, strings with strict UTF-8 byte lengths, optional fields with a 0/1 byte, and counters wider than 32 bits as low and high u32 words. Reject unknown tags, invalid discriminants, impossible counts, truncation and trailing bytes. Define the schema and independent example bytes for each tag before implementing its driver.

| Request tag | Typed body in order | Permitted result |
|---|---|---|
| 1 Bind | Mount epoch, profile, effective configuration and ordered instance slots | Bound or Reject |
| 2 Prepare | Binding, turn, mode, optional causal operation key, unchanged WFRM bytes | Apply, Inspect, Stale, Retire or Reject |
| 3 Finish | Ticket, applied count, optional first failure with index and code | Work, Retire, Stale or Reject |
| 4 Observe | Operation key, observation sequence, closed outcome and bounded payload | Work, Retire, Stale or Reject |
| 5 Dispose | Mount or binding scope, reason | Cleanup or Stale |
| 6 Adopt | Inspection ticket, ordered observations and temporary handle references | Apply, Stale, Retire or Reject |

Use response tags 101–108 in order for Bound, Apply, Inspect, Work, Retire, Stale, Reject and Cleanup. Bound returns the admitted bindings and effective limits. Apply and Inspect return the ticket and a bounded vector of records. Work may be empty. Retire carries scope, reason and cleanup items. Reject carries domain, stable code and optional source index. Stale carries no new work. Cleanup lists resources by kind and handle. Carry each record as a u16 tag and a length-delimited body. Include a source patch index on each DOM command so expansion still yields useful diagnostics.

- A **binding** is the mount epoch, actor index and generation. Bind it to an admitted program, actual host-owned instance slot and permitted surfaces during initialization. The host allocates the epoch. The broker issues generations on initial binding and authorized replacement. Each starts with turn 1. Increment only on successful publication. Use u32 for indices and u64 for monotonic counters. Reject exhausted counters before reuse.
- A **ticket** is a binding, turn and broker-issued serial. Keep one synchronous frame or inspection pending per mount. Reject a second prepare while pending. A finish for another serial cannot consume the current ticket. A failed or lost acknowledgement must never trigger automatic resubmission.
- A **handle** is a binding, local ID and revision. Include the listener revision for callbacks. A resource released and recreated in one turn gets a fresh revision. An **operation key** binds a resource to an invocation and attempt serial. Resolve grants from registered metadata. Never trust a payload to identify its originating actor.
- Keep a separate monotonic observation sequence per live operation. Ignore obsolete generations and duplicates. Reject gaps and impossible transitions on the current operation. Retain no per-completion tombstone map. Use live entries and non-reused serials to reject late callbacks. Preserve the trusted instance-to-channel and faithful-delivery premises.

At Bind, select the staged or immediate protocol for the entire mount. Preserve the legacy validation wrapper and existing wire versions for its consumers. Prevent mutating legacy calls from bypassing staged ownership, hydration, routing or lifecycle transitions in a v1 session. Internal Rust calls should reuse the same admissions and typed results without recursively calling WASM exports or clearing the pending frame through shared scratch buffers.

**Actor delivery.** For each broker-directed delivery, issue one work record containing a bound recipient, causal operation key, closed actor entry point and encoded actor input. Reserve its position in the drain before returning to the browser. The host calls only the specified export on the bound instance. Return a successful frame through Prepare with that key. Report a permitted empty result, actor error or trap through Observe. Consume each causal key once and release the next dependent delivery only after the current result is settled. Validate the expected recipient, generation and entry point. A native event or mount turn uses its own explicit mode and carries no delivery key. The bridge is responsible for faithfully associating actual actor output with the issued call.

**Serial execution.** While a ticket is pending, accept the matching Adopt or Finish, or disposal. Retain other deferrable observations in a bounded host queue, preserving arrival order. A nested normal prepare is a protocol error. After the ticket settles, pass observations back through the coordinator before consuming newly invalidated work. If disposal of another scope can affect the current batch, abort the batch and retire the mount. Never hold the broker lock around a call into another WASM instance.

### 4.3 Data movement and bounds

Project validated operations during the broker walk. Borrow strings while decoding, then retain owned staged state and encode only fields needed by the browser. Hold intents and telemetry inside Rust. Use owned batched output first. If copies dominate, evaluate checked ranges into an immutable, ticket-scoped snapshot. The executor must never scan raw WFRM. For hot native event input, generate the existing actor encoder from shared field definitions. Use independent golden bytes to catch mistakes common to both generated endpoints.

| Resource | Admission rule | Release point |
|---|---|---|
| Frame | Preserve 6B maxima of 16 MiB per WFRM, 4 MiB per string, 262,144 patches and 131,072 tracked nodes, plus stricter applicable limits | Finish, reject or disposal |
| Projection | Budget header, records, payload bytes, subtree releases, staged handles and output copies before expansion. An envelope must allow a legal maximum-sized frame plus its metadata. | Once copied and consumed, release scratch references. Keep only the pending delta and associated work until finish. |
| Work and callbacks | Enforce separate per-actor and mount totals for records, bytes, steps, live operations and deferred observations. Reserve terminal cleanup capacity. | Drain, cancellation, retirement or disposal |
| Streaming and replay | Carry existing byte, chunk, entry, nesting and pass allowances across resumptions. Charge before retaining or expanding data. | EOF, failure, confirmation, cancellation or disposal |

In 6C.0 record existing limits and fixtures. In 6C.2 publish concrete candidate maxima for each new queue, scratch buffer and projection in the shared schema. Derive them from worst-case legal expansion and supported workload bounds. Require exact-limit and one-over fixtures. Any newly rejected valid workload needs an explicit compatibility decision before promotion. Return bounded chunks of eligible follow-up work through continuation observations when needed. Keep structural DOM application synchronous and preflight the entire batch before mutation.

### 4.4 Startup and registration

Factor the bootstrap into a minimal trusted loader and a Rust configuration admission step. The loader still resolves host overrides, captures browser APIs, checks artifact identities and required exports, instantiates the broker and enforces isolation selection. It cannot ask an unvalidated broker to vouch for its own identity.

Afterwards register normalized actor, slot, grant, route, relay and adapter metadata once. Reuse cached grant admission, relay initialization, DOM slots and replay bindings. Derive the registration from the **effective** manifest, retaining explicit empty grant lists. If the compiler emits compact tables, bind them to the same configuration and check consistency with host-supplied inputs. Avoid two independently authoritative manifests. Return stable indices for hot calls. Preserve lazy loading, early SSR admission and current bounded parallel loading. Measure setup bytes, instantiation time and pages before adding another artifact.

#### 4.4.1 Host operation registration

The staged v1 pair requires `broker_register_host_operations` in place of
`broker_init_host_grants`. Pin the matching experimental broker and shell.
Only the immediate profile continues to send numeric grants. The compiler
intersects declared uses with approved names in `manifest.rs`. The staged
loader snapshots `host_ops` and `actor_host_ops` together with
`structuredClone` before yielding control to a caller with a direct
manifest. The same snapshot supplies later adapter lookups.

The input uses little-endian u32 counts and UTF-8 strings prefixed by their
byte count. Read the actor count, operation count, then a name and adapter
for each operation. For each actor in slot order read a count followed by
that many names. Include empty rows. The broker accepts 1 through 4,096
actors, at most 4,096 operations and 4,096 total grants, 256 bytes per
string and 1 MiB for the entire input. Check the actor count against the
instances at startup and again against the DOM table at bind.

Rust rejects duplicate operation names, duplicate names within a row,
unknown grants or adapters, malformed encoding and trailing bytes. A name
may occur in different actors' rows. Rank distinct operation names in
ascending UTF-8 order starting at one. Success returns status 1 and one
u32 ID per operation in **input** order. The shell checks the output size
and caches these IDs. A failure exposes no partial IDs or new grants.
Only one installation may succeed and it must precede binding.

Rust maps `history_watch` and `session_info` to their respective replay
classes. Every other supported adapter requires an explicit no-replay
classification. The scoped grant index stores the actor and operation
pair with one slot, available only for target zero. The two policy
vectors have the same order. Both live admission and replay pass that
slot twice to the existing cached checker. Immediate registration keeps
the target and the independently located pair of slots. This checks consistency within the supplied manifest.
The origin of the authority, fidelity of the snapshot and execution of
the selected adapter are still premises. Exercise these boundaries with
the native host wire cases and `cdp_staged_host_registration` in readable
and minified builds.

#### 4.4.2 Slot registration

The staged early stream and final binding each submit a named table in
the existing DOM slot layout. The browser observes bound elements,
assembles declared names in order and fills unused default names from
the actor index up to the surface limit. Early registration declines an
invalid manifest. Final binding performs the full surface checks. Both
paths run `DomBrokerState::new`, which checks name validity and uniqueness
and invokes `surfaces::validate_slot_table` before retaining ownership.
This removes the second serialization of the same table without names.
The immediate adapter still requires `broker_validate_slot_table` and
`broker_hydration_state`. A matching staged pair omits both exports.

The staged non-confirming stream may register before ordinary broker
initialization. Each WHST request carries one u32 byte length and the
exact counted payload. Separate requests preserve the full subtree
limit without concatenating the table and fragment.

| Request | Condition | Rust result |
| --- | --- | --- |
| `EARLY_SLOTS` (7) | Before initialization and binding, no prior table | Validate a named table and keep an empty base. Return `WORK`. Reject repeat registration. |
| `EARLY_SWAP` (8) | The prebind base exists | Resolve the slot from the subtree header. Run normal admission in throwaway state. Return `WORK` or `REJECT` with code and index. |
| `OBSERVE/CHECK_SWAP` | Current actor binding and no pending ticket | Check against the mounted table in throwaway state. |

The first successful broker initialization preserves the base through
capability preload. Failed initialization, reinitialization, reset,
disposal or DOM binding drops it. Late prebind requests after binding
return `STALE`. Replace the active callback before awaiting host
context validation so a valid fragment arriving then uses the mounted
binding. Preserve recorded stream rejections across this handoff.
Strict confirmation skips early registration.
Staged actor retirement and disposal clear state through the channel.
Only immediate bundles require `broker_init_dom_slots`,
`broker_wfrm_input_ptr`, `broker_adopt_subtree` and `broker_reset_actor_dom`.

The same subtree writer serves early swap validation, held swap validation
and final adoption. Swap observations have no bound positions and take
fresh synthetic IDs. Final adoption uses the broker's bound positions,
skips opaque descendants and retains one transient ID sequence across
all roots of the actor. The browser remains trusted for node observations,
live element identity and the association with the selected root.

## 5. The frame protocol in detail

Start at `DomBrokerState::validate_frame_with_mode`. Split it just above `delta.commit(self)`. The existing immediate path can prepare, discard the browser projection, then commit. The new path stores the owned delta, ordered commands, pending intents and telemetry under a ticket. No borrowed overlay survives the Rust call.

```text
Idle ── valid frame ─▶ Prepared ── host applied ─▶ Commit delta ─▶ Release eligible work
  │                      │
  └─ reject              └─ failure, lost acknowledgement, dispose
        │                          │
        └──────────▶ Fence the affected generation and clean up
```

**Operation order matters.** A final delta cannot reconstruct every DOM operation. Preserve insert-before order from the original validated patches. The current child sets support membership and subtree traversal, not sibling order. Collect destruction records while `remove_subtree` visits live descendants. A remove and recreate of local node 7 in one turn must release the former listener and adapter without touching the replacement. Include revisioned handles in the commands. Keep any needed ordered child model explicit and costed.

| WFRM intent | Broker projection | Browser responsibilities |
|---|---|---|
| Create, mount, insert | Validated tag or namespace, node handle, slot, parent and optional anchor | Resolve real objects, verify actual root and anchor, perform DOM operation |
| Attribute/property write | Closed operation, target and checked value | Native property semantics, form drafts, selection, IME composition, select/option synchronization |
| Listener change | Replace or release a specific binding | Store actual callback and remove it exactly once, defer activation while held |
| Subtree removal | Detach root and ordered release list | Detach DOM, purge handles, pending callbacks, listeners and adapters |
| Focus, dialog, popover, image, SyncHost | Ordered activation records with readiness conditions | Respect connectivity, user activation, actual DOM containment and resource lifetime |
| Effect, relay, telemetry | Internal pending work and counters | Receive only permitted work and published stats |

The host should still check real containment, nested roots, opaque boundaries, ownership marks and anchor identity where required. Removing JS logical parent/child maps is conditional on equivalent live checks and complete release lists. Keep a registry for staged and committed browser handles so cleanup can find resources even after a partial write.

### Required frame transitions

| State and input | State after transition | Required observable outcome |
|---|---|---|
| Idle, expected live turn | Prepared | One ticket, fully validated batch and unpublished delta. No effect ID becomes dispatchable. |
| Idle, replay preparation with zero DOM patches | Prepared | Preserve matched replay intents and telemetry. Acknowledge the empty batch without entering live dispatch. |
| Idle, hydrate turn | Inspecting | Issue read-only walk requests. Retain uncommitted bind expectations. |
| Inspecting, matching Adopt | Prepared | Validate observations and binds together, including adopted namespace and opaque rules. Issue a fresh apply ticket for the same turn. |
| Prepared, matching Finish with all commands applied | Idle | Consume the ticket exactly once, commit ownership, publish counters once, advance turn and release only eligible work. Keep held hydration work private. |
| Prepared, matching failure or inconsistent applied count | Retired | Discard the delta and unreleased work. Return scoped cleanup. An inconsistent report is a protocol fault. |
| Any live state, Dispose | Disposed for that scope | Fence generation before any host cleanup. Invalidate matching tickets and queued work. Repeat disposal is harmless. |

Check the failure index against the reported successful prefix. A failure may have partially mutated its own target. Clean staged resources as well as the acknowledged prefix. Reject stale turns before parsing their frame. For a rejected current turn after actor success, enter recovery or retire. Never leave the actor eligible to continue merely because preparation failed. On a valid finish, separate publication from the subsequent admission of each intent. A denied effect uses its own error path and cannot reverse the frame.

Map all 18 existing patch variants to the command families above. Preserve the order of root and slot binding, element and text creation, text updates, attribute set/remove, typed property changes, listener replace/remove, insert, remove, dialog, popover, focus, host synchronization and hydration binds. Resolve special attribute handling for style, image source, native range, route links, drag bindings and recovery IDs explicitly. Preflight the full command envelope before executing it. Recheck live object relationships at the actual write. Preserve the existing distinction between detached staging nodes and connected roots.

### Published counters

Only a successful Finish advances frame metrics. Keep each actor's
latest published VDOM, action, render and state commit counters.
The public totals sum these four columns over actors. On a decreasing
render or state commit counter, the corresponding hook delta is the
new value. Otherwise it is the increase. A frame with a patch counts as
a DOM commit. Any patch, effect, positive render delta or positive
state commit delta counts as one reconciliation. A retired actor's last
published counters remain in the historical snapshot. Disposal reports
zero live nodes. Replacement during hydration precedes publication.

Live Finish Work carries patch count, seven raw actor counters and
effect count as u32, then render and state commit deltas as u32, a u8
with bits 0 and 1 for DOM commit and reconciliation. Allowed flag
values are 0, 2 and 3. Relay-enabled
profiles append their cursor before the counted resource list. The
fixture timer sink uses the same profile 2 reply and records handles.
The retired fixture-only profile 1 is rejected during binding. Require
matching pinned artifacts for the live experimental wire format.
The browser reads the whole reply before updating the public snapshot
or invoking the hook. Live stats retain the identity of the seven-word
telemetry array across frames. Disposal returns detached snapshots.

Observe EFFECT_COUNTS has no payload beyond the selector. Work returns
the active effect count as u32 and the four published u64 totals in
the order above. This read is available during hydration, a pending
write and an issued delivery. It never acknowledges the pending turn
or consumes a delivery. Before the first publication, replay can
supply the initial telemetry. Mount Cleanup (scope byte 0) and nested
input Reject carry the final four totals before Rust drops the session.
The browser retains that snapshot even if nobody called getStats.
Stale carries no counters. Actor-only cleanup leaves the session live.

After successful Finish, publish the raw counters, capture the commit
hook arguments and update all resource mappings before cancelling any
physical request. Abort listeners can synchronously read stats or
dispatch another event. Invoke the hook with its original snapshot
after cancellation, then start only resources still owned by the actor.

The host channel copies replies into exact-length readers. For a
reply of at most 1,024 bytes, it may reuse a reader for the same
request kind and length. The reader's tag, bytes and position are
refreshed together. Read them before the next call of that kind.
Retain a copy of any bytes needed beyond that point. A synchronous
Observe during a write has separate storage from Prepare and Adopt.
Recheck the memory buffer after each call and the offset before
copying, even if the length and request kind match.

### A worked turn

In 6C.2 run the single-actor subset with a staged timer intent and a recording sink for released work. In 6C.4 extend it to two actors, a real timer driver and the relay path described here. Use a synthetic fixture in which actors A and B both own a local node 7. A click on A toggles text, inserts a child, publishes a store transaction and starts a timer.

1. The listener selects A from its bound instance. It performs synchronous native validation, captures the event and calls A. Apply return bits 1 and 2 to prevent default and stop propagation on the same stack. These browser effects cannot be undone later.
2. The broker reads A’s frame once. It stages the ownership changes, the relay writes and the timer, returning the text and insertion commands for A with an opaque ticket.
3. The browser updates the text. If the anchor was moved externally, insertion fails. Report the command index and reason. Discard pending work, fence A and dispose its resources. A’s text may already have changed. B’s node 7 survives. No store publication or timer from that failed frame occurs.
4. On success, acknowledge exactly that ticket. Commit ownership, publish the frame counters and release the relay before starting deferred work. If B receives an admitted store batch, its response starts a separate frame. A cancellation in the drain can remove a queued operation before it starts.

The success trace must show exactly one frame publication for A before any dependent delivery to B. The failure trace must show a failed command index, no publication for that turn, no timer or relay, disposal of A’s staged handles and a subsequent successful turn for B. Add a separate case for a broker trap during finish that stops the entire mount.

### Failure and reentrancy rules

| Point of failure | Required behavior |
|---|---|
| Actor rejects input before producing a frame | Follow the existing actor error contract. No broker delta or DOM action. |
| Invalid frame, invalid tail or budget exceeded | Zero browser writes from that frame. Treat an already advanced producer as unusable except for an explicitly supported recovery path. |
| Required live DOM precondition fails, operation throws, or dispose interrupts apply | Stop the batch. Drop staged work. Invalidate the generation, clean staged and live resources, and quarantine the affected roots. Promote logged skips to fatal errors only through a documented behavior change. |
| Broker traps or the result of finish is uncertain | Stop dispatch. Tear down the mount if shared coordination state is uncertain. Do not retry the frame or its effects. |
| Post-commit adapter, focus or network operation fails | Report the specific operation outcome. Keep the committed DOM model unless that failure invalidates it. Use the existing failure policy for that class. |
| Completion arrives after disposal, cancellation or replacement | Reclaim its own resources, ignore delivery and leave current handles untouched. |

No rollback spans actor memory, the broker, the DOM and external IO. A fresh mount requires a defined state source and replay policy. An automatic retry could repeat a mutation. Where actor-only cleanup cannot establish root ownership, stop the mount.

JavaScript can reenter through focus, dialog behavior, host hooks and custom callbacks. Classify operations before moving them across the acknowledgement. Keep required synchronous writes in order. Run deferrable activations after acknowledgement only where observable ordering permits. Record any intentional change explicitly. Inline browser actions may already be visible on failure.

While a batch is applying, prevent recursive entry into the same actor or broker transition. Capture only deferrable observations in a bounded queue. Revalidate generation and listener binding on drain. For a nested event needing synchronous cancellation, use an already-admitted static handler policy where applicable. If the answer requires a new actor turn, move the triggering activation to a safe boundary or hold back that path from rollout. Never queue a live Event and assume a later callback can prevent default or recreate a user gesture. Exercise clipboard, navigation, form invalidity, focus and composition in a real browser.

### Nested input during a required write

The experimental pair uses `OBSERVE/NESTED_INPUT` (22) between
`APPLY` and `FINISH`. The body after the subtag is the 36-byte
writer ticket, 20-byte target binding, u32 listener ID, u32 number
already captured, one cancelable byte (0 or 1) and the listener
name occupying the rest of the message. A synthetic focus-within
transition reports `focuswithin` and 0. An activation that needs a
new actor decision reports listener ID zero. No ordinary click or
post-acknowledgement activation sends this message.

The broker requires the exact pending ticket and a live target,
which can belong to a sibling actor. It returns empty `STALE` on
either mismatch without consuming the pending turn. For current
identities, a nonzero listener, fewer than 256 entries and a
noncancelable `focus`, `blur`, `focusin`, `focusout` or `focuswithin`
are required together. Empty `WORK` permits one snapshot. Otherwise
Rust discards the session and returns empty `REJECT`. A delayed
`FINISH` cannot publish or release an intent after that rejection.

The host supplies the actual listener ID, name, cancelability and
array length, counting consumed entries through the outermost drain.
It checks listener object identity and target generation again before
dispatch. A capture exception, a recursive capture inside a sample,
or any reply other than empty `WORK` interrupts the write and stops
the mount. Detach the interrupted channel before the setter resumes.
An immediate stats read must still see the last published frame.
No live event survives capture. This adds a conditional
broker call for reentry only and retains the browser premises above.

## 6. Effects and transport

The current `allocShellEffectId`, `brokerOpenCall`, `brokerIssue`, capability drivers and response evaluation collectively decide lifetimes. Keep the existing broker step and admission functions authoritative. Add a Rust table connecting those decisions to host work. A row holds actor generation, local effect ID, invocation identity, route/grant reference, expected next observation, dispatch status, credits and terminal disposition. JS holds the corresponding real reader, controller, timer or capability instance by opaque handle.

| Observation or event | Rust transition | Browser work |
|---|---|---|
| Admitted frame releases an intent | Resolve registered operation, open call if required, compute plan and remaining budget | Obtain required host inputs or instantiate a fresh capability |
| Host inputs available | Validate metadata and budget, perform Issue when applicable, authorize dispatch once | Clone outbound headers, inject host credentials after Issue, invoke captured fetch |
| Response head | Check header metadata, limits and stream-start rules | Read only the granted quantity or cancel reader |
| Bytes or EOF | Advance bounded decoding and neutral response evaluation, admit Deliver or Return | Deliver encoded actor input through the bound instance |
| Cancel, retire or dispose | Invalidate pending work first, perform required broker cancellation, close the row | Abort or release the resource, ignore late results |
| Persistent subscription or stream | Admit repeated deliveries while live, enforce sequence and quotas | Keep the handle until terminal release |

Distinguish the lifetime of an actor effect, a broker invocation and each underlying transport attempt. One capability may issue several mediated calls. Host operations and timers have their own admission requirements. Avoid a synthetic fetch lifecycle for unrelated work.

**Dispatch boundary.** Do all asynchronous preparation before the final dispatch decision. Recheck after every await. Avoid an await or a user callback between final authorization and the actual fetch. If host code can reenter, fence and revalidate before calling the captured transport. Track pre-dispatch failure, confirmed refusal and uncertain completion after a mutation separately. Preserve `unknown_completion`. Never infer remote cancellation from a local abort. Raw credential values remain in the host. Broker inputs for those values remain limited to the existing value-oblivious metadata.

**Observation routing.** Model the host-facing operation as queued, preparing, issued, in flight, streaming or terminal as applicable. Keep the existing broker call state authoritative for legal Open, Issue, Deliver, Return and Cancel steps. A synchronous browser command must report failure even if no promise is created. Track each mediated attempt independently. A cancellation of queued work removes it before opening a call. For a live attempt, mark the operation terminal before requesting host abort. A later completion cannot deliver another result. Separate a definitive terminal error from an uncertain external outcome.

A host work record must specify its bound operation, command kind, operands, available credits and requested next observation. Use a closed list covering actor delivery, timer start/clear, host service invocation, capability invocation/resume, request dispatch, response read/cancel, adapter activation/disposal and hydration confirmation. Keep explicit cleanup and continuation records. Generate exhaustive matches for both endpoints. Unknown work terminates the channel before executing any part of that batch.

**Implement in order.** Move timer allocation/cancellation first to test cleanup. Then move the direct route path in `runDirectBrokerFetch`, using the existing transport lowering and neutral evaluator. Replace repeated assembly of the static portions of `evaluateNeutralResponseViaBroker` with registered references. Add bounded incremental stream handling, including split UTF-8, total byte and chunk limits, EOF and cancellation. Finally route `runWasmCapability` and `runJsCapability` through those same transitions. Keep fresh WASM instances and existing synchronous import semantics. Model suspended work explicitly at existing asynchronous boundaries. Never turn a synchronous capability import into an implicit promise.

### Trusted capability failure after a neutral response

Keep the dispatch attempt and the provider invocation distinct. An HTTP
observation can settle an individual attempt as refused. On a trusted
neutral route the provider still owes a result for its selected receipt.
The staged driver sends the actual completion tag and variant or failure
code through `HOST_MATCH`. An exception without a code supplies no
matching result. The driver must never invent the expected failure code
on behalf of the provider.

| Observations for a mutation | Broker disposition on failure |
| --- | --- |
| No dispatch | Keep the reported local error |
| A sent attempt lacks a confirmed refusal | Unknown completion |
| All attempts refused, trusted neutral receipt still awaiting a result | Unknown completion |
| Trusted result disagrees with its neutral receipt | Unknown completion and no further send or response on that handle |
| All attempts refused and the trusted failure matches its receipt | Keep the approved failure |

The browser must report the real attempt, snapshot and exception. It
owns the deadline, the reader, the capability instance and the
data-only traversal. A provider catching a rejected mediated request
cannot erase the saved failure. Rust chooses whether to replace its
code with `unknown_completion` before the actor receives it. A late
observation on a consumed handle cannot change that result. Ordinary
queries retain their error codes.

### Staged credential checks

Use the existing Rust credential checker at two points. Before asking
the host for credentials, send the plan digest, declaration, canonical
header names and browser URL observations. Only an admitted request
can reach the host callback. Keep its inputs frozen. Reject accessor
properties without invoking them and reject symbols, hidden properties
and non-string values in the host. Preserve duplicate normalized names
in the ordered input to the second check. Send a printable-byte mask
of each value, never the raw value. The second Rust check covers
membership, duplicates, conflicting fixed headers, validity and budgets.

Only a successful Issue permits construction of the outbound headers.
Recheck liveness after asynchronous acquisition and before dispatch.
Skip the await on synchronous preparation refusal so that the caller's
finally block closes the deadline in the same turn. A successful
credential request increments brokerValidatedCredentials twice, once
per actual successful validation. The immediate profile repeats the
preflight and increments it three times. Keep JS responsible for URL
parsing, the host object boundary, byte measurements and the final
materialization. Authorization at the remote service is independent.

For a declared credential request, check base admission after declaration
validation and before calling the provider. Use the candidate form of
`broker_check_request_budget` with bit 7 of the transport byte set.
Pass the original route limit and the measured canonical URL, header,
field and body sizes. Reject missing or out-of-range limits. Require a
six-byte success receipt containing tag 1, the u32 base charge and
the unbounded flag. Keep these values private to this attempt through
the callback. Reject a failed or malformed receipt before acquisition.
The same Rust calculation must cover both HTTP and field encodings.
Apply the existing masked injection check before Issue. Construct the
outbound header object once from the checked names and values.

### Direct and confined results

For a single dispatch, use the shared browser driver in
[`one_shot.mjs`](../src/backends/wasm/dom_shell/assets/staged/one_shot.mjs).
Keep request lowering, Issue, send, Deliver and Return mandatory wherever
the corresponding transition occurs. After preparing host credentials,
check liveness, obtain Issue, materialize headers and dispatch once.
On rejection or exception, cancel the open broker call and report the
actual diagnostic. The host effect survives long enough for Rust to
classify that failure. A stale effect receives no delivery.

| Evidence before a mutation failure | Result |
| --- | --- |
| Request budget exceeded before send | Budget error and no network call |
| Plain HTTP refusal from the Rust status table | Keep the specific denial or capability error |
| Wire status marked `not_applied` | Keep a subsequent decoding error |
| Direct neutral typed negative, then invalid JSON or variant | Protocol error |
| Neutral header limit exceeded before evaluation | Unknown completion, even for HTTP 403 |
| Confined WASM failure with matching negative rule | Keep the approved failure |
| Confined WASM failure contradicting the rule | Unknown completion |

#### Wire v2 status and body observations

For direct PATCH mutations, Bind registers a response table per route
slot. The table starts with kind 3 and a u32 count. Every row has a u32
status and two boolean bytes for applied and JSON. The broker rejects
duplicates, unknown statuses, inconsistent effects, missing positive
rows, non-mutations and trailing data. The closed set has 100 successes
and ten possible refusals. The normal compiler limit is 64 responses.
An explicit higher compiler limit can still use the entire status set.
Injected capability drivers do not use this direct response table.

| Observation for attempt 1 | Rust decision | Browser responsibility |
| --- | --- | --- |
| HOST_EVALUATE with u32 HTTP status | Select a registered row once. Clear uncertainty only for a declared refusal. Return a match byte | Stop on a miss before opening a reader |
| BUFFER_PACKET after a match | Enforce the packet and cumulative limits against that attempt | Keep the original bytes and report packet sizes |
| HOST_MATCH with a trimmed-empty flag and a zero-length payload | Consume the receipt once. Return zero for unexpected content, otherwise the one-based row and a JSON flag | After EOF and strict UTF-8 decoding, report whether trim leaves no text. Deliver original JSON or the null payload to the selected variant |

A match at headers cannot authorize a value by itself. The actor still
checks the admitted union payload. An invalid UTF-8 sequence skips
HOST_MATCH and goes to the ordinary terminal failure path. The Wire
table and neutral rules share the channel and keep separate decoders.
The [paired fixture](../crates/wodget-ssr/tests/pre_stage6_browser/wire_receipts.mjs)
checks the exact 64-bit value, refusals, empty bodies, unlisted statuses
and invalid UTF-8 on both profiles.

#### Reader observations

The shared reader owns browser backpressure, cancellation, header
measurement and the optional raw bytes needed for a digest. The direct
actor stream sends native packets to the broker's incremental NDJSON
decoder. A confined actor stream passes bytes to the capability's
synchronous chunk export. Rust only needs the observed lengths and
results to account for that stream.

| HOST_BODY phase | Payload | Accepted outcome |
| --- | --- | --- |
| 0 / 1 | Direct bytes / empty EOF | Counted complete nonblank lines |
| 2 CAP_PACKET | One little-endian u32 native length | Charge staging and aggregate bytes, charge the first slice even for an empty packet and return its length |
| 3 CAP_NEXT | Empty | Charge and return the next slice of the current packet |
| 4 CAP_EOF | Empty | Close browser input with no remaining slice |
| 5 CAP_ITEM | Empty | Charge an item and issue one credit for HOST_VALUE |
| 6 CAP_END | Empty | Close the decoder with no remaining slice |
| 7 BUFFER_PACKET | Three little-endian u32 words for dispatch serial, remaining body allowance after headers and native length | Return the cumulative accepted byte count for that attempt |

Every reply starts with a stop code and u32 count or length. For live
streams this value is zero for successful phases 4–6. A dispatch and any required stream-start match
precede the reader. A capability can emit multiple items while consuming
one slice or while flushing at EOF. Require consumption of each item
credit before processing another observation. The two ends may arrive
in either order. Further nonempty packets after decoder completion
fail. Stop code 7 reports unread bytes on a later packet or when the
decoder ends with unconsumed slices. Preserve the specific browser
diagnostic. Require both ends and no outstanding delivery before HOST_COMPLETE.
Charging the next slice only when requested preserves already delivered
items on a subsequent limit failure.

For a buffered response, identify the live handle and serial issued
by HOST_SEND. Only the length crosses the boundary. The first packet
fixes the body allowance measured after headers. Use u32::MAX for no
smaller header-derived bound. Require the same allowance thereafter.
Check the cumulative byte count against both this allowance and the
registered route limit. Check native staging, then charge one chunk
for an empty native read or the ceiling of length divided by slice
size for a nonempty packet. An absent slice limit counts the whole
packet once. The arrayBuffer fallback with no data has no physical
packet. Checked byte or chunk overflow fails the corresponding limit.

Independent trusted attempts can interleave. Reject a switch between
live and buffered reads, unknown serials and malformed lengths. A
budget failure returns stop 1, 2 or 3 and count zero. Drop that reader
and prevent further sends and successful delivery on the handle.
Preserve outstanding mutation uncertainty. A direct wire NotApplied
receipt can precede body decoding. Its sole reader survives the
refusal until terminal cleanup. A second refusal has no effect.
The shell retains admitted bytes and cancels unread input on failure.
#### Single-result operations over chunk transport

Only the confined driver can enter this path. The browser observes the
capability exports, joins the admitted packets after EOF and reports
`CAP_PACKET` once with the joined byte length. Rust checks that length
against the sole live dispatch (serial 1). A dispatch with no physical
reads can report only zero. The operation kind distinguishes this
phase from a live stream. The broker withholds successful delivery
until decoder completion.

| Observation | Broker transition |
| --- | --- |
| `CAP_PACKET` | Move from fresh or buffered to decoding. Return the first permitted slice length, zero for empty input. |
| `CAP_NEXT` | Require remaining bytes. Return the next length under the registered slice limit. Physical reads have already paid the chunk and staging charges. |
| `CAP_ITEM` | Charge the item limit and return the one-based ordinal. Never issue a live delivery credit. |
| `CAP_END` | Require no unread slices and exactly one item. Unblock delivery only on success. An applicable neutral receipt is still required. |

Stop 4 reports an item limit violation, 7 unread slices and 8 wrong
cardinality with the observed item count. Each ends decoding and
prevents successful delivery even if the browser later reports success.
Failure after an unresolved mutation keeps its existing uncertainty.
A repeated start, additional physical reads during decoding and
`CAP_EOF` in this mode are protocol errors. The browser still supplies
truthful export and EOF observations, feeds the indicated slices,
reports synchronous decoder outcomes, validates UTF-8 and retains the
first item. Rust cannot observe an omitted callback.

## 7. Relays and recovery

Move `dispatchEffects`, transaction bucketing, the ordering logic of `drainRelayQueue` and cancellation of deferred non-relays together. The existing broker batch route handles admission. Use the Rust in-process route method inside the broker to avoid serializing an intermediate routing result to JS and reading it back.

1. After acknowledgement, atomically admit a complete writer transaction using existing grouping semantics, including the special ungrouped case. Preserve invalidation ordering and pass accounting. On denial publish none of that transaction.
2. Update authorized snapshot metadata, group writes by recipient, skip self and retired actors, preserve write order and the current deterministic recipient order. Keep live and replay effective sequences explicit, including the offset currently held on the slot. Define overflow handling before changing the current arithmetic.
3. Give the bridge a bound recipient and an encoded `actor_deliver_store_update_batch` or invalidation. Process its response through the same frame protocol. Use a bounded iterative drain with explicit continuation state, preserving nested queue order. A failed recipient is isolated under the existing rules. Earlier committed recipients remain committed.
4. Debit pass, queue and byte limits even for cascades. Flush still-live deferred work only at the existing boundary. Release canceled entries without dispatch.

Keep approved payloads opaque to the scheduler. Reference bounded, immutable transient buffers and use explicit lifetimes. For recovery, retain only the existing approved snapshot set, with byte limits, in a scoped store. The broker controls eligibility, sequence and references. Avoid a second durable copy of every actor’s values. Batch admission and one recipient’s local commit are distinct guarantees. There is no simultaneous cross-VM commit.

## 8. Hydration requires a separate preparation mode

There is a dependency cycle today. The browser needs bind positions to walk SSR nodes, while the broker needs adopted nodes to validate binds. Ordinary CSR preparation alone cannot replace the hydrate pre-scan.

1. **Inspect.** In Rust, parse a bounded hydration frame into typed, uncommitted bind expectations. Return only slot and traversal requests anchored in the registered surface table. An inspection grants no mutation permission. Keep the frame under a ticket. A read-only prepass here is reasonable if retaining typed records is too costly.
2. **Observe.** The browser walks real child nodes and returns kinds, tag and attribute observations, ordered positions, opaque boundaries and temporary handle references. Keep the existing synthetic adopt ID namespace. Never walk into opaque internals. Recheck object identity at binding.
3. **Adopt and bind.** Stage adoption and frame validation together, or isolate provisional ownership per actor until complete. Preserve independent validation of early streamed swap fragments, comment markers and rollback records. Keep replay preparation frames distinct from live frames. Run replay entry admission and matching in Rust, including actor, operation, effect identity or permitted fallback matching, body and grouped store updates. Suppress replay-generated outbound work as today.
4. **Confirm.** Reuse `HydrationGate`. In strict mode every actor must bind before the immutable receipt is passed to the synchronous host callback. Require literal `true`. Continue journaling edits and focus while capabilities preload. Recheck queue bounds, mount epoch and disposal before final broker confirmation. On rejection, exceptions or failed preload, discard held work and run the existing cleanup. No strict-mode fallback.
5. **Release.** After the broker is live, preserve the current sequence of pending listeners, deferred host views, image notifications, DOM activations, effect batches, then queued events or journaled edits and focus according to mode. The early edit journal is a capture mechanism and must remain separate from app listener activation.

Use mount-scoped operation keys for gate observations and actor-scoped keys for replay delivery. Define a reserved mount scope distinct from every actor and the shared-VM sentinel. Record the replay cursor, remaining allowance, store sequence offset and pending intent table before each asynchronous suspension. Resume only when the same gate, mount and actor generations remain current. Authorized isolated recovery uses an explicit replacement observation carrying the new host slot. Revalidate the admitted program and surface assignment, release the old binding and issue a new generation before accepting turns. Ordinary retirement cannot rebind a slot.

For non-strict mode, preserve documented recoverable structural mismatches, including the narrow broker code `ERR_DOM_HYDRATION_MISMATCH`, and the separate stale-context policy. Ownership and admission errors remain fatal. Reset actor DOM, prior generation handles, replay cursor and sequence state together before an authorized fallback. Restore approved snapshots and preserve edits. Treat whole-mount fallback and a single actor’s replacement as different operations.

### 8.1 Staged replay observations

The experimental WHST v1 pair uses a single active replay cursor bound
to the current actor. A nonempty plan records ordered widths. A zero
denotes an effect, a positive value the number of store updates in
one actor call. Every observation checks the owner and turn. Require
an admitted step before its response frame. Advance only after accepting
that frame. Reject premature inspection and repeat admission.

- `PLAN_REPLAY` carries two counted lists, initial store updates and
  ordered entries. Together they contain at most 1,024 observations per
  actor. Tag 0 means an effect and is valid only in the second list.
  Tag 1 means a store update followed by a little-endian u32 batch ID
  and, for strict mounts, a u32 transaction ID. Zero means absent.
  The browser checks optional JSON numbers before conversion. A batch
  ends at an effect, unnumbered update, different ID or end of list.
  In strict mode a numbered batch can open only once across both lists.
  Every member must report the same transaction ID including absence.
  On a semantic rejection the broker returns `REJECT`, a boolean for
  transaction disagreement (false for a split batch), and the batch ID.
  No rejected plan is installed.
- Strict mounts submit all plans in slot order before loading programs.
  The broker requires one plan per bound slot before accepting an initial
  prepare frame. It takes each plan once in slot order and activates
  its cursor after the patchless initial frame. A mount can hold at
  most 4,096 × 1,024 u32 widths, bounded separately from held effects.
  Non-strict mounts submit one plan after each actor's initial frame.
  They group adjacent numbered updates within a list and retain the
  existing recovery behavior. Both modes require a completed plan before
  inspection. The browser must execute the reported calls faithfully.
- `MATCH_REPLAY` carries the requested local ID (zero permits ordered
  matching), operation, body, outcome name, variant or error code and
  payload or message. The broker selects the pending intent and resolves
  the host class or query grant from registration. It checks the payload
  with the same hydration gate as the immediate protocol. On success the
  response contains a delivery kind followed by the exact actor input.
  A successful history response preserves a subscription.
- `MATCH_STORES` carries the single update or counted batch in actor
  layout. Rust checks the scheduled width, resolves names from the relay
  registry and admits every row before publishing any duplicate keys.
  The browser sends the same bytes to the actor only on success.
- Only immediate brokers export `broker_replay_input_ptr` and
  `broker_admit_replay_entry`. The staged loader derives its required
  functions from the Rust packaging tables. Native calls to the old
  admission function still reject an active staged session.
  Earlier experimental pairs are incompatible. Keep both artifacts
  pinned together. JavaScript still identifies the relevant DOM scripts,
  parses JSON, checks strict envelope structure, supplies the observations
  and calls the actor and confirmation callback. Those remain explicit
  C1 trust assumptions.

## 9. Make the result legible in source

The [shell source guide](../src/backends/wasm/dom_shell/ASSETS.md)
maps compile-time fragments, templates, generated protocol fields and
cached modules to their Rust selectors. Count browser code after assembly.

The immediate interpreter still assembles individual branches inside
attribute application. The staged path uses complete validation,
actor retirement and DOM apply functions. Keep the browser operations
and their failure paths visible together in the source asset. Parse
each validator and retirement file independently as well as the full
assembled module.

| Proposed Rust emitter module | Complete browser functions it emits |
|---|---|
| loader | Resolve resources, check identities and versions, bind instance slots |
| bridge | Copy bounded buffers, invoke exports, drain commands and report outcomes |
| dom | Resolve handles, perform native mutations and release resources |
| events | Capture native input, apply synchronous flags, manage composition and listeners |
| io | Execute fetch, reader, timer, storage and browser service requests |
| hydration | Walk DOM, capture edits, call confirmation and restore focus |
| adapters | Load the declared pinned module, mount, synchronize and dispose |
| lifecycle | Assemble explicit contexts, expose the existing app handle and detach stats |

Emit whole named functions with narrow parameters. Select optional implementations at assembly time. Use the same single ES module for the fixed kernel and keep independently loaded rich adapters. Allow separate resource registries rather than one object exposing every authority to every function. Preserve the legacy opt-out and no-actor cases independently. Check for shared fragments used by `legacy.rs` before deletion.

Preserve the 6B browser SRI loader, the declared adapter pins and the verified offline host path through the migration. Verify exact executed module identity, declared feature selection, host-provided bytes, failure reporting, retries and disposal while a module loads. Exercise the compiler bundle, CLI serve, SSR streaming, site preview, browser compiler and showcase. Pin updates must cover every serving path, the feature-mask cache and confinement expectations.

## 10. Delivery sequence and stop conditions

Each increment should remove a decision from the default JS path when promoted. Use a development-only candidate profile until a coherent path is ready. A running mount never switches protocols. For comparison, replay identical synthetic observations through separate reference and candidate states. Only one side executes browser effects.

| Change | Deliverable | Promotion criterion |
|---|---|---|
| 6C.0. Pin the baseline | Pin the integrated 6B revision, compiler, broker, adapters and actor binaries. Capture emitted variants and observable traces | Cache and fresh emission agree. The measured browser and broker belong to the same bundle. |
| 6C.1. Stage one frame | Factor prepare/commit in `dom_broker.rs`, retain the old wrapper, implement new ticket handling in `broker.rs` and exports in `lib.rs` | Preparing has no published state change. Rejection, stale finish and duplicate finish have explicit outcomes. |
| 6C.2. Close one CSR loop | Generate the host codec, implement a bounded DOM executor for a synthetic isolated application with root, element, listener, text, insert/remove and timer intent | Demonstrate one success and a failure at each write. One acknowledgement per batch, zero per-node calls and no leaked work. Unsupported cases stay off the candidate profile. |
| 6C.3. Cover isolated CSR | Finish all applicable patch forms, event timing and live checks. Split bootstrap and register static configuration once | Remove raw frame parsing and duplicate logical topology on this path. Measure copy volume, minimum shell and cold startup before committing to the ABI. |
| 6C.4. Move ordering and effects | Port cancellation and timers, relay scheduler, direct transport, streams, WASM and JS capability paths in successive reviews | Compare ordered actor inputs, dispatches, completions and cleanup. One owner per transition. |
| 6C.5. Cover SSR | Add inspection, adoption, replay, strict release and non-strict recovery | No activation while held. Preserve focus, edits, ordering, approved recovery and fatal error distinctions. |
| 6C.6. Promote and delete | Select the candidate for complete supported masks, remove superseded isolated paths, refresh caches, inventory and documentation | Behavior, size, latency, memory and compatibility evidence reviewed together. No old interpreter hidden in a helper module. |

**First decision point.** After 6C.2 compare the extra encoding, copy and finish call with the existing validation plus JS decode. Include tiny clicks, long text, repeated list reordering and a large subtree removal. If a second payload copy dominates, try bounded descriptors over stable bytes. If calls dominate, return the next eligible command batch from finish. If the representation still misses the latency budget, revise it before expanding to effects and SSR. Avoid crossing the JS/WASM boundary once per patch.

### Required migration reviews

- **6C.0** — Inventory every isolated call to `applyFrame`, `applyFrameForActor`, `decodeHydrateEffects`, the broker step functions and actor delivery exports. Map each to a reference scenario, mask, expected trace and replacement owner. Identify legacy reuse before editing shared source. Capture the old behavior for logged DOM skips and synchronous reentrancy.
- **6C.1** — Land native Rust preparation, finish, rejection and cleanup fixtures before the browser driver. Keep the immediate wrapper equivalent on the same valid and invalid inputs, including failure indices and adopted-mode selection. Validate all effects, all seven counters and the end of the frame before exposing a batch.
- **6C.2** — Use a separate candidate build limited to an explicit fixture set. Measure actor-to-host, host-to-broker and broker-to-host bytes, call counts, allocation peaks and click-to-paint time. Require a review decision to proceed, revise the batch format or defer migration. Reject unsupported candidate masks before mount.
- **6C.3** — Cover empty frames, multiple roots per actor, detached construction, headless actors, listener replacement and deletion, revisions and render counters. Move startup validation and live DOM operations into named functions. Verify stats snapshots and commit hooks retain their public shape and run once per published frame.
- **6C.4a** — Migrate effect identity, timer cancellation and persistent subscriptions. Replace `allocShellEffectId`, reverse lookup and terminal mapping logic with Rust rows and browser resource handles.
- **6C.4b** — Move relay scheduling and deferred cancellation together. Remove JS transaction buckets, recipient sorting, sequence offsets and snapshot eligibility decisions. Keep existing batch admission semantics.
- **6C.4c** — Move direct fetch preparation, bounded streaming and response handling. Require trace parity for queries, mutations, refusal, cancellation and ambiguous outcomes before migrating both capability drivers. Preserve all mandatory broker admissions.
- **6C.5** — Migrate hydration preparation, read-only inspection, staged adoption, replay matching, confirmation, activation and recovery. Remove the JS hydration WFRM scans. Cover early streaming swaps as well as the final document.
- **6C.6** — Regenerate precomputed variants through the existing Rust workflow. Compare fresh and cached minification for every cached mask, verify cold compilation of uncached combinations, update pins and remove the candidate selector and obsolete isolated code. Retain previous artifacts as reference fixtures outside the shipped runtime.

**Rollout and rollback.** Until promotion, keep the previous isolated implementation as the default. Run comparisons using independent mounts or offline synthetic traces. Never dispatch a provider operation twice for comparison. After promotion roll back by selecting the previous complete, pinned bundle for a fresh mount. Never mix a new shell and an old broker or resume a partially applied turn across versions. Keep legacy compatibility tests separate from isolated parity.

Explicitly review the proposed acknowledgement, fault escalation and activation ordering as contract changes. Update `docs/contracts.md` and `docs/systems.json` in the implementing changes, including ABI versions, ownership, bounds, failures and remaining host premises. Coordinate the freeze with `docs/wir-wasm-verification-plan.md`. Existing Pre-Stage 6B covers adapters, transport and legacy separation. This proposal extends that scope. Freeze the tested host interface before dependent work relies on it. Keep unrelated WIR, flow lowering and actor slicing changes independent.

## 11. Evidence and completion criteria

**Thin.** Report handwritten JS, generated glue, minified and compressed shell per mask, broker and actor bytes, adapters actually loaded, and total cold and warm transfer. Report the shared and isolated profiles separately. Report CSR minified size without a threshold. The 4,000-line and 40,000-byte targets are retired. Report line counts for audit planning. Track 15 KB compressed CSR and 65 KB SSR as provisional goals. Review each retained browser decision under §3.2. The full application transfer and timing gates remain in force. Count all JS loaded or required to start each minimal mask. Count unique nonblank handwritten JS lines in the union of the two isolated minimal variants, including loader, journal and shared fragments once. List feature-only emitters and generator output separately. Include every lazy adapter actually used in workload totals. Publish an attribution report for the fixed loader, DOM, events and bridge after 6C.3. No size saving counts twice.

**Legible.** A reviewer should be able to trace a click, cancellation, store batch and strict hydration release by following one typed transition and one named host executor at each step. Check zero handwritten WFRM readers in isolated JS, zero duplicate logical parent/child indexes, zero partial-function assembly, and one authoritative release path per resource. Flag functions above 150 lines for review. Count generated code and audit the generator. Reducing line counts by hiding state in generic dispatch helpers does little for reviewability.

**Verifiable at C1.** Use deterministic state-transition tests in native Rust, byte fixtures and trace comparisons, then the Rust-driven real-browser suite for actual browser behavior. Record synthetic trace rows with actor and generation, turn, operation, outcome, ordering, byte counts and live handle counts. Exclude credentials and user payloads. Keep independent expected traces for intentional behavior changes.

| Scenario | Required evidence |
|---|---|
| Truncated frame, late invalid operation, extra bytes, exhausted projection limit | No browser command issued or ownership delta committed |
| Dispose during application, duplicate acknowledgement, stale generation, handle reuse | No subsequent publication and no effect on the new binding |
| Nested focus, click cancellation, IME, invalid input, select updates, clipboard | Synchronous observable behavior in a real browser |
| Store transaction, recursive delivery, cancellation during drain, reader failure | Exact ordered per-recipient batches, bounded drain, no extra dispatch |
| Completion after abort, split stream, rejected Issue, uncertain mutation | Correct classification, no replay, no terminal mappings |
| Strict confirmation rejected, preload fails, edit during preload, non-strict mismatch | No premature activation, correct recovery scope and edit restoration |
| Adapter unavailable or replaced, stale load after disposal | Correct module identity, visible error and no mount on a released handle |

Prefer behavior assertions over brittle searches for local variable names. Retain targeted checks for forbidden dependencies, source pins, generated artifacts and unsupported combinations. For implementation reviews, run focused Rust tests in the broker, emitter, packaging and SSR crates. Exercise the full host-adapter parity suite (see the [adapter inventory](pre-stage-6c-benchmarks.md#adapter-inventory) for the historical count), the explicit Chromium CDP harness including `crates/wodget-ssr/tests/pre_stage6_browser.rs`, and CLI serving coverage including `tests/wasm_serve.rs`. Add Rust-driven cases alongside those suites for the matrix above. Run the repository formatting, strict Clippy and registry checks from `AGENTS.md`. Record commands, tool versions, revision and outcomes. Keep all fixtures synthetic and local.

Use the repository’s proposed performance gates after calibrating noise. Compare the pinned integrated baseline, previous accepted stage and the [roadmap references](wir-wasm-verification-plan.md#performance-gates-across-all-stages) where semantics match. Track compressed cold bytes (+5%), mount/hydration p95 (+10%), interaction p95 (+5%) and p99 (+10%), peak memory (+10%), compiler median (+5%) and p95 (+10%), zero extra unintended dispatches and zero retained terminal mappings. Measure broker calls, command bytes, copied bytes, queue depth and memory pages separately. Pair runs on the same machine with at least 30 pairs for medians, 100 samples for p95 and 1,000 events for p99. Include the documented application workloads, 1/8/32/64 actors, dense relays, large lists and 100,000 sustained updates.

### Promotion record

Publish a 6C report in `docs/pre-stage-6c-benchmarks.md` with a row per increment. Record the candidate and baseline revisions, profiles, artifact hashes, supported operations, negative cases, trace differences, accepted behavior changes, performance deltas, remaining limits and outstanding failures. Include native, emitted artifact and real-browser evidence separately. Link the report from the roadmap when it exists.

Block promotion on an unsupported required mask, duplicate transition owner, handwritten isolated WFRM decoder, partial-function assembly, unexplained trace difference, premature activation, extra dispatch, retained terminal mapping, unbounded queue, stale pin, or missing compatibility evidence. Investigate repeatable performance breaches before promoting. For a missed provisional size goal, publish the fixed browser cost and a reviewed revised target or continue reducing it. Do not count shifting bytes to another required script as a reduction.

Hand the effects and transport transitions to Stage 7B, the command projection and ownership rules to 7C, replay and recovery to 7D, and the resource accounting inventory to 7E. Stage 8 can use the version matrix, pinned bundles and trace fixtures. Keep the executable Rust path identical between native behavior checks and WASM apart from the IO boundary.

**Claim boundary.** This design makes deterministic decisions directly exercisable and narrows what reviewers must inspect in the browser. All new code remains C1. Browser execution, instance binding, faithful delivery, host behavior and the existing W-A1 through W-A5 and applicable F-A1 through F-A6 premises remain explicit. Any future formal work needs separate scope and registration. No new proof status, whole-browser guarantee or production acceptance follows.
