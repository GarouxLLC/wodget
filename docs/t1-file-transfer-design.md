# T1 · File and binary transfer design review

**Decision proposed for R1, based on `cec550c`.** Add two opaque actor-local
types and closed operation contracts to UIX. A user chooses a file, separately
authorizes an upload through the app, and sees success only after the service
confirms the attachment. The actor can choose *which* file and business record.
The operator approves *where* bytes may go. The service decides *whether* this
person may attach that file to that record.

T1.1 implements the source types and non-emitting locality checks. Only
the Rust test fixture supplies trial signatures for the complete draft.
No running program gains file access. The [transfer spec](file-binary-transfer-spec.md) owns A1–A13 and
the [release plan](language-stability-plan.md#t-file-and-binary-transfer) owns
sequencing. This review refines the T1 sketch where it leaves decisions open.
Use synthetic local services throughout development.

## What a user action means

```mermaid
sequenceDiagram
    participant U as User
    participant A as Attachment actor
    participant R as Rust transfer core
    participant B as Browser host
    participant S as Application service
    participant O as Object store
    U->>B: Activate Choose PDF
    B->>R: Live gesture and admitted operation
    R->>B: Open native picker now
    B->>R: Private selection slots and bounded metadata
    R->>A: Provisional selection with local references
    A->>R: Accept rendered selection
    U->>A: Attach to record
    A->>R: Prepare selected file for parent
    R->>S: Authorized metadata and request ID via trusted host
    S-->>R: Reservation and private descriptor via trusted host
    R-->>A: Public upload ID and local grant
    A->>R: Send file and grant
    R->>R: Reserve, wait for commit, consume, charge once
    R->>B: One private dispatch command
    B->>O: PUT original File
    O-->>B: Storage response
    B->>R: Attempt and bounded outcome
    R-->>A: Receipt or uncertainty
    A->>S: Confirm through approved operation
    S->>O: Verify pinned object revision
    S-->>A: Idempotent attachment via approved operation
```

Arrows through the core represent decisions. The host performs all IO.
The selection gesture permits the picker only. A separate Attach control
expresses user intent in A1. Ordinary actions are programmable, so the language
does **not** guarantee a second trusted gesture for every upload. An operator
requiring that guarantee would need a separate activation-gated contract.
Neither selection nor a successful PUT authorizes read, export or publication.

### Why this boundary

| Alternative | Author experience | Consequence |
| --- | --- | --- |
| Byte lists or base64 in application state | Easy to pass to existing functions | Forces bytes through value limits, copying, inspection and codecs. A1 specifically requires the original File to stay outside the actor. |
| Give the app a signed URL and a general PUT function | Small API for one provider | Makes credential handling, header selection, redirect policy and logging every application's responsibility. |
| One opaque `upload(file,parent)` operation | Shortest happy path | Hides which phase is uncertain, makes a separate confirmation decision hard to express, and combines grants that a deployment may want to deny separately. |
| Local file, local grant and settled operations | More explicit steps in the action | Keeps the body outside state, allows cancellation and reconciliation by phase, and preserves a stable author API across providers. |

Choose the last option. If repeated match arms become burdensome, trial an
ordinary workflow component for status and instructions. Keep authority
and handle ownership in the actor. Do not add a new async language construct
before trying the first end-to-end application.

### Findings on the merged tree

| Existing path | Consequence for T1 |
| --- | --- |
| [Parser](../src/language/parser.rs) `type_at` parses unknown names and applications as author types. [Generics](../src/language/generics.rs) checks schemas with portable ports during intermediate validation. | Reserve a previously invalid type form. Carry local kinds through elaboration. Separate structural validation from final adapter authorization so a legitimate local output can reach the latter. |
| [Schema validation](../src/language/schemas.rs) treats `ActorLocal` as an input exception. Outputs other than editor events pass through `wire_root`. [Host adapters](../src/backends/web/host_adapters.rs) and [activation admission](../src/backends/web/activation.rs) have closed schemas. | A new string in the adapter table cannot admit a picker. Require exact local input **and** output paths, and retain the DOM-reference and editor exceptions independently. |
| [Activation syntax](../src/language/activation.rs) already checks the button, native profile, ownership, mutation and handler. Web activation assumes clipboard/print service results, including its busy path. [WASM activation](../crates/actor-wasm-runtime/src/vm.rs) `start_activation_effect` builds a JSON fetch intent. | Reuse source directives, with a distinct typed picker result and busy/cancellation path. Never pass local identities through an activation JSON payload. |
| [Web outcomes](../src/runtime/outcomes.rs) mint `local-…` on uncertainty. [Actor VM](../crates/actor-wasm-runtime/src/vm.rs) `classify_error_outcome` constructs `effect-…`. | Neither value identifies a reservation to the service. Allocate the request ID **before** prepare. Reuse the existing [RequestReceipt](../src/language/builtins.rs) record shape for the public ID. |
| [Staged host](../crates/fetch-broker-wasm/src/host_session.rs) `prepare` and `finish` publish effect deltas after a matching successful acknowledgement. Hydration can hold commands. [Web execution](../src/runtime/execution.rs) starts an action before its final view flush. | Introduce an explicit commit point for each transfer await. A picker must never enter a deferred hydration queue. An async action's final completion is too late to release the effect it awaits. |
| [Value model](../crates/actor-wasm-runtime/src/value.rs) and [WIR](../crates/actor-wasm-runtime/src/ir_bin.rs) have ordinary values, JSON bodies and generic reply entry points. [Reference registry](../src/runtime/reference_registry.rs) manages mounted DOM identities. | Reuse generation and owner checks. A file has its own lifetime and private reply channel. Do not reuse a text DOM ID, asset URL, editor value, generic JSON field or byte list. |

## Transition contract

Use the [lifecycle and reconciliation tables](t1-transfer-lifecycle.md)
for all transitions, competing events, invalid inputs and recovery tests.
The diagrams below summarize successful executions.

## Language decision

Use the [complete syntax trial](t1-attachment.wodget.txt) for the operation
surface and the three awaits. It intentionally omits the production status,
cancel and release UI. It is design input, not a runnable upload example.

```text
local-type := "local" ":" ":" ("file" | "upload_grant")
```

Recognize the pair of adjacent colons only at a type position, with the
existing identifier tokens and a span covering the whole type. Format without
spaces. In expression position existing qualified calls retain their meaning.
No type arguments, literal, constructor, conversion, public field or implicit
coercion. `local::file` and `local::upload_grant` have distinct nominal identity
even if their private representation is the same. No new callable syntax or
keyword. Gate checked admission on `web-uix-1` plus the required transfer feature
on both target families. Reject an unknown local kind at its name. Reject a
recognized form in an unsupported profile at its type span.

**Why the spelling matters.** On the baseline compiler a synthetic app with
`record file_ref`, `record upload_grant` and `record local<T:Value>` passed
UIX checking. The qualified type failed parsing. Bare names would capture valid
programs, as would `local<file>`. Preserve imports, aliases and generic
applications. [Rust trials](../tests/file_transfer_design.rs) check the name
collision and round-trip the unmodified seven-operation draft.

```text
record SelectedFile { selection_id:text; file:local::file; name:text; size:number; media_type:text; }
record Prepared { id:text; grant:local::upload_grant; }
record Transfer { file:local::file; grant:local::upload_grant; }

<button type="button" activate:click={choose_files(PickOptions{multiple:false})}
        on:activation={picked(event)}>Choose PDF</button>
```

`picked` receives `outcome<list<SelectedFile>>`. The adapter's declared success
type is the list. The activation machinery supplies the single outer outcome.
Require a synchronous handler that takes the whole result, with no extra captures,
await, invocation, enqueue or output. It may update local state and a status
message. T1.2 must reject transitive automatic effects from every outcome,
including resource watches and derived query keys. Stage invalidations until
commit. Use the fresh public selection_id for row identity, including identical
files. Resolve it again inside Attach. Failed delivery discards the provisional selection. A picker cannot be
called by ordinary await. Preserve existing clipboard and print semantics.

Use `await settled` with exhaustive handling for each ordinary operation.
Require a separate action for cancellation. Reject implicit retry, automatic
refresh, resource/cache registration and deferred gesture replay. A1 uses
`concurrency drop lifetime actor` for Attach. Concurrency policy is a UX aid.
The core enforces single consumption even when two actions hold copies.

### Locality as a property of types and places

Add `Type::Local(LocalKind)` to the [AST](../src/language/ast.rs). Carry
`File` and `UploadGrant` through resolved types, specialized signatures,
typed IR, operation plans and the VM. A compiler-only summary records a
two-bit set plus a first offending path per kind. Union summaries across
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
name or size. The prepare adapter reads facts from the registry identified by
its file field. It ignores user-authored copies of metadata. No operation may
reconstruct a file from matching metadata. A derived value retaining a handle
is legal only inside the owning actor's local evaluation. Check the destination
again after inlining, substitution, pattern lowering and event capture creation.

**Example diagnostics** should show operation, path and source span without
a live value. `TRANSFER_LOCAL_ESCAPE` at `payload.rows[].file` suggests projecting
metadata. `TRANSFER_PORT` at `send.grant` names the required kind.
`TRANSFER_ACTIVATION` suggests an actor-owned native button.
`TRANSFER_PROFILE` names the missing target feature. CLI, LSP and MCP should
use the same diagnostic objects. Completion may show types and granted
operations, never file names, identity values or descriptor material.

## Operation contracts and policy

The [draft](t1-attachment.wodget.txt) gives the proposed full field sets,
types and operation kinds. Match resolved nominal types and exact fields
after specialization. Author operation and record names may differ. Bind a
role by the approved operation identity, never a naming convention. Reject
additional fields, additional local paths and ordinary bindings for local
results. A role may be used only by the approved actor and family.

| Role | Input and success | Decision the role permits |
| --- | --- | --- |
| `file_pick_v1` | PickOptions → list of SelectedFile | Activation only. Return a nonempty ordered list or cancel. Only `[].file` can be minted. |
| `upload_prepare_v1` | Prepare → Prepared | Check `file` and parent, allocate request ID, authorize metadata, install the private descriptor. Only `grant` can be minted. `id` is the public upload ID. |
| `file_put_v1` | Transfer → Receipt | Consume exactly one grant for the matching file and upload. Return its upload ID only on admitted storage success. |
| `upload_confirm_v1` | Receipt → Attachment | Authorize and verify the stored revision on the service. A repeated confirmation yields the same attachment ID and parent. |
| `upload_status_v1` | Lookup → Page | Explicit settled query. ByRequest and ByUpload resolve one reservation. ForParent pages through all reservations, including terminal outcomes, after remount. No local results or private descriptors. |
| `upload_cancel_v1` | Receipt → Entry | Stop local work for that upload and request authorized abandonment. A completed attachment wins. |
| `file_release_v1` | local::file → Empty | Retire one identity, its aliases and dependent grants. Does not delete a remote attachment. |

All except status are mutations. Lookup is an ordinary portable union.
For an authorized single lookup, one matching row carries the service state.
An empty lookup is inconclusive. Include revision, phase and retry disposition
on each row. Only an authoritative fenced_retry permits explicit replacement.
Retain terminal history for at least 30 days and keep a separate authorized
listing for the lifetime of each attachment. Access refusal is a failed exchange.
List pages may be empty. An entry requires a request ID, may lack an upload
ID until allocated, and carries an attachment only when attached. Return
a bounded cursor only for a continuing list. A cursor is data, never authority.
An unknown prepare with no upload ID is reconciled by request ID before
remote cancellation. The server expires abandoned reservations independently.

This resolves a gap in the sketch. A receipt with only `id` does not say
which lookup to use. In the **prepare** Unknown arm, `receipt.id` denotes
the request ID generated before dispatch. After successful prepare, the
public upload ID is known. Use it for PUT, confirm and cancel uncertainty.
The compiler and host know the operation at each await. Keep unrelated
operations' receipt behavior unchanged. If the UI closes before receiving
either ID, ForParent is the recovery path. Discard a private grant on remount.

### Two admission decisions and a server decision

1. **Declared surface.** Resolve each typed capability, matching actor
   `uses`, operation policy and fixed adapter role. Derive required effects
   from checked operations, their input/output shapes and possible actor
   paths. A client cannot turn a generic HTTP PUT into an upload.
2. **Independent deployment approval.** Match the supplier's binding and
   concrete endowment plan to operator approval and installed plan digests.
   Extend [provider plans](../src/providers/neutral/plans.rs) with a closed
   transfer family and [independent admission](../src/boundary/admission.rs)
   with actor, purpose, role, route and destination requirements. Normalize
   before comparison. Deny extra destinations, roles, ports or disclosures.
   The effective budget is the minimum of all applicable ceilings. Require a
   nonempty media intersection. Constrain requested multiplicity to policy.
   Installation must fail before IO on mismatch, absent helper or missing
   export. Never fall back to a general transport.
3. **Per-request authority.** The service authenticates the current principal
   and checks tenant, purpose, parent, quotas and reservation on every route.
   It determines the staging key, ownership and publication decision. A new
   login changes the session epoch. No actor metadata or correlation ID can
   override these checks.

[Proposed operator extension](t1-delegated-put.example.json) is a complete
synthetic example of the transfer section for A1. It is not a standalone
provider approval accepted by today's compiler. Reference it by digest from
the independent approval, requirements and installed plan. The four route
names resolve to separately approved application operations. They are never
actor-supplied URLs. Prepare has both a private descriptor decoder and a
public result projection, so normal provider JSON decoding cannot handle it.
Only the audited dispatcher can use the destination. Approve CSP at origin
granularity and enforce path, header and method constraints again at dispatch.

For local-only use compose the [independent profiles](t1-transfer-lifecycle.md#independent-approval-profiles)
as in the [offline example](t1-local.example.json). Do not require remote
routes or approval to select, read or save locally. The following requirements
apply to the delegated-put-v1 shorthand only. Require each displayed
member exactly once, nonempty bounded strings, distinct role bindings,
unique (actor, purpose), a single family per picker, and positive integral
limits. Reject unknown keys, duplicate keys before map decoding, repeated
headers after case folding, unrecognized profiles and references to uninstalled
routes. In this profile the operator lists every required header and exact
value. To allow a different header set, install a different approved binding.
Resolve only fixed HTTPS origins with a canonical slash-terminated path
prefix and an approved success status subset of 2xx. Use the
[descriptor rules](file-binary-transfer-spec.md#private-transfer-descriptor)
for URL parsing, stable serialization, time and signed query preservation.
No real endpoints or credential values belong in these artifacts.

### Accounting contract

For v1 the numeric values in the example are proposed ceilings for the
reference profile. A deployment can lower them. Aggregate across **all**
families per actor, then independently across actors per mount. Reject two
families for an actor with inconsistent actor-wide limits. Reserve in both
ledgers atomically or neither. Keep server-wide quota checks separate.

| Account | Charge | Release or exhaustion |
| --- | --- | --- |
| Picker | One live token per mount before native selection. | Cancel, timeout, explicit dismissal, result or teardown. Late events cannot attach to a new picker. |
| Retained files and bytes | Whole candidate plus prior selection, including provisional entries and files pinned by in-flight work. Count unique identities once, never aliases. | Last physical hold gone. A revoked identity cannot start work while cancellation still owns a File. |
| Pending control calls and reservations | Reserve a control slot before each remote call and a reservation slot before prepare. Bound orphaned and uncertain entries too. | Control completion or deadline. Release pending reservation on terminal service evidence or local retirement. Maintain durable expiry on server. |
| Grant slots | Reserve space before prepare, including provisional grants. Bind one attempt per grant. | Consumption, expiry, refusal, release or teardown. Both creation and use check owner and time. |
| PUT concurrency | Acquire before accepting a send reservation. | Release once on definite refusal, completion or bounded teardown. Late callbacks cannot decrement twice. |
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

Keep the decision logic in a proposed Rust crate `crates/transfer-core`.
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
| Trusted Rust core | Admitted roles and destinations, owner epochs, attempt states, bounded metadata, quotas, private dispatch plan | File body, account credentials |
| Browser adapter | Mount-private File table, pending picker, abort controllers, one ephemeral dispatch instruction | Permission to invent a route or broaden the grant |
| Application service | Principal and tenant policy, durable request/upload mapping, revision, confirmation and expiry | A need to receive the A1 body or trust the actor's size |
| Object service | Staging revision and storage-side request evidence | Application session credentials |

### Representations and ownership

- Mint an internal identity only after an admitted pick or prepare reply.
  Bind it to mount generation, actor instance and generation, session epoch,
  policy revision, purpose, role, kind, slot and slot generation. For a grant
  also bind the exact file generation, request and upload IDs, parent,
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
  Hold a grant across consecutive awaits by a live continuation. Release
  discarded grants on failed delivery, abandoned continuation or expiry.
  Explicit release and teardown dominate reference reachability. Never
  rely on garbage collection for revocation or accounting.

### Ordered effects

| Transition | Required input | Published result |
| --- | --- | --- |
| Idle → picker open | Fresh browser gesture, live owner, ready mount, admitted arguments, free picker | One synchronous open or a refusal in the same input task. Never enqueue for later. |
| Picker → candidate → selected | Matching picker, ordered metadata and capacity, followed by commit of handler | Promote new generation and retire old, or discard candidates. No network. |
| Selected → preparing | Admitted file, parent, actor and budget. Commit the action segment first. | Create durable correlation before sending approved metadata. No PUT. |
| Preparing → grant | Validated bounded descriptor, current owner and known request | Stage the pairing, then install the grant for the resumed continuation. Abort provisional install if that delivery fails. |
| Grant → reserved | Exact file and grant, free permit and unique live attempt | Exclude competing calls. Do not release IO. |
| Reserved → issued | Matching commit, rechecked time, quota, file and owner | Consume grant, charge once, release a single command. Refusal before release consumes no bytes and discards the grant. |
| Issued → stored or uncertain | Matching attempt and accepted storage response, or loss of reliable evidence | Receipt permits confirmation. Otherwise reconcile. No automatic retry. |
| Stored → attached | Server verifies and publishes the intended revision idempotently | Only an authoritative attachment permits success UI. |

**Commit the segment before resuming it.** At a transfer await, park the
continuation, stage local writes, render the candidate and reserve the proposed
effect. Do not start IO from the expression evaluator. On acceptance commit
the segment and give the core the exact ticket. On failure enter mandatory recovery, retire
the continuation, discard provisional resources, clear pending execution
and preserve earlier commits and remote evidence. Publish a host-owned
outcome even if rendering fails. A second failure requires remount.
A new host reply starts a new segment. Reject duplicate and late tickets.
A frame may have several local changes but v1 admits at most one new
transfer command per segment. Process teardown as bounded steps.

- **6C staged.** Extend [effects](../crates/fetch-broker-wasm/src/host_effects.rs)
  beside the existing delta, and [session finish](../crates/fetch-broker-wasm/src/host_session.rs)
  beside the existing publication decision. Bind the pending transfer to the
  exact frame ticket. On partial application, invalid acknowledgement or
  actor retirement, revoke pending candidates and release holds through cleanup.
  Keep the existing actor-retirement behavior on a partial DOM apply. Do not
  place a picker or PUT in the hydration-held command collection.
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
  descriptor decoding, error classification and charging in Rust. In T2
  measure the helper and browser asset size, input-task latency, held bytes
  and the build delta for an app with no transfers.

The picker must run during [transient activation](https://developer.mozilla.org/en-US/docs/Web/API/HTMLInputElement/showPicker).
A browser can report [cancel on reselection](https://developer.mozilla.org/en-US/docs/Web/API/HTMLInputElement/cancel_event).
Use a fresh or cleared input and one terminal outcome per attempt. If an
acknowledgement cannot be obtained synchronously, require a fresh activation.
For binary transport, [Fetch accepts a File body](https://developer.mozilla.org/en-US/docs/Web/API/RequestInit).
Use the exact [data-plane settings](file-binary-transfer-spec.md#browser-data-plane).
“No body in the broker” is an architectural requirement. It makes no claim
about how many copies a browser or operating system makes.

### Failure and recovery traces

1. **Rejected picker handler.** A selects file X and commits. A later
   replacement Y passes size checks but the handler fails rendering. Y and
   its candidate slots disappear. X remains usable. Force the same case
   with a held File near the peak budget, and verify no partial delivery.
2. **Lost prepare.** The service has recorded request R, the actor sees
   Unknown(R), and the response arrives after the owner changes. Ignore the
   private reply and revoke any provisional entry. Only a reauthorized
   lookup may report R. A fresh mount acquires no grant from a lookup.
3. **Cancel while dispatching.** Before issue, definite cancellation can
   return Cancelled. After issue, abort or timeout alone yields Unknown.
   Keep the byte charge, settle once and reconcile. An old cancel cannot
   affect a new attempt. A late confirm that already won returns attached.
4. **Storage succeeded, UI failed.** A rejected receipt frame does not undo
   storage. Preserve durable lookup and idempotent confirmation independently
   of the actor. Reconcile by upload ID or parent. An absent status alone
   cannot authorize retry. Require a server fence, new key and fresh grant.
5. **Two sends from copied aliases.** The first reservation excludes the
   second. Failed commit discards that reservation and grant. Require
   reconciliation and a fenced replacement even if no bytes were charged.
   A duplicate successful commit
   cannot issue a second command.

Use [settled outcome classification](../src/execution/outcome.rs) for
exchange certainty. Map denial and ownership failures to `denied`, quota
to `budget`, malformed replies to `protocol`, and definite local IO failures
to `unavailable`. Keep detailed reasons in bounded, sanitized diagnostics.
Never promote ordinary transport failure to permission to resend. When the
service reports a business rejection via status, `Returned` means the status
exchange succeeded. Only the attached phase permits success UI.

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
name leaves the UI. A prohibition on sending filenames applies to ordinary
calls too. Choosing `send_name:false` constrains only the dedicated adapter.
Model existence and control dependencies separately from explicit payload
fields. Never use an empty dependency set when a local path cannot be
analyzed. Reject unsupported transfer analysis with its site. Test A7 with
a legal flow and a forbidden flow per endpoint pair. No proof claim follows.

### Version negotiation proposed for R1

These are **provisional allocations**, not constants implemented on this
branch. Recheck availability when integrating. Keep old default emission
unchanged. A transfer app requires all applicable gates together.

| Surface | Current → proposed when required |
| --- | --- |
| Source and policy | [UIX feature manifest](../src/backends/web/profile.rs) adds `transfer.local.v1`. [Policy](../src/language/check.rs) 3 → 4 for local schemas and explicit role mapping. Accept 3 for existing apps. No implicit upgrade or authority from a migration. |
| [Typed IR](../src/language/ir.rs) | 60/61 layout pair → 62 ordinary and 63 provider-neutral for transfers. Include kind, operation role, input/output local paths and required effects. Preserve all earlier feature combinations. |
| Provider | [Independent approval and requirements](../src/boundary/admission.rs) 2 → 3, [facet plan](../src/providers/neutral/plans.rs) versions 1/2 → 3 with transfer extension 1. Use a separate required plan family. Keep public service contracts portable. Do not reinterpret a provider build plan's value-profile version as a transfer grant. |
| Actor | [WIR](../crates/actor-wasm-runtime/src/ir_bin.rs) 13 → 14 with explicit local schemas, transfer op IDs and typed delivery. All slices agree on the wire generation. Only the owner receives its installed ports. Keep legacy decoder fixtures and advance the unsupported-version test. |
| Runtime pairing | [WASM manifest and runtime catalog](../src/backends/wasm/manifest.rs) schema 1 → 2 for participating bundles. Require transfer ABI 1, pinned helper/broker and actor identities, matching shell and explicit support on every active path. Keep ordinary DOM frames free of transfer payloads. Reject old or mixed sets before granting a picker. |
| SSR and deployment | Require a client-capable transfer mount, independent plan digest, fixed CSP and runtime assets. No File polyfill. Roll back the entire bundle and discard live local state. Reconcile from authorized pending and terminal history. |

### Implementation slices and stop conditions

| Slice | Work | Exit evidence |
| --- | --- | --- |
| T1.1 · Types | AST, parser, formatter, recovering parser, modules, generic validation, egress checks and LSP. Preserve legacy identifiers. | Check the unmodified draft with a design-only admission fixture. Reject invalid initializers, nested escapes through wrappers or codecs, comparisons and captured local values at exact spans. Ordinary wrapper nesting is legal within existing limits. |
| T1.2 · Ports | Define the role descriptors and independent local profiles once in Rust. Check the entire automatic effect closure from picker delivery. Derive surface diagnostics, policy schema and operator requirements. Add independent admission, flow vocabulary and negative cases. | Review emitted authority and flow report. Remove each role or approval in turn. Mismatch must block activation and network. Keep operation result exceptions confined to declared paths. |
| T1.3 · Identity and accounting | Build the pure core, owner-private value representation and bounded private codec. Model epochs, replacement, provisional delivery, charge, refusal and teardown. | Rust transition tests over permutations of commit, abort, duplicate, expiry and stale response. Check both ledgers after every step. No IO. |
| T1.4 · Runtime handshake | Extend Web, shared VM, immediate and staged entry points, WIR, catalog matching, SSR omission, generated assets and developer tools. | Run the private round trip with synthetic metadata and an inert command recorder. Try old pairs, unrelated actor slices and non-transfer apps. Publish no working adapter until the applicable role has its host and browser evidence. |
| T2–T6 · A1 first | Implement picker, prepare, PUT and confirmation against the two local providers. Add status, cancellation and failure injection before declaring success. | Run [A1–A8](file-binary-transfer-spec.md#acceptance-suite) with a storage-side recorder, fresh and hydrated configurations, flow diagnostics and zero retained resources at teardown. |

At each boundary change update the [boundary inventory](actor-capability-boundary-inventory.md),
[contracts](contracts.md), [systems registry](systems.json), coverage ledger
and runtime source pins together. Distinguish unsupported configurations
from passing results. Retain the Web and shared VM backends under the existing
browser qualification plan.

### R1 decisions requested

Adopt the two qualified types and forbid local
generic arguments in v1. Require the opt-in Rust helper on Web. Accept the
seven-role upload profile with status listing, the segment commit rule and
the proposed quotas. Review the version allocations and the added helper's
size and deployment requirements before freezing them. T7 read/save remain
separate grants. T8–T11 use an authenticated published revision, never an
upload grant or picker reference. Defer raw binary manipulation, multipart
upload, resumption and background transfer. The [R2 gate](file-binary-transfer-spec.md#r2-exit-checks)
still requires the separate read, export and document workflows.
