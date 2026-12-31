# T1 · File transfer architecture

**T1.1a decision.** Freeze one opaque file type and reusable capability,
flow and lifetime rules. Keep upload authorization private to the broker.
Applications choose domain records and workflows. Provider plans declare
how each operation is implemented. The [reference application](document-reference-application.md)
must demonstrate embedded split-screen review before R2. Its workflow and
service schema remain independently versioned.

## What a user action means

The [minimal example](t1-upload.wodget.txt) declares a picker and an
upload mutation. Selection alone cannot read or transmit the body. A
second explicit action requests an upload. Two implementations illustrate
the same author contract.

| Binding | Approved sequence | Success evidence |
| --- | --- | --- |
| Direct HTTP | One bounded request to the application endpoint with approved metadata and the original File | Valid portable reply from that endpoint |
| Delegated | Metadata to an issuer, original File to approved storage, completion to an application service | Valid portable final reply, with the descriptor confined to the broker |

Apps can declare separate business operations if needed. Multiple requests
behind one operation stay distinct in compiler, operator and flow reports.

### Findings on the pre-T1 tree at cec550c

| Existing path | Consequence for T1 |
| --- | --- |
| [Parser](../src/language/parser.rs) `type_at` parses unknown names and applications as author types. [Generics](../src/language/generics.rs) checks schemas with portable ports during intermediate validation. | Reserve a previously invalid type form. Carry local kinds through elaboration. Separate structural validation from final adapter authorization so a legitimate local output can reach the latter. |
| [Schema validation](../src/language/schemas.rs) treats `ActorLocal` as an input exception. Outputs other than editor events pass through `wire_root`. [Host adapters](../src/backends/web/host_adapters.rs) and [activation admission](../src/backends/web/activation.rs) have closed schemas. | A new string in the adapter table cannot admit a picker. Require exact local input **and** output paths, and retain the DOM-reference and editor exceptions independently. |
| [Activation syntax](../src/language/activation.rs) already checks the button, native profile, ownership, mutation and handler. Web activation assumes clipboard/print service results, including its busy path. [WASM activation](../crates/actor-wasm-runtime/src/vm.rs) `start_activation_effect` builds a JSON fetch intent. | Reuse source directives, with a distinct typed picker result and busy/cancellation path. Never pass local identities through an activation JSON payload. |
| [Web outcomes](../src/runtime/outcomes.rs) mint `local-…` on uncertainty. [Actor VM](../crates/actor-wasm-runtime/src/vm.rs) `classify_error_outcome` constructs `effect-…`. | A binding needing durable correlation must allocate its request ID before the first write. Reuse the existing [RequestReceipt](../src/language/builtins.rs) record shape for the public ID. |
| [Staged host](../crates/fetch-broker-wasm/src/host_session.rs) `prepare` and `finish` publish effect deltas after a matching successful acknowledgement. Hydration can hold commands. [Web execution](../src/runtime/execution.rs) starts an action before its final view flush. | Introduce an explicit commit point for each transfer await. A picker must never enter a deferred hydration queue. An async action's final completion is too late to release the effect it awaits. |
| [Value model](../crates/actor-wasm-runtime/src/value.rs) and [WIR](../crates/actor-wasm-runtime/src/ir_bin.rs) have ordinary values, JSON bodies and generic reply entry points. [Reference registry](../src/runtime/reference_registry.rs) manages mounted DOM identities. | Reuse generation and owner checks. A file has its own lifetime and private reply channel. Do not reuse a text DOM ID, asset URL, editor value, generic JSON field or byte list. |


## Language decision

```text
local-type := "local" ":" ":" "file"
```

Recognize adjacent colons in type position. Preserve ordinary application
names, including `local<T:Value>`, `file` and `upload_grant`, and qualified
expressions. Reject other local kinds at their names. No type arguments,
constructors, literals, public fields or implicit conversions. T1.1a
checks [the unmodified sample](t1-upload.wodget.txt) with a non-emitting
test fixture. No shipping profile can emit it.

Use the existing native activation syntax for selection. A synchronous
handler takes the whole outcome with no extra captures, await, invocation,
enqueue or output. Stage invalidations until commit. Reject automatic
effects reachable from any outcome, including transitive watches. Only a
new explicit action may initiate upload. See the [transition contract](t1-transfer-lifecycle.md).

### Locality as a property of types and places

Use `Type::Local(LocalKind::File)` in the [AST](../src/language/ast.rs).
Propagate a contains-file flag across
record fields, option and list elements. Memoize by resolved type identity,
charge existing type work limits, and retain a bounded diagnostic witness.
Resolve forward names, imported aliases and actual type arguments before
the final check. Handle the outcome wrapper only at its designated binding.
Fail closed on a cycle, unresolved type, unknown wrapper or exhausted budget.

| Use | V1 ruling |
| --- | --- |
| Actor state | Actor-private, volatile fields only. A local-bearing path starts at an empty list or absent option. For records, every such path must be empty. No local literal or persisted restore. |
| Temporary use | Allow same-actor action locals, suspended frames, record construction and copies, list and option construction, extraction and exhaustive matching. No mutable alias to the registry. |
| Functions and collections | Permit concrete local-aware pure helpers and audited built-ins such as `find`, `filter`, `length` and `map` over local lists. Propagate element locality and choice dependencies. Do not let a local-bearing type satisfy today's `Value`, `Wire`, `Key` or `Ordered` constraints. No new generic constraint in v1. Review a later opt-in separately. |
| Presentation | `item.name`, `item.size`, `item.media_type` and computed cardinality can flow to admitted ordinary sinks. A render may compute a projection but the emitted slot, key, event capture or DOM value must be portable. Use a projected list of public rows for iteration. Use an actor action to look up a current selection. |
| Local ports | Only the exact adapter input/output locations below. Activation result and settled arm bindings are special compiler-owned paths. No general capability output containing local data. |
| Prohibited | Shared data, component state/props/events, user unions carrying handles, output queues, actor messages, ordinary provider calls, resource keys, forms, patches, snapshots, tests that compare handles, ordering by a handle, text/JSON/URL conversion, logging, public debug values, SSR or hydration payloads. Reject transitively. |

A field projection can shed *locality*, never its data dependency.
`SelectedFile` is an author record. A copied row may have a changed display
name or size. The upload adapter reads facts from the registry identified by
its file field. It ignores user-authored copies of metadata. No operation may
reconstruct a file from matching metadata. A derived value retaining a handle
is legal only inside the owning actor's local evaluation. Check the destination
again after inlining, substitution, pattern lowering and event capture creation.

**Example diagnostics** should show operation, path and source span without
a live value. `TRANSFER_LOCAL_ESCAPE` at `payload.rows[].file` suggests projecting
metadata. `TRANSFER_PORT` at `request.file` names the admitted local path.
`TRANSFER_ACTIVATION` suggests an actor-owned native button.
`TRANSFER_PROFILE` names the missing target feature. CLI, LSP and MCP should
use the same diagnostic objects. Completion may show types and granted
operations, never file names, identity values or descriptor material.


## Operation contracts and policy

[T1.2 design review](t1-transfer-review.md) checks resolved signatures and
exact allowed file paths before any runtime exists. For shipping integration,
use actor grants, independent [provider admission](../src/boundary/admission.rs)
and [installed plans](../src/providers/neutral/plans.rs). Never infer approval
from an operation name or a compatible record alone.

| Port | Local input | Local result | Additional authority |
| --- | --- | --- | --- |
| Select | None | One declared file path per picked row | Trusted activation, approved metadata projections and multiplicity |
| Upload | One exact required file path | None | Compatible picker, purpose and all declared network steps |
| Release | One owned file | None | Explicit optional disposal, no network |
| Read | One owned file | None | Independent bounded UTF-8 disclosure |
| Export | None | None | Independent bounded text save and fresh activation |
| Ordinary capability | None | None | Existing portable contract |

1. Resolve signatures after specialization. Check exact field sets, reject
   extra local leaves, mismatched owners, hidden wrappers or unrecognized
   effects. Preserve separate DOM and editor exceptions. Accept only the
   compiler-provided activation and settled result paths.
2. Require a versioned binding with one finite acyclic plan. Each step
   declares its predecessor, route or exact origin and path constraints,
   method, header and credential policy, explicit metadata fields, body
   source, permitted status set, reply projection, timeout, count and byte
   limits. Model branch conditions and all errors. No implicit requests.
3. Expand the plan to per-step requirements and flow sinks. Intersect
   capabilities, supplier configuration and independent operator approval.
   Validate the complete installed plan digest before activation, then
   recheck the specific step at dispatch. Derive a least-privilege CSP.
   A dynamic signed descriptor can narrow a reviewed route only.
4. Emit a sanitized report of the effective permissions for each step.
   Reject missing or unmodeled edges, extra destinations, implicit
   credentials, duplicate bindings, mismatched schema versions and unknown
   fields. Enforce server authorization for each remote operation.
5. Test a direct service without staging or confirmation, the
   [delegated example](t1-delegated-put.example.json), and an
   [offline deployment](t1-local.example.json). Remove each approval in
   turn. Require zero IO when the plan cannot be admitted.

### Accounting contract

For v1 the numeric values in the delegated example are proposed ceilings for the
reference profile. A deployment can lower them. Aggregate across **all**
families per actor, then independently across actors per mount. Reject two
families for an actor with inconsistent actor-wide limits. Reserve in both
ledgers atomically or neither. Keep server-wide quota checks separate.

| Account | Charge | Release or exhaustion |
| --- | --- | --- |
| Picker | One live token per mount before native selection. | Cancel, timeout, explicit dismissal, result or teardown. Late events cannot attach to a new picker. |
| Retained files and bytes | Whole candidate plus prior selection, including provisional entries and files pinned by in-flight work. Count unique identities once, never aliases. | Last physical hold gone. A revoked identity cannot start work while cancellation still owns a File. |
| Private control steps and reservations | Reserve a control slot before each remote call and a reservation slot before a delegated prepare. Bound orphaned and uncertain entries too. | Control completion or deadline. Release local capacity on settlement or retirement. Server quotas are independent. |
| Grant slots | Reserve space before a delegated prepare, including provisional grants. Bind one attempt per grant. | Consumption, expiry, refusal, release or teardown. Both creation and use check owner and time. |
| Body concurrency | Acquire before accepting a send reservation. | Release once on definite refusal, completion or bounded teardown. Late callbacks cannot decrement twice. |
| Dispatch count and bytes | At command release charge one dispatch and the entire file length. Include zero-byte attempts in the count if allowed. | Never refund on cancel, timeout, rejection at storage or unknown completion. Reset only with a new mount. |

Use checked integers internally and admit browser sizes only if exact,
nonnegative and within all limits. Bound candidate count before iterating.
A1 rejects empty PDFs. Limit names to 255 UTF-8 bytes after sanitization,
media type to 127 ASCII bytes, public IDs and cursors to 128 ASCII bytes,
URLs to 8 KiB, headers to 16 and 8 KiB total, each control reply to 32 KiB
and a status page to 32 entries. Apply the smaller existing type, response,
frame and work bounds. Count after UTF-8 encoding. Fail the entire candidate on
excess. Bound both the private descriptor table and retained host objects.
Use a single timer schedule over bounded entries. No unbounded tombstone log.

**Worked budget example.** With 10 MiB per file and 20 MiB held, replacing one
10 MiB file with another fits at exactly 20 MiB. Retaining a third one-byte
file makes that replacement fail without losing the old selection. Four
10 MiB commands exhaust 40 MiB even if every response is lost. Two actors
each holding two 10 MiB files exhaust the 40 MiB mount ceiling. Three
concurrent sends exhaust the mount limit even if a fourth fits its actor.

## Execution architecture

The [transfer-core crate](../crates/transfer-core/src/lib.rs) implements
the T1.3 decisions. See the [broker interface](t1-transfer-lifecycle.md#rust-decision-interface).
One transition consumes an admitted plan, current state and a typed fact,
and returns a candidate delta, an optional bounded public result and at
most one private command. The caller supplies clock and IO facts. The core
does not open dialogs, read files, fetch, acquire credentials or log payloads.
Use explicit bounded tables and generation counters. Reuse the host session's
owner and ticket concepts. Do not import DOM nodes, an async executor or
a provider SDK into the decision core.

| Owner | Keeps | Must never receive |
| --- | --- | --- |
| Author code | Local identities, permitted display metadata, public IDs, phases and ordinary domain outcomes | File objects, private descriptors, storage keys, transport credentials |
| Actor runtime | Typed local values, owner-local reference table, pre-commit action continuation | File body, signed query, private headers |
| Trusted Rust core | Admitted ports and destinations, owner epochs, attempt states, bounded metadata, quotas, private dispatch plan | File body, account credentials |
| Browser adapter | Mount-private File table, pending picker, abort controllers, one ephemeral dispatch instruction | Permission to invent a route or broaden the grant |
| Application service | Principal and tenant authorization, domain decisions and typed results | Private broker identities |
| Object service | Staging revision and storage-side request evidence | Application session credentials |

### Representations and ownership

- Mint a local file identity only on admitted picker delivery.
  Bind it to mount generation, actor instance and generation, session epoch,
  policy revision, purpose, role, kind, slot and slot generation. For a private grant
  also bind the exact file generation, immutable request context,
  approved destination, expiry and attempt. Reject before lookup across owners.
  A table index identifies storage inside the broker. It is insufficient as
  authority on an input port.
- Web keeps frozen, empty wrappers in a private identity map per owner.
  Only host endowments can install wrappers. A record lookalike, copied
  JSON or wrapper from a different compartment has no entry. Web/SES
  and executable static Web both require the transfer WASM helper. The
  isolated path and shared VM must each bind the authenticated caller to
  the installed actor, even when multiple actors share one instance.
- In the actor VM use a distinct runtime variant with redacted debugging.
  The VM references an entry installed only on the private delivery path.
  Use broker-issued opaque capabilities bound to the caller on that path,
  never a caller-chosen integer. Foreign actors cannot name another actor
  by writing an owner field. Author code cannot access the private channel.
  Check owner, generation, kind, purpose and predecessor **again** at use.
  Copying a local value creates an alias. Release retires all aliases.
  Repeated same-owner release is a bounded no-op. A retired generation
  cannot affect its successor. Retire slots on counter exhaustion.
- Keep ordinary value decoders closed. Refuse a local leaf before creating
  any generic wire, DOM, log, trace, equality, sorting, display or snapshot
  representation. In particular, never encode an unsupported value as an
  empty object, null or a string token. The only public projection of the
  selection is checked metadata. A private reply pairs bounded metadata
  with typed slot installation, without routing it through generic JSON.
- Scope a selection to one picker binding. Keep all resources provisional
  until the corresponding handler commits. Promote only files retained
  in that actor's accepted local state. A new committed selection retires
  the previous generation for that picker, including copies retained
  elsewhere. Cancel or failed delivery preserves the previous selection.
  Only the broker holds private grants within one invocation. Destroy them
  on consumption, abandoned execution, refusal or expiry.
  Explicit release and teardown dominate reference reachability. Never
  rely on garbage collection for revocation or accounting.

### Ordered effects

**Commit the segment before resuming it.** At a transfer await, park the
continuation, stage local writes, render the candidate and reserve the proposed
effect. Do not start IO from the expression evaluator. On acceptance commit
the segment and give the core the exact ticket. On failure enter mandatory recovery, retire
the continuation, discard provisional resources, clear pending execution
and preserve earlier commits and remote evidence. Publish a host-owned
outcome even if rendering fails. A second failure requires remount.
A new host reply starts a new segment. Reject duplicate and late tickets.
A frame may have several local changes but v1 admits at most one new
transfer invocation per segment. Each private step needs a fresh single-use
ticket bound to that commit and its predecessor. Process teardown as bounded steps.

- **6C staged.** Extend [effects](../crates/fetch-broker-wasm/src/host_effects.rs)
  beside the existing delta, and [session finish](../crates/fetch-broker-wasm/src/host_session.rs)
  beside the existing publication decision. Bind the pending transfer to the
  exact frame ticket. On partial application, invalid acknowledgement or
  actor retirement, revoke pending candidates and release holds through cleanup.
  Keep the existing actor-retirement behavior on a partial DOM apply. Do not
  place a picker or binary command in the hydration-held command collection.
- **Immediate and shared VM.** Add the same explicit post-apply decision,
  with per-actor identity and a single-use ticket even for synchronous calls.
  [Transactional VM delivery](../crates/actor-wasm-runtime/src/runtime.rs)
  is insufficient evidence of a browser commit. Extend
  [IR encoding](../src/backends/wasm/ir_encode.rs), private intent and
  private response codecs in lockstep. Exercise both shared and sliced WIR.
- **Web/SES and static Web.** Keep the same transition implementation
  outside the actor compartment in a pinned helper. Add a segment barrier
  before [settled dispatch](../src/runtime/outcomes.rs), and a provisional
  selection acknowledgement after [render](../src/backends/web/dom.rs).
  The [format recovery](../src/backends/web/formatting.js) write journal
  is formatter-specific. It cannot decide transfer commit or undo IO.
  Define a separate transfer delta and exercise rejection on non-formatting
  apps too. If the helper or CSP is unavailable, reject mounting a transfer app.
- **SSR and hydration.** Server output has no local handles or enabled
  picker. Recreate empty local roots on live mount. No intent, pending
  receipt, secret or local payload in the stream, cache or replay journal.
  Refuse activation before adoption, on fallback replay and on synthetic
  events. Require a new live gesture. An inert export cannot run a transfer.
- **JavaScript kept at the boundary.** Use compiler-imported assets only
  when required. Open and reset the native input, report trusted event facts,
  hold File objects, issue the approved request with the original File,
  abort and dispose. Keep destination selection, metadata acceptance,
  descriptor decoding, error classification and charging in Rust.
  [T2 measurements](t2-selection.md) cover the helper and browser asset
  size, input-task latency, held bytes and the build delta for an app
  with no transfers.

The picker must run during [transient activation](https://developer.mozilla.org/en-US/docs/Web/API/HTMLInputElement/showPicker).
A browser can report [cancel on reselection](https://developer.mozilla.org/en-US/docs/Web/API/HTMLInputElement/cancel_event).
Use a fresh or cleared input and one terminal outcome per attempt. If an
acknowledgement cannot be obtained synchronously, require a fresh activation.
For binary transport, [Fetch accepts a File body](https://developer.mozilla.org/en-US/docs/Web/API/RequestInit).
Use the exact [data-plane settings](file-binary-transfer-spec.md#browser-data-plane).
“No body in the broker” is an architectural requirement. It makes no claim
about how many copies a browser or operating system makes.

Use [settled outcome classification](../src/execution/outcome.rs) for
exchange certainty. Map denial and ownership failures to `denied`, quota
to `budget`, malformed replies to `protocol`, and definite local IO failures
to `unavailable`. Keep detailed reasons in bounded, sanitized diagnostics.
Never promote ordinary transport failure to permission to resend. A
`Returned` outcome establishes the declared operation result. The app
interprets its business meaning.

**Single use has two scopes.** The core can issue one command per grant.
[S3 presigned URLs may be reused until expiry](https://docs.aws.amazon.com/AmazonS3/latest/userguide/using-presigned-url.html).
For A1 require a new staging key, enforce
[conditional creation](https://docs.aws.amazon.com/AmazonS3/latest/userguide/conditional-writes.html)
at storage, and publish a verified immutable revision. A local counter cannot
replace those server decisions. Key, query, provider-specific signature,
headers and raw exceptions stay out of actor-readable state. The trusted
browser host, service worker, network tools, issuer and storage logs remain
separate review surfaces.

## Flow, compatibility and implementation order

### Flow contract

Locality prevents an identity from being serialized. It does not decide
whether a particular disclosure of data is allowed. Require an explicit
transfer flow review before enabling a family. Extend the contract vocabulary,
[lowering](../src/flow_contract/lower.rs) and [analysis](../src/flow_contract/analysis.rs)
with distinct endpoints and bounded witnesses. Keep policy checks independent
of an author's choice of flow rules.

| Input facts to preserve | Example observable sink |
| --- | --- |
| Picker occurrence, cancel, selection count and order | View, live announcement, branch enabling a control request |
| Name, media type, length and file identity | Text, prepare metadata, choice of selected row |
| File content lineage | PUT body for the admitted purpose, T7 local text read |
| Record, principal/session, purpose and route selection | Preparation, destination decision, publication, cancel and status |
| Attempt, receipt, phase and service outcome | Status text, later action, polling and release timing |

Track the original selection through copies, finding by index, filter,
reordering and both branches. For example, choosing between two equal-size
files by a private flag makes the PUT body depend on that flag even if neither
name leaves the UI. Content read as text retains its provenance through transformations,
branch decisions, ordinary calls and exports. A prohibition on sending filenames applies to ordinary
calls too. Choosing `send_name:false` constrains only the dedicated adapter.
Model existence and control dependencies separately from explicit payload
fields. Never use an empty dependency set when a local path cannot be
analyzed. Reject unsupported transfer analysis with its site. Test A7 with
a legal flow and a forbidden flow per endpoint pair. No proof claim follows.

### Version negotiation proposed for R1

These are **provisional allocations**. The separate T1.2 checker exercises
policy 4, plan and approval 3, and transfer profiles 1 in isolation.
Recheck availability when integrating. Keep old default emission
unchanged. A transfer app requires all applicable gates together.

| Surface | Current → proposed when required |
| --- | --- |
| Source and policy | [UIX feature manifest](../src/backends/web/profile.rs) adds `transfer.local.v1`. [Policy](../src/language/check.rs) 3 → 4 for local schemas and explicit port mapping. Accept 3 for existing apps. No implicit upgrade or authority from a migration. |
| [Typed IR](../src/language/ir.rs) | 60/61 layout pair → 62 ordinary and 63 provider-neutral for transfers. Include kind, operation port, input/output local paths and required effects. Preserve all earlier feature combinations. |
| Provider | [Independent approval and requirements](../src/boundary/admission.rs) 2 → 3, [facet plan](../src/providers/neutral/plans.rs) versions 1/2 → 3 with transfer extension 1. Use a separate required plan family. Keep public service contracts portable. Do not reinterpret a provider build plan's value-profile version as a transfer grant. |
| Actor | [WIR](../crates/actor-wasm-runtime/src/ir_bin.rs) 13 → 14 with explicit local schemas, transfer op IDs and typed delivery. All slices agree on the wire generation. Only the owner receives its installed ports. Keep legacy decoder fixtures and advance the unsupported-version test. |
| Runtime pairing | [WASM manifest and runtime catalog](../src/backends/wasm/manifest.rs) schema 1 → 2 for participating bundles. Require transfer ABI 1, pinned helper/broker and actor identities, matching shell and explicit support on every active path. Keep ordinary DOM frames free of transfer payloads. Reject old or mixed sets before granting a picker. |
| SSR and deployment | Require a client-capable transfer mount, independent plan digest, fixed CSP and runtime assets. No File polyfill. Roll back the entire bundle and discard live local state. A new mount starts without file handles or private authority. |

### Implementation slices and stop conditions

Follow [the release checklist](language-stability-plan.md#t-file-and-binary-transfer).
T1.1a checks the minimal upload draft and rejects emission. T1.2 must report
the complete effect graph before T1.3 can lower a reviewed binding to pure
resource and execution decisions. [T1.4](t1-runtime-handshake.md) tests
checked author segments, runtime pairing, rollback, paired text SSR and
unchanged legacy bundles. Its Rust executor holds local values for all five
paths. The proposed Web wrappers above are unnecessary in this profile.
T2–T7 require the [conformance suite](file-binary-transfer-spec.md#acceptance-suite).
D1–D4 supply separate R2 evidence. Keep the existing backend hold.

## Assurance targets

These are prospective review targets for S1/S2. No additional proof scope
is assumed. Pair every target with positive and negative executable cases.

| Target | Required decision or observation |
| --- | --- |
| Complete mediation | Every raw body dispatch belongs to an explicit upload and admitted plan step. All derived disclosures also require authorized sinks. |
| Authority confinement | Possession alone permits no upload, content read or export. |
| Destination confinement | All steps use approved destinations, methods, credentials and headers. Reject redirect targets. |
| Information flow | Preserve content, metadata, choice, occurrence and control dependencies through projections, reads, transforms and ordinary sinks. |
| Non-forgeability | Only trusted picker delivery can install a file. Text, copies of metadata or serialized records cannot mint identity or authority. |
| Revocation | No new operation can consume expired, released, replaced or foreign references. |
| No implicit disclosure | Deny unintended serialization, logging, rendering, hydration, fetch and replay of private data. |
| Dispatch integrity | Every issued step consumes its own authorization exactly once. Duplicate commits and replies cannot expand the plan. |
| Bounded consumption | Reserve, charge and release within independent actor and mount quotas, including cancellation and teardown. |
