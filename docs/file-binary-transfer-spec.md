# File and binary transfer implementation spec

**Status** — Proposed implementation for [T1–T11](language-stability-plan.md#t-file-and-binary-transfer).
These are requirements for the language freeze, with design choices to review
at R1. No adapter, ABI, proof obligation, deployment approval or test result is
created by this document. The current [boundary inventory](actor-capability-boundary-inventory.md)
excludes file access. Keep that default for every app without explicit grants.

## A1 · Direct upload to a presigned S3 URL

Build this journey first. A user attaches a PDF to a record they may edit.
The application service authorizes the attachment. The browser sends the
original file directly to object storage. The service verifies the stored
object and returns an attachment identifier. Only then may the UI say
“Attached”. Changing storage providers must require no author source changes.

1. A local Rust fixture serves an app, an authenticated synthetic application
   API and a **different origin** for an S3-compatible object store. Use an
   isolated, pinned local S3-compatible service and a standard AWS SDK presigner
   with disposable local-only credentials. Configure both endpoints explicitly.
   Disable ambient credential discovery and external network destinations.
   Use a local TLS test setup or a loopback-only test profile that cannot be
   emitted as a normal production binding.
2. A real browser selects a synthetic PDF with non-text bytes. Render the safe
   name and size. Observe zero network calls caused by selection. Exercise
   “Attach” as a separate action. Grant pick, prepare, PUT, confirm, status,
   cancel and release only. Do not grant content reading or export.
3. The service authenticates the caller, authorizes the parent record, allocates
   a unique staging key, persists a pending upload and returns a short-lived
   presigned PUT descriptor to the trusted adapter. The app receives an opaque
   grant and a public correlation ID. The file stays in the browser.
4. Observe one cross-origin PUT after any browser preflight. Assert the method,
   origin, signed header values, length and byte equality with the selected
   fixture. No file body passes through the application API, actor, SSR stream
   or broker memory. No redirect, ambient cookie or explicit Authorization
   header goes to storage. A browser-generated preflight is separate from
   the PUT count.
5. Complete confirmation against the stored object. Assert one attachment for
   the intended parent, a matching public ID and a successful status read.
   Repeat confirmation and require the same attachment. Inspect sanitized
   traces, rendered state, logs, persistence, snapshots and diagnostics for
   absence of private descriptor fields and binary payloads. End with zero
   live file and grant entries, pending callbacks and in-flight reservations.
6. Repeat with a **second local signed PUT service** using a different origin
   and an opaque query format. Swap only provider materials, approvals and CSP.
   The actor, display logic and public outcomes must match. An adapter that
   requires AWS query fields in the general transfer path fails A1.

The mandatory run is local. A stub that accepts any URL cannot qualify the
S3 signing path. Include rejection of an expired signature and a mismatched
signed header at the local service. Record service and SDK versions and any
differences from AWS. A claim of compatibility with a deployed AWS configuration
requires separate owner-authorized testing of that exact origin, signer, CORS,
permissions and verification workflow. The repository suite never needs an
AWS account.

## T1 · Surface and authority

The [T1 architecture review](t1-file-transfer-design.md) maps this proposal
to the merged compiler and all retained runtimes. It specifies the proposed
spelling, exact local paths, uncertain receipts, commit points and rollout
gates. T1.1 parses and formats the [seven-role syntax trial](t1-attachment.wodget.txt).
A test-only fixture checks the actions and templates without generating a
program. All shipping profiles reject transfer apps. Policy admission, flow
checks, ownership decisions, dispatch and browser IO remain future work.

### Author model

Use the existing `capability`, `uses`, activation and settled mutation forms.
The following is a design sketch. The names of operations, records and
components are application choices. Add two contextual types, transitive
placement checks and closed adapter contracts. The qualified spelling
preserves user-defined names and adds no [call](../src/language/calls.rs).
Do not expose a generic URL, arbitrary request headers, a file path,
browser objects, ambient filesystem access or an AWS type.

```text
record PickOptions { multiple: bool; }
record SelectedFile { selection_id: text; file: local::file; name: text; size: number; media_type: text; }
record Prepare { file: local::file; parent: text; }
record Prepared { id: text; grant: local::upload_grant; }
record Transfer { file: local::file; grant: local::upload_grant; }
record Receipt { id: text; }
record Attachment { id: text; parent: text; }

capability choose_files mutation(PickOptions) -> list<SelectedFile>;
capability prepare_attachment mutation(Prepare) -> Prepared;
capability send_attachment mutation(Transfer) -> Receipt;
capability confirm_attachment mutation(Receipt) -> Attachment;
```

Use an actor-owned button with `activate:click={choose_files(PickOptions {
multiple: false })}` and `on:activation={picked(event)}`. The existing
[activation checker](../src/language/activation.rs) requires a mutation,
a result handler and a granted actor operation. Extend its closed adapter
admission and typed result path. Preserve clipboard and print behavior.
Invoke preparation, transfer and confirmation in sequence with `await settled`.
Continue only on `Returned`. Handle `Failed`, `Cancelled` and `Unknown` at
each step. The public ID permits correlation and reconciliation only.
Possession of an ID must never authorize a transfer or attachment.

| Proposed adapter | Input → success | Allowed effect |
| --- | --- | --- |
| `file_pick_v1` | PickOptions → list of SelectedFile | Fresh user selection and bounded metadata |
| `upload_prepare_v1` | Prepare → Prepared | Authorized metadata request and private grant installation |
| `file_put_v1` | Transfer → Receipt | One dispatch of the bound file to the approved endpoint |
| `upload_confirm_v1` | Receipt → Attachment | Server verification and idempotent publication |
| `upload_status_v1` | Lookup → Page | Authorized read by request ID, upload ID or parent. Never issues a PUT. |
| `upload_cancel_v1` | Receipt → Entry | Stop the actor's pending work, invalidate its grant and request server abandonment |
| `file_release_v1` | local::file → Empty | Retire the local reference and all grants derived from it |
| `file_read_utf8_v1` | local::file → bounded named text | Explicit local content disclosure |
| `file_save_text_v1` | Safe name and bounded text → requested | User-activated local export |

Status is a query. Pick and save are activation-only mutations. Preparation,
PUT, confirmation, cancel and release are explicit mutations. Read is an
explicit local operation with a bounded result, never an automatically
refreshed resource. Require a separate operation grant for each row. Provider
contracts may implement confirm and status as ordinary approved typed routes.
Mark local operations client-only and disable automatic replay, caching,
invalidation retries, speculative execution and prefetch for them.

The [lifecycle and reconciliation tables](t1-transfer-lifecycle.md) define
the complete transitions and failure behavior for T1–T7. Compose independent
selection, read and save approvals without network fields, as in the
[local example](t1-local.example.json). Only A1 requires all seven roles.

### Local values and lifetime

- Add distinct typed local values to the checker, typed IR and actor runtime.
  Use the existing [reference machinery](../src/runtime/reference_registry.rs)
  as a design precedent. Keep separate kinds and registries from DOM references.
  Only admitted picker and preparation replies may create these values.
- Allow references in actor-private volatile state, action locals, suspended
  continuations, and approved wrapper records, lists and options. Initial state
  can only be empty or absent. Propagate locality recursively through generics,
  record copies, aliases, closures of derived expressions and pattern matching.
  Disallow comparison, sorting by a handle, stringification, literal creation,
  casts, arbitrary provider arguments, DOM bindings, component props/events,
  cross-actor messages, shared stores, URLs, keys, durable caches, JSON codecs,
  public inspection, debug dumps and SSR serialization. Metadata projections
  yield ordinary typed data subject to flow checks. Only matching adapter
  argument positions may consume local references.
- The browser keeps the actual File in a mount-private registry. The broker
  tracks kind, mount generation, actor instance, slot generation, operation
  family, immutable metadata, outstanding grants and active attempt. Use a
  broker-issued unforgeable identity on a dedicated private channel. Never
  accept an actor-supplied slot integer or a provider-supplied handle record
  as evidence of ownership. Web/SES uses private, identity-checked wrappers.
  Check owner, kind, generation and liveness on every use and callback.
- A copied reference aliases one entry. Release invalidates every alias.
  Releasing twice is harmless for the same owner. Reject stale use and
  cross-owner attempts without revealing another actor's state. Revoke on
  explicit removal, committed replacement, expiration, actor disposal, logout,
  authority change or mount teardown. Cancel pending operations and ignore
  late callbacks. On generation exhaustion retire the slot. Avoid finalizers
  as a correctness mechanism.

### Policy and budgets

Intersect the language grants, supplier binding and independent operator
approval. The server still checks the authenticated principal, tenant,
parent record, object scope and quotas at every remote decision. A supplier
cannot expand operator policy. The existing [provider-neutral inputs](provider-neutral-building.md)
stay separate. Require an explicit versioned extension before admitting
transfers in any provider profile. Unsupported combinations fail at compile
or mount time with the missing capability named.

Use the [synthetic operator entry](t1-delegated-put.example.json) and its
[accounting rules](t1-file-transfer-design.md#accounting-contract). Finalize
the versioned schema and exact limits at R1. Require finite values, closed
keys and checked arithmetic. Missing approval denies the operation.

Apply limits per actor and per mount, with an independent aggregate mount
budget. Check file count and byte totals before exposing any selection.
Validate sizes as exact nonnegative integers, reject overflow and excess
before allocation. Require bounded filename, media type, URL, header count,
header bytes, control-plane response bytes and outstanding attempts. Proposed
maxima are 255 UTF-8 bytes for the display name, 127 for media type, 8 KiB
for the URL, 16 headers and 8 KiB total header bytes, 32 KiB per control
reply. Reject unknown or duplicate fields. Charge the entire file at dispatch,
including unknown outcomes. Cancel or failure releases concurrency, never
refunds attempted bytes. Track live held bytes until release. Mount counters
cannot enforce account-wide limits. Enforce those on the server.

## T2 · Selection and host behavior

1. Extend [host adapter admission](../src/backends/web/activation.rs) for the
   exact picker schema. Keep ordinary `<input type="file" bind:value=…>`
   rejected. Implement a host-owned native file input with no directory mode,
   form submission, capture or arbitrary attributes. No drag-and-drop in v1.
2. Only a live actor-owned native button may initiate selection. Validate
   policy, actor, gesture, hydration and outstanding picker synchronously.
   Open the picker during the original trusted input task. A delayed
   confirmation, synthetic click, SSR replay or reentrant request cannot
   create a gesture. If staged admission cannot complete in that task, refuse
   and request another activation. Never queue a picker for a later turn.
3. Permit one active picker per mount. Intersect requested multiplicity
   and filters with policy. Treat the browser accept hint and declared MIME
   type as untrusted. Do not send display names unless separately approved.
   Strip path components and control characters from display names, use a
   bounded safe fallback, retain no relative path and render only as text.
4. Deliver an ordered, all-or-nothing selection with fresh selection IDs.
   Check the transitive automatic effects of every handler outcome before
   admitting the picker. Match rows by current ID on each explicit use. On native cancel return
   `Cancelled` and keep the previous selection. A missing terminal event must
   have a bounded recovery path. Provide a visible cancel/reset affordance.
   Restore focus, clear the input so the same file can be selected again and
   remove listeners. Where reliable detection is unavailable, expose a
   documented pending state with explicit dismissal and expiry.
5. Keep candidate handles provisional until their delivery commits. Release
   them if the actor rejects or the frame rolls back. Retire the old selection
   only on a committed replacement or explicit release. Check peak retained
   bytes during replacement. Reject a replacement that exceeds the budget.
6. Show a labelled button, file requirements, selected names and sizes,
   individual remove controls and accessible status. Provide keyboard access,
   visible focus, an announced error associated with the control and a way
   to retry. Announce committed phase changes once. Reuse the C2 live-region
   and hydration tests. Keep filenames out of automatic telemetry.

## T3 · Delegated PUT protocol

### Control plane

Use separate, approved application routes for prepare, confirm, status and
cancel. Resolve their endpoints and credential policy through the existing
provider mechanism. Status must support recovery by the preparation request
ID if the prepare reply was lost. Never give a signed storage URL to an
ordinary provider response decoder or to Wodget application code.

| Exchange | Required behavior |
| --- | --- |
| Prepare | Broker generates a stable request ID before first dispatch. Send that ID, purpose, parent, byte length and approved media metadata from the actual file registry. Send a safe name only if allowed. No file bytes. Server authorizes and persists the reservation before signing. |
| Grant | Trusted adapter consumes a bounded private descriptor. Broker binds it to the exact selection, principal/session generation, actor, transfer operation, approved destination, request ID, upload ID, expiry and attempt. Return only Prepared to the actor. |
| PUT | Atomically reserve and consume a grant, acquire the live File, check immutable facts again and issue the approved request. Resolve a successful storage response to a public receipt. |
| Confirm | Send the public upload ID. The service looks up its own reservation and stored object, verifies it, then atomically associates it with the authorized parent exactly once. |
| Status | Reauthorize and report durable state by request or upload ID. Reconcile storage and pending confirmation. The actor cannot supply an object key or claim a write succeeded. |
| Cancel | Reauthorize and abandon an uncommitted reservation. Resolve races with confirmation transactionally. A completed attachment remains completed. Clean up unclaimed staging objects on a server deadline. |

Require an idempotency key scoped to principal, purpose and parent. A repeated
prepare with different input under the same key fails. Store enough information
for reconciliation without retaining a signed query in public records.
An outstanding correlation ID must survive a lost reply through the existing
uncertain-mutation receipt path or an explicitly versioned extension. Require
paged history of pending and terminal outcomes, with revisions and explicit
retry disposition, after reload without persisting local handles. Retain
terminal rows for at least 30 days after settlement and provide authorized
attachment listing for the lifetime of a published attachment. An expired grant requires fresh authorization.

### Private transfer descriptor

The following is a structural example using a deliberately inert URL.
This object exists only between the issuer, broker and trusted host.

```json
{
  "version": 1,
  "request_id": "request-17",
  "upload_id": "upload-42",
  "method": "PUT",
  "url": "https://objects.example.invalid/staging/obj-42?opaque=synthetic",
  "headers": {
    "content-type": "application/pdf",
    "if-none-match": "*"
  },
  "expected_bytes": 8192,
  "expires_at": "2030-01-01T00:05:00Z"
}
```

- Accept only a reply to the matching live preparation request. Reject
  expired or overlong grants, changed IDs, byte mismatches, invalid times,
  unexpected status, unsupported schemas and oversize data. Cap expiry with
  a local monotonic deadline and recheck both clocks immediately before use.
  On clock uncertainty fail closed. The storage service remains authoritative.
- Parse with browser-compatible URL rules. Require HTTPS, the exact approved
  origin including port, and a path within the approved segment boundary.
  Reject userinfo, fragments, ambiguous encodings, dot traversal, encoded
  path separators, backslashes and parser disagreements. Use a narrow safe
  staging key alphabet chosen by the issuer for v1. Require a stable URL
  serialization. Treat the signed query as opaque, preserving order and
  escaping. No query editing, application interpolation or logging.
- Compare normalized header names against the exact allowed set. Reject
  duplicates after case folding, invalid values, control characters, cookies,
  bearer headers, browser-controlled transport headers and unapproved
  provider extensions. Require all binding-mandated headers. Keep approved
  values byte-compatible with the signer. The browser supplies Host and
  content length. Never let the actor choose a header, object key or URL.
- Keep private descriptors in a dedicated, bounded, non-observable table.
  Give the shell an ephemeral dispatch instruction bound to its exact
  descriptor and file slot. Clear the descriptor on consumption or revocation.
  No secrets in errors, developer traces, performance exports, crash reports,
  replay, postMessage payloads to actors or normal command history. Review
  server access logging separately. The browser, hosting page, service worker
  and network inspection tools remain part of the host trust boundary.

### Browser data plane

In a separate compiler-imported JavaScript asset, issue a browser Fetch PUT
with the original File as body. Use CORS, omitted credentials, redirect mode
`error`, no referrer, no store, no keepalive and one abort signal per attempt.
Do not construct multipart data, base64, a whole-file buffer, or an arbitrary
fetch proxy. Explicitly set the agreed content type, including for files with
empty browser MIME metadata. Require a preapproved cross-origin storage
endpoint and the narrow matching CSP `connect-src` entry. Do not expand CSP
dynamically. Reject unsupported host modes before opening the picker.

Map only approved success statuses to a receipt. Discard and cancel response
bodies without reading arbitrary XML, HTML or provider error text into actor
state. Return coarse status and the correlation ID. A physical dispatch is
irreversible even if a later render fails. Fetch redirect handling and
credential behavior are specified in [RequestInit](https://developer.mozilla.org/en-US/docs/Web/API/RequestInit).
Use phase progress for v1. Never invent byte progress from request start or
completion. A future transport with byte progress must retain the same
destination, cancellation and disclosure restrictions.

## T4 · S3 reference binding

- Use an AWS SDK server-side presigner for **PutObject** with an exact
  regional endpoint, unique server-generated staging key and short lifetime.
  Keep AWS credentials on the server. Scope the signing principal to the
  intended staging prefix and minimum needed operations. Keep objects private.
  Use separate verification and cleanup authority. Return the exact URL and
  required request headers to the private adapter. Match the signed content
  type as described in [AWS's PUT example](https://docs.aws.amazon.com/AmazonS3/latest/userguide/PresignedUrlUploadObject.html).
- For the A1 binding, sign and require `If-None-Match: *` to prevent replacement
  of an existing staging key. Treat 409/412 as reconciliation cases. Include
  the header in bucket CORS. See [PutObject](https://docs.aws.amazon.com/AmazonS3/latest/API/API_PutObject.html).
  If the SDK selects additional checksum headers, configure an explicitly
  supported signing profile or fail binding setup. Never drop signed headers.
  Do not assume the browser can supply arbitrary AWS headers.
- Allow the application origin, PUT and the required request headers in
  [bucket CORS](https://docs.aws.amazon.com/AmazonS3/latest/userguide/cors.html).
  No requirement to expose response headers for v1. Use the final regional
  URL to avoid redirects. CORS does not confer server authorization.
- A presigned URL is a reusable bearer credential until expiry or earlier
  credential invalidation. Single dispatch applies to the Wodget grant only.
  Cancellation cannot revoke an issued URL by itself. See [AWS presigned
  URL behavior](https://docs.aws.amazon.com/AmazonS3/latest/userguide/using-presigned-url.html).
  A browser-side size limit cannot guarantee a storage-side limit to another
  URL holder. Enforce service quotas and verify actual size on confirmation.
  Require a storage-enforced admission mechanism if pre-storage hard limits
  are mandatory for a deployment.
- Confirm against the reserved bucket and key, observed length, expected
  policy, ownership and optional checksum. Validate actual content, scan
  where required and quarantine failures before granting reads. A MIME label
  or ETag alone cannot establish file safety or content identity. Bind the
  published attachment to an immutable verified version or copy it to a
  protected final key before publication. Prevent a replacement between
  verification and publication. Never trust a client-supplied object path.
  Clean stale and late-arriving staged objects, including after abandonment.

## T5 · Execution, cancellation and recovery

Apply [mandatory recovery](t1-transfer-lifecycle.md#2-action-segments-and-mandatory-recovery)
on every segment failure, including failure after earlier commits. The host
owns terminal evidence, pending cleanup and the remount fallback.

Use one Rust decision core over explicit state and typed inputs. A transition
returns the next state, a bounded public event and at most one authorized host
command. Clock readings, file metadata, browser replies, acknowledgements and
provider outcomes are inputs. Perform no IO inside the transition. Revalidate
the owner, generation, attempt, policy revision and expected predecessor before
accepting a reply. Keep the durable server reservation separate from local
file and attempt lifetimes.

| State or transition | Required decision and observable outcome |
| --- | --- |
| Empty → picking → selected | Live gesture only. Reject a second picker while busy. Emit one terminal selection outcome. No network. |
| Selected → preparing → ready | Validate file, actor and quotas. On a definite refusal return a bounded error. A lost preparation reply requires lookup by request ID. |
| Ready → reserved | Permit only the approved operation and the exact bound file. Atomically exclude competing sends. Hold the effect until its transaction commits. |
| Reserved → dispatch issued | On the matching commit, recheck expiry, liveness and quotas. Consume the grant and charge bytes before releasing one command. Duplicate acknowledgements do nothing. |
| Reserved → refused | On rejected frame, expiry, revoked owner or cancellation before command release, discard the command and grant. No PUT. Release concurrency. |
| Dispatch issued → uploaded | Only a matching accepted storage response permits a receipt. Consume it through idempotent confirmation. |
| Uploaded → confirming → attached | Render success only after server publication. A lost confirmation reply requires status lookup or the same idempotent confirmation. No second PUT. |
| Dispatch issued → unknown | On timeout, abort, connection loss, blocked response, ambiguous status or host failure, report `Unknown` with a safe reconciliation receipt. Never automatically reissue the PUT. |
| Any state → retired | Invalidate local references, remove listeners, abort active work and erase private entries. After possible dispatch preserve the server reconciliation path. Ignore stale replies. |

**Retry semantics.** A definite pre-dispatch refusal may offer a new explicit
attempt. Once a command has been released, only evidence of non-dispatch can
downgrade uncertainty to a local failure. A failed preflight and a lost
response can be indistinguishable to the actor. Treat both conservatively.
A single negative status read while a request could still finish is insufficient
to retry. Require server-side fencing of the old reservation, a new key and
a fresh grant before a replacement transfer. Public outcomes use existing
settled semantics. Reserve `Cancelled` for definite cancellation before any
ambiguous write. Do not roll back external state during DOM rollback.

**Progress and cancellation.** Use the separate preparation, send and
confirmation awaits for visible phases. Correlate cancel by public ID and
verified owner. Provide a separate cancel action that can run while send is
suspended. A stale cancel cannot abort a later attempt. Handle receipt versus
cancel races with one terminal local outcome. Release concurrency exactly
once on completion or bounded teardown. Remount never resumes an in-flight
command. A new user session cannot access the old user's pending upload.

**Diagnostics.** Use stable, bounded codes for unsupported profile, missing
grant, invalid metadata, quota, busy, stale resource, expiry, disallowed
destination, denial, IO failure and unknown completion. Map into the existing
problem and retry vocabulary where possible. Include only the phase, safe
code, authorized correlation ID and permitted retry action. Do not attach the
raw exception, URL, headers, object key or file bytes.

## T6 · Integration and evidence

### Implementation sequence

| Area | Proposed work and check |
| --- | --- |
| Front end | Update [types](../src/language/ast.rs), parser, formatter, module aliases, resolver, checker and recovering diagnostics together. Extend the catalog only for new callable syntax. Admit closed signatures and transitive locality. Round-trip positive and rejected examples. |
| Flow | In [flow analysis](../src/flow_contract/analysis.rs) model selection, name, size, media type, cardinality, content and status separately. Carry original file provenance through aliases, selection by index, filtering and branches. Treat preparation metadata, body dispatch, confirm/status IDs and local save as distinct sinks. Include control dependencies on choice of file, parent, destination binding, timing of release and cancellation. Reject unsupported analysis. |
| Authority and transport | Extend [adapter admission](../src/backends/web/host_adapters.rs), [provider plans](../src/providers/neutral/plans.rs), approvals and generated CSP with a closed transfer family. Account for each route and destination in the manifest. Require explicit operator approval and deny unrecognized features before IO. |
| WIR and actor | Update [WIR emission](../src/backends/wasm/ir_encode.rs), [decoding](../crates/actor-wasm-runtime/src/ir_bin.rs), actor VM and private host reply channel. Check shared programs and slices. Reject handles in ordinary event JSON, wire values, stores and hydration state. Preserve unmodified app encodings when unused. |
| Broker | Implement the decision core in a small reusable Rust module or crate. Integrate [host session](../crates/fetch-broker-wasm/src/host_session.rs), [host effects](../crates/fetch-broker-wasm/src/host_effects.rs), transport and teardown. Separate secret storage from actor-visible receipts. Require a matching staged acknowledgement for each network release. |
| Browser | Add opt-in, standalone assets under the [shell](../src/backends/wasm/dom_shell/assets) and web target for native picker, File retention, direct Fetch, abort and export. Keep provider-specific signing and deterministic admission out of JS. Measure code size, memory and unused-feature costs. |
| Tooling | Update CLI diagnostics, LSP completion and hover, MCP schemas, policy examples and guide. Show data disclosure and effect grants in review output. Exclude live values, signed descriptors and local paths from all tooling and report fixtures. |
| Release | Version affected source, policy, provider, WIR, host and runtime formats independently. Allocate required features after compatibility review. Check runtime digests and rollback as a whole bundle. Update the boundary inventory, contracts, systems registry, flow ledger, runtime-source inventory and adapter tests when implementation changes the boundary. |

**Backend rules.** Use one set of deterministic decisions for 6C, immediate,
shared VM and Web/SES. For Web/SES, bind the Rust decision core through a
minimal opt-in WASM module outside the compartment, with private wrappers and
an explicit CSP and runtime requirement for transfer apps. Evaluate that
deployment cost at R1. Preserve the existing Web/SES deployment path for
apps without transfers. No permissive JavaScript fallback. Shared VM must
retain checks per actor even though the memory is shared. Immediate and web
dispatch only after the equivalent committed action boundary. No mixed
runtime pairs. Static output may show the inert initial UI. Streaming SSR
must omit file state and private grants, perform no transfer operations and
reject gesture replay. Explicitly diagnose static-only execution of a
transfer app and unsupported profiles. Keep the [B workstream](language-stability-plan.md#b-6c-portability-and-backend-retention)
and its separate retirement decisions intact.

### Acceptance suite

Implement with Rust test drivers and synthetic local data. Use a fixture
directory under `fixtures/language/transfers/`, compiler integration tests,
decision-core unit tests, the existing browser drivers and the SSR language
matrix. Use a storage-side recorder for physical request counts, independent
of host-reported completion. Compare sanitized trace, server state, actor
state, DOM, remaining live resources and the next successful operation.
Each denial must assert the absence of the forbidden effect.

| Case | Required evidence |
| --- | --- |
| A1 | Both provider bindings pass the direct signed PUT journey above. One confirmed attachment, correct bytes, no private payload in public channels. |
| A2 · Selection | Empty and multiple selection, same-file reselect, keyboard and focus, native cancel, explicit reset, invalid metadata, exact limits and plus one. Untrusted activation and replay open no picker. |
| A3 · Authority | Missing independent permission for every operation, user-name collisions, wrong actor or session, forged or stale handle, copied and released reference, swapped grant/file, changed parent, unauthorized status and provider attempt to inject a handle. |
| A4 · Transport | Invalid URL or prefix, unexpected origin, redirect, mismatched headers, malformed response, duplicate keys, expiry before and after reserve, CORS failure, 409/412 and denied storage. Check zero requests to a redirect target. |
| A5 · Ordering | Two concurrent sends of one grant, two files with the same name, simultaneous cancel and completion, rejected or duplicate frame acknowledgement, partial render, stale progress, logout and disposal. Count at most one physical PUT per grant. |
| A6 · Reconciliation | Lose each control reply separately. Commit the object and drop its response. Preserve unknown status, reconcile after reload, repeat confirmation, abandon and reauthorize. No duplicate publication or automatic replay. |
| A7 · Flow and disclosure | Deny unauthorized metadata, content and control paths, including a branch on a secret choosing a file. Exercise generic wrappers, lists and nested record serialization. Check redaction using unique synthetic sentinels. |
| A8 · Compatibility | Run current apps with no new authority, legacy name resolution, formatter, CLI/LSP/MCP parity, old and mixed runtime rejection, pinned rollback and no transfer-specific payload or CSP expansion for non-users. |
| A9 · Local read and save | Exercise T7 exact limits, invalid encoding, refusal, stale references, gesture loss, cleanup and successful round-trip of a synthetic text export. Observe zero network requests. |

Run the applicable cases on each retained backend for fresh mounts and on
each WASM backend for streaming SSR and hydration. Exercise the actual
shipping browser configurations. Track Safari, Firefox and Opera under B3
with explicit pending evidence until available. Missing shipping coverage
blocks the affected configuration. Record unsupported combinations with a
checked diagnostic. A skipped test never counts as a pass.

## T7 · Independently authorized local operations

- **Read.** Require a live reference and a dedicated read grant. Admit
  a bounded named-text output and an explicit byte ceiling. Read only after
  checking file size, enforce a cumulative byte limit while reading and use
  strict UTF-8 decoding. Reject malformed input, truncation and named-text
  byte or UTF-16 excess. Specify preservation of line endings and removal
  of a single leading UTF-8 BOM. Return no partial text on rejection. Charge
  content flow at the read boundary and propagate it to subsequent sinks.
- **Save.** Start with an explicit user-activated download of bounded
  application text encoded as UTF-8 plain text. Enforce a safe basename,
  fixed text extension and media type. Reject separators, control characters,
  reserved names and unsafe extensions. Create the Blob and temporary download
  element inside the host. Bound outstanding object URLs and revoke them
  after the browser has consumed the request or on teardown. Report only
  `requested`. Browser completion and filesystem location remain unknown.
- **Deferred.** No exposed byte arrays, arbitrary local paths, persistent
  file handles, recursive directories, clipboard files, background jobs,
  arbitrary remote URL downloads, multipart or resumable transfers. Add these through
  separately reviewed adapters and budgets. Parsing CSV, Markdown or other
  formats belongs to explicitly selected libraries or confined capabilities.

## T8 · Open and download

Use the existing [external link pattern](../examples/p6-workspace.wodget)
and [host approval](../examples/p6-workspace-policy.json) for documents
already published by the service. This path needs no grammar extension.
T7 covers local exports. T8 covers navigation to a server-managed document.
Selection, successful PUT and possession of a receipt confer no read access.

The following fragments illustrate the existing syntax. Declare the operation
at app scope, add `uses open_document;` to the actor and place the links
in its view. The authorized document listing supplies the two HTTPS links
for a particular published revision. Both links contain only non-secret
identifiers. Render each control only when its action is available.

```text
record Empty {}
capability open_document mutation(text) -> Empty;

<a external:open_document={document.view_url}>Open PDF in a new tab</a>
<a external:open_document={document.download_url}>Download original</a>
```

```json
{
  "providers": {
    "open_document": {
      "transport": "host",
      "adapter": "external_open",
      "configuration": { "hosts": ["documents.example.invalid"] }
    }
  }
}
```

This is a provider fragment. The runnable example must also declare the
operation schema, actor grant and flow policy. Keep the existing
[link admission](../src/backends/web/navigation.rs) and navigation guard.
Use an exact dedicated HTTPS host with no open redirects. Host approval
only restricts the destination host. The server checks the requested action,
principal and revision even when someone directly edits or copies a link.
Do not put a presigned GET, session token or upload grant in a link, model,
page source or navigation history. Never reuse the PUT URL for viewing.

| Published representation | Default action |
| --- | --- |
| Validated PDF | Offer native inline viewing and a new-tab link. Offer an authorized download where permitted. |
| Approved raster image or plain text | Serve the verified media type inline in a separate tab. |
| Office document | Offer a reviewed server-generated PDF rendition when present. Label it as a preview and bind it to the source revision. Otherwise offer the authorized original for download. |
| Markdown or CSV | Use a separately admitted renderer, text view or download. |
| Active, unknown or unsupported format | No inline content. Offer a policy-approved attachment download only when safe, otherwise show an unavailable state. |

No automatic forwarding to third-party document viewers. A browser can
download a PDF instead of showing it, depending on its settings. Keep the
fallback controls visible and label new-tab behavior. A successful open
request does not establish that the user read, printed or saved a document.
See [browser PDF support](https://developer.mozilla.org/en-US/docs/Web/API/Navigator/pdfViewerEnabled)
and [Content-Disposition](https://developer.mozilla.org/en-US/docs/Web/HTTP/Reference/Headers/Content-Disposition).

## T9 · Authenticated document delivery

Extend the A1 Rust service and storage fixture with a read-only document
origin separate from the app origin. Use the same immutable attachment
record created by confirmation. Source an approved PDF rendition separately
when the original is another format. Require a verified relationship between
the parent, original revision and rendition. Never resolve an implicit
“latest” during a review.

| Route on the document origin | Response |
| --- | --- |
| `GET /v1/documents/{id}/revisions/{revision}/view` | Approved inline representation for top-level navigation |
| `GET /v1/documents/{id}/revisions/{revision}/download` | Authorized original with attachment disposition |
| `GET /v1/documents/{id}/revisions/{revision}/preview.pdf` | Only a validated PDF for the pinned revision, with the T10 embedding policy |

1. Authenticate every request, including HEAD, retries, conditional requests
   and byte ranges. Use a document-service session that works for the
   deployment's navigation and framing contexts. The reference deployment
   uses distinct same-site HTTPS origins with a document-host-only secure,
   HttpOnly session. Establish it through an authorized top-level sign-in.
   Browser navigation cannot depend on a custom actor-provided auth header.
   If session policy blocks framing, fall back to explicit navigation.
2. Authorize tenant, principal, parent, attachment, revision, representation
   and requested action on the server. Resolve the immutable storage key and
   version from trusted records. Deny staged, quarantined, deleted, revoked
   or mismatched documents before reading bytes or disclosing size. A public
   ID cannot authorize access. Reject arbitrary paths, query overrides and
   redirects. Do not render a login page or HTML error inside the preview.
3. Stream the selected version from storage using server-held read authority.
   Keep the bucket private. The reference service proxies the bytes and
   response headers so the browser viewer never needs S3 credentials.
   Bound object and rendition size, open streams, request rate, range work
   and idle lifetime per principal. Stop upstream reads on disconnect.
   Keep file bodies outside Wodget state, JS buffers, WASM and SSR snapshots.
4. Return a verified Content-Type, safe Content-Disposition filename,
   Content-Length, `X-Content-Type-Options: nosniff`,
   `Referrer-Policy: no-referrer` and `Cache-Control: private, no-store`
   for private documents.
   Serve previews as `application/pdf` with `inline`. Serve downloads as
   `attachment`. Use a stable validator specific to the immutable
   representation. Disable response transformations that change byte offsets.
5. Support HEAD without a body, full GET with 200 and single byte ranges
   with 206, exact Content-Range and corresponding length. Advertise
   `Accept-Ranges: bytes`. Return 416 with `Content-Range: bytes */N`
   for an unsatisfiable range after authorization. Implement If-Range
   consistently. Ignore unsupported multi-range requests and send a bounded
   full response where permitted. Never combine versions across range reads.
   Test prefix, suffix, open-ended and final-byte ranges. See
   [HTTP range requests](https://developer.mozilla.org/en-US/docs/Web/HTTP/Guides/Range_requests)
   and [S3 GetObject](https://docs.aws.amazon.com/AmazonS3/latest/API/API_GetObject.html).

A document delivered to a browser can be retained, copied or printed by
the user. Separate download permissions govern the original-file endpoint.
They cannot disable native viewer controls or revoke bytes already delivered.
For a restricted review, publish only an approved redacted rendition or
deny preview entirely.

## T10 · Embedded PDF review

### Split-screen workflow

Build a runnable review example using the existing
[typed host view pattern](../examples/document-editor/app.wodget).
After A1 confirmation, the user selects a published revision and chooses
“Preview PDF”. Render the browser viewer on the left and an editable
review form on the right. Keep fields, validation, draft state and explicit
save or approve actions in the actor. The viewer needs no knowledge of
review actions. Use scoped styles for layout. At narrow widths or high zoom,
stack the panes or switch between them without dropping edits. Keep external
view, authorized download and close controls outside the frame.

Illustrative fragments for the proposed adapter follow. Use the existing
`view`, `uses` and `<host>` forms. The actor grants and policy bind
`preview_document` separately from `open_document`.

```text
record PreviewInput { id: text; revision: text; }
type PreviewState = enum { values: ["requested", "unavailable"]; };
record PreviewEvent { state: PreviewState; }
capability preview_document view(PreviewInput) -> PreviewEvent;

{#if preview_open}
  <host capability="preview_document"
        value={PreviewInput { id: document.id, revision: document.revision }}
        on:event={preview_changed(event)}
        aria-label="PDF document under review"></host>
{/if}
```

This proposed binding is a fragment of the provider configuration.

```json
{
  "providers": {
    "preview_document": {
      "transport": "host",
      "adapter": "document_preview",
      "configuration": {
        "version": 1,
        "origin": "https://documents.example.invalid",
        "route": "revision_pdf_v1",
        "max_live_views": 1
      }
    }
  }
}
```

The installer approves the exact dedicated origin, fixed route identifier,
allowed parent origins and finite per-actor and mount limits. The reference
profile permits one live viewer per actor. The actor supplies only two
opaque public identifiers. Require 1–128 ASCII letters, digits, hyphens
or underscores for each. Construct the T9 preview path from those segments
inside the trusted implementation. Reject unknown fields, unsafe identifiers,
arbitrary URLs, HTML, inline PDF bytes, storage keys, fragments and query
parameters. Do not accept a file reference or an upload grant here.
No new general frame, object or embed syntax enters the language.

### Admission, rendering and teardown

1. Add the closed adapter to the existing host vocabulary, exact view schema
   checks in [host admission](../src/backends/web/host_adapters.rs) and
   [typed host views](../src/language/views.rs). Specify its focus, modality,
   event and browser effects. Add flow sinks for document identity, revision,
   visibility, selection and request timing. Require an approved view grant
   even when the actor has upload, read or external navigation authority.
2. Use the existing host-view IR and `OP_SYNC_HOST` path. Extend
   [broker view checks](../crates/fetch-broker-wasm/src/host_wire/views.rs)
   and [host mounting](../src/backends/wasm/dom_shell/assets/core/mount_host_view_open.mjs).
   Keep identity, URL construction, quotas, ownership and release decisions
   in Rust. Reuse the T6 bridge on Web/SES. Add opt-in compiler-imported
   assets for native frame creation, update, focus handling and disposal.
   Reject mismatched runtime versions and missing factories explicitly.
3. Render an inert, labelled placeholder on the server. No preview URL,
   preload, frame creation or document fetch during SSR, replay, rejected
   frames or provisional 6C updates. Require live hydration, a committed
   actor request and matching host acknowledgement before assigning the
   frame source. Enforce equivalent commit ordering on other backends.
4. Create one adapter-owned, titled frame under the admitted host node.
   Pin identity to mount generation, actor, node, document and revision.
   Preserve the frame across unrelated form edits so page position and
   zoom survive. Replacing a revision retires the old view before the next
   navigation. Bound live instances and replacements. On close, revocation
   notification, actor disposal or logout, remove the frame, detach listeners,
   release reservations and discard stale callbacks. No direct viewer DOM
   access, script bridge, arbitrary postMessage or automatic upload behavior.
5. Expose only `requested` on committed navigation and `unavailable` for
   locally observable refusal or missing support. Do not depend on frame
   events for cross-origin HTTP status, render success, reading progress or
   user decisions. [Frame load can fire on failure](https://developer.mozilla.org/en-US/docs/Web/HTML/Reference/Elements/iframe#error_and_load_event_behavior).
   Keep an explicit escape path even if the browser shows a blank viewer.
   No fallback opens another tab or initiates a download automatically.
6. Key the draft by parent and document revision. Preserve it on preview
   failure, close and fallback. Warn before discarding unsaved changes on
   selection change. Require fresh server authorization and an expected
   revision on save or approval. A stale draft must never approve another
   version. The host view cannot issue approval or mark a review complete.

### Browser containment

Allow the exact document origin in `frame-src` only for approved preview
bundles. Keep `object-src 'none'`, existing app framing protections and
all other defaults. Reconcile the generated web and WASM envelopes, SSR
headers, deployment middleware and preview tooling so every enforced CSP
agrees. Set an HTTP `frame-ancestors` allowlist on the PDF preview response
for the approved embedding chain. Deny framing on other document routes.
Check for conflicting framing headers. See
[frame-ancestors](https://developer.mozilla.org/en-US/docs/Web/HTTP/Reference/Headers/Content-Security-Policy/frame-ancestors).

Use a dedicated cross-origin PDF-only preview route, no delegated device
permissions, a no-referrer frame policy and a fixed, reviewed frame policy.
Test actual viewer compatibility with that policy. Never relax sandbox or
CSP settings dynamically to make a viewer load. If a deployment cannot run
the native viewer under its approved restrictions, expose T8 controls instead.
The trusted service must constrain content and redirects because the shell
cannot inspect cross-origin response bytes. Keep browser PDF parsing,
viewer controls and physical navigation outside claims about the Rust core.

## T11 · Document viewing qualification

Extend the T6 suite with local synthetic documents, a second HTTPS origin,
the authenticated T9 service and a multi-page PDF containing distinguishable
page markers. Record transfer and delivery separately. A viewer may issue
several legitimate range requests for one committed navigation.

| Case | Required evidence |
| --- | --- |
| A10 · External viewing | Exercise permitted and denied hosts, exact view and download routes, new-tab isolation, blocked navigation and unavailable viewer fallback. Check PDF, plain text, image, Office rendition, original-only and prohibited content. No bearer URL in public state. |
| A11 · Delivery | Validate bytes against the confirmed S3-compatible object and version. Exercise HEAD, 200, 206, 416, validators, invalid IDs, wrong parent, expired session, revoked access between ranges and quarantined content. Record no unauthorized storage reads. |
| A12 · Split-screen review | Open the confirmed PDF in the embedded viewer, visibly check page markers and navigate to a later page. Edit the adjacent form without reloading the viewer. Save against the expected revision. Switch revisions and reject stale approval. Close and reopen, test a failed preview and preserve the draft through fallback. |
| A13 · Isolation and accessibility | Deny missing grants, arbitrary frame markup, forged IDs, hostile origins, redirects and stale view events. Check no early or duplicate navigation on hydration, rejection and rollback. Exercise cleanup, tab order, focus return, keyboard escape, screen-reader labels, zoom, reflow and narrow layouts. |

Run fresh Web/SES and shared, immediate and staged WASM mounts, plus
streaming SSR and hydration where supported. Pair server request traces
with browser observations. Check initial focus, entry into and exit from
the viewer using the keyboard, a reachable close control and focus return
to the initiating control. Do not rely on the parent catching keystrokes
inside a cross-origin frame. For native viewer content beyond automation,
record scoped human evidence with browser, OS, profile, PDF fixture, page
markers, actions and result. Record assistive technology and settings used.
Keep private document content out of captured evidence.

R2 requires a working embedded split-screen journey in a named shipping
configuration. Qualify every configuration claiming embedded support with
A12. Record a tested T8 fallback and its limitation for every declared
fallback-only configuration. A placeholder, successful HTTP response, frame
load event or external tab alone cannot pass embedded acceptance. Track
real Safari, Firefox and Opera independently under B3. Do not infer their
support from another browser engine or retire any backend through T11.

## R2 exit checks

- [ ] R1 records the source spelling, exact schemas and version numbers,
  grants, per-actor and aggregate budgets, backend and CSP requirements,
  trust assumptions and the scope of T7–T11. The guide includes runnable
  upload-only, local read and save, external viewing and embedded review
  examples with their minimum separate grants.
- [ ] T1–T11 are implemented. A1 runs first end to end. A1–A9 pass in the
  release conformance job on shipping configurations with no transfer
  exceptions. Run automated A10–A13 checks in release CI and attach T11
  viewer and accessibility observations for each supported configuration.
  Record revision, OS/browser/driver, SDK and local service versions, pinned
  bundle identities and sanitized observations.
- [ ] A12 demonstrates actual embedded PDF review with editable fields.
  Publish the embedded and fallback-only matrix with A10–A13 evidence.
  Confirm that apps without preview retain their existing CSP and runtime
  payload. Test a view-only app without any upload or local-file grants.
- [ ] Rerun formatting, strict Clippy, registry checks, focused Rust tests,
  editor and MCP tests, explicit browser suites, migration and rollback.
  Publish the supported matrix and record external provider qualification
  separately. Review disabled-feature overhead and large-file memory use.
- [ ] S1 records the new authority and flow decisions. S2 identifies the
  executable checks for ownership, grant consumption, quotas, destination
  confinement, cancellation, publication, preview admission and disposal.
  Document unproved host, PDF viewer, document-service,
  browser, clock, service-worker, issuer, storage and server assumptions.
  This is C1 test evidence only. Any future proof work follows the existing
  authorization and registration process.
