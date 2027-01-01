# File and binary transfer implementation spec

**Status** — [T1–T7](language-stability-plan.md#t-file-and-binary-transfer)
define language and runtime work. Provider integrations and the
[Wodget reference application](document-reference-application.md) supply
release evidence. T1.1a and the [T1.2 design checker](t1-transfer-review.md)
are non-emitting. T1.3 adds the [deterministic decision core](t1-transfer-lifecycle.md#rust-decision-interface).
T1.4 executes the [reviewed transfer profile](t1-runtime-handshake.md)
with synthetic facts. [T2](t2-selection.md) adds native file selection and
release to that opt-in profile. [T3](t3-transport.md) adds separately
approved upload bindings. [T4](t4-provider-interchange.md) exercises those
bindings against local providers. [T5–T7](t5-t7-transfer.md) add effect
recovery, conformance evidence and separately approved read and save.
Shipping authorization, release versions and B3 browser coverage remain pending.
The [local review application](d3-viewer-prototype.md) exercises D1–D4 separately.

## T1 · Surface and authority

[Architecture](t1-file-transfer-design.md) and [transition tables](t1-transfer-lifecycle.md)
define the reusable contract. Authors declare ordinary typed capabilities.
For example, the [minimal trial](t1-upload.wodget.txt) uses two mutations.

```text
record PickOptions { multiple:bool; }
record SelectedFile { file:local::file; name:text; size:number; media_type:text; }
record UploadRequest { file:local::file; document_id:text; }
record UploadResult { id:text; }
capability choose_file mutation(PickOptions) -> SelectedFile;
capability upload_document mutation(UploadRequest) -> UploadResult;
```

The application chooses names and business fields. The picker binds one
result or an ordered list, with exact approved metadata paths. A single
picker rejects a request for multiple files. Only the activation result
handler receives the compiler-supplied outcome. Upload uses a separate
explicit settled invocation with one file at its admitted input path and
a portable success result. Neither mutation requires a status, confirmation,
release or history operation to exist in source. A binding can supply a
separate explicit release port. Every mount must support revocation and
cleanup even without that port. Apps needing other workflow steps may
declare ordinary portable operations independently.

### Local values and lifetime

- Add the local file type to the checker, typed IR and actor runtime.
  Use the existing [reference machinery](../src/runtime/reference_registry.rs)
  as a design precedent. Keep separate kinds and registries from DOM references.
  Only admitted picker delivery may create a file reference.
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

Intersect the authored authority, installed provider binding and independent
operator approval before issuing any command. Check each step again on use.
Apply the [two accounting ledgers](t1-file-transfer-design.md#accounting-contract).
Require closed schemas, finite positive limits, checked integer arithmetic
and a bounded deadline. No ambient network or filesystem access. Authorize
selection, upload, local read and export independently. Exercise the
[offline profiles](t1-local.example.json) with zero network requests.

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
4. Deliver an ordered, all-or-nothing selection with fresh private identities.
   Check the transitive automatic effects of every handler outcome before
   admitting the picker. If stable row IDs are projected, resolve them against the current selection. On native cancel return
   `Cancelled` and keep the previous selection. A missing terminal event must
   have a bounded recovery path. Provide a visible cancel/reset affordance.
   Restore focus, clear the input so the same file can be selected again and
   remove listeners. Where reliable detection is unavailable, expose a
   documented pending state with explicit dismissal and expiry.
5. Keep candidate handles provisional until their delivery commits. Release
   them if the actor rejects or the frame rolls back. Retire the old selection
   only on a committed replacement or explicit release. Check peak retained
   bytes during replacement. Reject a replacement that exceeds the budget.
6. In the acceptance app show a labelled button, file requirements, selected names and sizes,
   individual remove controls and accessible status. Provide keyboard access,
   visible focus, an announced error associated with the control and a way
   to retry. Announce committed phase changes once. Reuse the C2 live-region
   and hydration tests. Keep filenames out of automatic telemetry.


## T3 · Capability-mediated binary transport

Compile each approved binding into a finite sequence of typed effects.
The public upload invocation can bind to a single HTTP body dispatch or a
bounded delegated protocol. Each step declares its prerequisites, destination,
method, credentials, allowed metadata, body source, reply projection, deadline,
budget and terminal mapping. Reject undeclared transitions. Use ordinary
mediated controls for portable requests. Permit the original File body only
on a declared binary step. No dynamic actor-chosen URL or extra adapter IO.
V1 allows at most one body dispatch per invocation. A new invocation requires
a new explicit action and full admission.

### Browser data plane

Issue a mediated Fetch with the original File and the exact approved method,
origin, route and header set from a compiler-imported asset. Use redirect
mode `error`, no referrer, no store, no keepalive and a single attempt-bound
abort signal. Explicitly approve any credentials needed by a direct service.
For delegated storage require CORS and omitted credentials. Never copy an
application authorization header to storage. Reject unsupported configurations
before activation. Derive CSP from reviewed destinations at build time.

For direct HTTP decode only an approved bounded result. For delegated PUT
discard the storage body without exposing provider errors and validate
success against the approved status set before advancing. Do not construct
base64, whole-file buffers, multipart data or a general fetch proxy.
Transport success establishes only that step's result.

## T4 · Provider interchange

See [the isolated provider suite](t4-provider-interchange.md) for the
reproduction commands, pinned implementations and limits of this evidence.

Run the [two-capability app](t1-upload.wodget.txt) unchanged against two
synthetic local bindings. Neither requires the D1 business operations.
Bind `UploadRequest.file` to the sole body source. Bind `document_id` to
an approved application route argument. Never disclose it to storage.
The direct HTTP endpoint takes the body and approved portable fields and
returns a typed result. The delegated binding uses an approved application
route, a single storage PUT and a completion route. Compare the compiled
disclosure report with independent request recorders at every origin. The
same public result must be obtainable with both. Remove each permission or
destination individually and require rejection before the first request.
Repeat the signed storage run with the alternate signer in
[A1](document-reference-application.md#a1--direct-upload-to-a-presigned-s3-url).
The following descriptor applies only inside that delegated binding.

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


## T5 · Execution, cancellation and recovery

Implement [resource and effect transitions](t1-transfer-lifecycle.md)
across all backends. Distinguish definite refusal, definite cancellation,
success and uncertain external effects. A failed view cannot authorize
replay or erase the last terminal observation. Internal grants are private.
Use the existing settled outcome form with only approved correlation data.
Applications may supply recovery actions. The [D1 reconciliation example](document-reference-application.md#durable-service-state-and-reconciliation)
illustrates one service contract. The broker has no concept of attachment,
publication, retry fencing, parent history or progress messaging.

## T6 · Integration and evidence

### Implementation sequence

| Area | Proposed work and check |
| --- | --- |
| Front end | Update [types](../src/language/ast.rs), parser, formatter, module aliases, resolver, checker and recovering diagnostics together. Extend the catalog only for new callable syntax. Admit closed signatures and transitive locality. Round-trip positive and rejected examples. |
| Flow | In [flow analysis](../src/flow_contract/analysis.rs) model selection, name, size, media type, cardinality, content and status separately. Carry original file provenance through aliases, selection by index, filtering and branches. Treat per-step metadata, body dispatch, correlation IDs and local save as distinct sinks. Include control dependencies on choice of file, domain inputs, destination binding, timing of release and cancellation. Reject unsupported analysis. |
| Authority and transport | Extend [adapter admission](../src/backends/web/host_adapters.rs), [provider plans](../src/providers/neutral/plans.rs), approvals and generated CSP with a closed transfer family. Account for each route and destination in the manifest. Require explicit operator approval and deny unrecognized features before IO. |
| WIR and actor | Update [WIR emission](../src/backends/wasm/ir_encode.rs), [decoding](../crates/actor-wasm-runtime/src/ir_bin.rs), actor VM and private host reply channel. Check shared programs and slices. Reject handles in ordinary event JSON, wire values, stores and hydration state. Preserve unmodified app encodings when unused. |
| Broker | Implement the decision core in a small reusable Rust module or crate. Integrate [host session](../crates/fetch-broker-wasm/src/host_session.rs), [host effects](../crates/fetch-broker-wasm/src/host_effects.rs), transport and teardown. Separate secret storage from actor-visible receipts. Require a committed invocation and unique authorized step tickets for every release. |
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
| A1 | T4 direct and delegated bindings run the same source. Verify exact bytes, per-step disclosure and zero private data in public channels. D1 separately checks attachment publication. |
| A2 · Selection | Empty and multiple selection, same-file reselect, keyboard and focus, native cancel, explicit reset, invalid metadata, exact limits and plus one. Untrusted activation and replay open no picker. |
| A3 · Authority | Missing independent permission for every operation, user-name collisions, wrong actor or session, forged or stale handle, copied and released reference, swapped private grant/file, changed request context, unauthorized step and provider attempt to inject a handle. |
| A4 · Transport | Invalid URL or prefix, unexpected origin, redirect, mismatched headers, malformed response, duplicate keys, expiry before and after reserve, CORS failure, 409/412 and denied storage. Check zero requests to a redirect target. |
| A5 · Ordering | Two concurrent sends of one grant, two files with the same name, simultaneous cancel and completion, rejected or duplicate frame acknowledgement, partial render, stale progress, logout and disposal. Count at most one physical PUT per grant. |
| A6 · Uncertainty | Drop each step reply in turn. Check certainty, single settlement, no automatic replay and cleanup. Exercise the additional durable recovery traces in D1 separately. |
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


## R2 exit checks

- [ ] R1 records reusable T1–T7 source and effect rules, proposed versions,
  budgets, backend support and trust assumptions. Record provider plans and
  the minimum host adapter work needed by D3 separately.
- [ ] Implement T1–T7 and pass A1–A9 for shipping configurations. Show a
  minimal upload-only app, a deployment with no network authority and both
  provider strategies. Keep domain-specific schemas out of the standard API.
- [ ] **Demonstrate the working Wodget split-screen app before freezing.**
  Run [D4 and A10–A13](document-reference-application.md#d4--document-viewing-qualification).
  A12 must show actual PDF pages, navigation, editing alongside the document,
  revision-aware save and preservation of drafts on fallback in a named
  shipping configuration. Verify every claimed embedded configuration.
  Record browser, OS, fixture, pinned bundle, service and accessibility
  observations. A fallback-only deployment cannot supply the embedded pass.
  Verify unchanged CSP and payload for apps without preview and exercise a
  view-only app with no upload or local-file authority.
- [ ] Run formatting, strict Clippy, registry checks, focused Rust tests,
  editor and MCP tests, explicit browser suites, migration and rollback.
  Record deployment scope, disabled-feature overhead and large-file memory.
- [ ] Track the [nine assurance targets](t1-file-transfer-design.md#assurance-targets)
  in S1/S2. Separate browser, service worker, host, clock, issuer, storage,
  document service and viewer assumptions from runtime decisions. Evidence
  here is C1 only. Future formal work requires separate authorization.
