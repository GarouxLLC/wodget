# Document review reference application

This is the [D workstream](language-stability-plan.md#d-wodget-reference-application).
D1–D4 exercise the public capability contract. **R2 requires a working
split-screen viewer written in Wodget.** The application owns the screens,
state, workflow and recovery decisions. The Rust service owns durable
authorization and publication. The host adapter owns native PDF rendering.
Domain records, routes, phase vocabulary and retention rules below are local
to this example. They are excluded from language conformance for other apps.

## D1 · Attachment workflow

The [local walkthrough and qualification record](d3-viewer-prototype.md)
covers D1–D4. The [attachment screen](../examples/document-review/attach.wodget)
selects, releases and sends the sample. The [review screen](../examples/document-review/app.wodget)
reconciles history, cancellation, confirmation and retry after remount.
Both use the [same service](../examples/document-review/service.rs).
Use a single explicit upload mutation. The [delegated binding](t1-delegated-put.example.json)
privately executes prepare, PUT and confirm. Expose status, recovery and cancel
as separately granted ordinary application operations. No private grant or
signed descriptor is representable by the author.

### A1 · Direct upload to a presigned S3 URL

A user attaches a PDF to a record they may edit.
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
   “Attach” as a separate action. Grant selection, upload, status, recovery,
   cancel and release only. Do not grant content reading or export.
3. The service authenticates the caller, authorizes the parent record, allocates
   a unique staging key, persists a pending upload and returns a short-lived
   presigned PUT descriptor to the trusted adapter. Only the broker receives the descriptor.
   The app can receive a public correlation ID on uncertainty. The file stays in the browser.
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

### Control plane

Use separate, approved application routes for prepare, confirm, status and
cancel. Resolve their endpoints and credential policy through the existing
provider mechanism. Status must support recovery by the preparation request
ID if the prepare reply was lost. Never give a signed storage URL to an
ordinary provider response decoder or to Wodget application code.

| Exchange | Required behavior |
| --- | --- |
| Prepare | Broker generates a stable request ID before first dispatch. Send that ID, purpose, parent, byte length and approved media metadata from the actual file registry. Send a safe name only if allowed. No file bytes. Server authorizes and persists the reservation before signing. |
| Grant | Trusted adapter consumes a bounded private descriptor. Broker binds it to the exact selection, principal/session generation, actor, transfer operation, approved destination, request ID, upload ID, expiry and attempt. Keep the binding private. |
| PUT | Atomically reserve and consume a grant, acquire the live File, check immutable facts again and issue the approved request. An accepted response permits the binding to request confirmation. |
| Confirm | Send the public upload ID. The service looks up its own reservation and stored object, verifies it, then atomically associates it with the authorized parent exactly once. |
| Status | Reauthorize and report durable state by request or upload ID. The actor cannot supply an object key or claim a write succeeded. A lookup never publishes. |
| Recover | After a Stored lookup the user can explicitly request idempotent confirmation by upload ID. Reauthorize and recheck the stored revision on the service. No file, private descriptor or new body dispatch is involved. |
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

### T4 · S3 reference binding

The [local T4 fixture](t4-provider-interchange.md) exercises this binding
with the two-capability upload example and a single synthetic record.
The fixture's confirmation and status checks run inside the application
service. D1 adds the user-facing status and recovery operations and
durable attachment history.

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


### Application recovery

The app owns status messages, progress UI, retry prompts and history.
Use the generic [execution outcome](t1-transfer-lifecycle.md) and never infer
publication from transport success. For this binding use the public request
ID on Unknown, including after lost confirmation. Resolve the upload ID from
status. On remount with no IDs use authorized parent history. A service
cancel request and aborting local execution are independent decisions.
Use stable projected IDs for multiple files, then resolve against the
current accepted selection. Selection IDs never identify remote attempts.

### Durable service state and reconciliation

The service stores a write-once request mapping scoped to principal,
tenant, purpose and parent, an upload ID when allocated, a monotonically
increasing revision, phase, retry disposition and the immutable attachment
when published. Reauthorize reads and writes. Reject mismatched replay input.
The [draft Entry](t1-attachment.wodget.txt) carries public fields only.

| Authoritative state | Events and next state | Permitted client action |
| --- | --- | --- |
| No matching row | Prepare with a new request creates Pending before signing. Missing lookup is inconclusive. | For lost replies retain Unknown. Repeat lookup or escalate, never resend on absence. |
| Pending | Verified staged revision → Stored. Cancel or expiry → Closing. Validation rejection → Closing with rejection reason. | Check status or request cancel. A live matching grant can be used once. |
| Stored | Confirm verifies and atomically publishes → Attached. Cancel, expiry or rejection before publication → Closing. | Confirm the same upload idempotently, check status or cancel. No replacement PUT. |
| Closing | Service serializes abandonment against confirmation. A prior publication wins → Attached. Otherwise block publication of this reservation permanently, isolate late writes and persist the fence → Cancelled, Expired or Rejected. | Status only. Never infer a fence from elapsed time. |
| Attached | Immutable terminal mapping. Repeated confirm returns the same attachment. Cancel returns Attached. | Display success for this parent and revision. Retry forbidden. |
| Cancelled, Expired or Rejected | Terminal after fencing. Old keys and late results can never publish. Authorization or business rules may still deny replacement. | A fresh prepare is allowed only for an explicit user request and a current `fenced_retry` disposition. |

`retry` is a closed enum. Pending, Stored and Closing require `wait`.
Attached requires `never`. Other terminal states require `never` or
`fenced_retry`. Only the authenticated service can issue the latter after
persisting a fence. Reauthorize a replacement, check its predecessor and
revision under the same service transaction, issue a new request, key and
grant, and retain the link to the fenced predecessor. A repeated replacement
request cannot create two live successors. For a new attachment the sketch
uses a null predecessor. For an explicit retry the app sends the chosen
request ID and revision from history. The service must verify both against
its current authenticated record and fence. Neither field grants authority.
A mismatched attachment, stale revision or contradictory disposition
cannot unlock retry. An issued storage URL may outlive the local grant.
Keep abandoned objects isolated until server cleanup.

On mount or loss of both IDs, offer an explicit `ForParent` history query.
Include pending **and terminal** rows, ordered by stable cursor with snapshot
consistency and a bounded page size. Reauthorize each page. Keep unresolved
rows until resolved, retain terminal history for at least 30 days after
settlement and preserve the parent-to-attachment mapping for the lifetime
of the attachment. Bound active history via server quotas. After history
expiry, use the authorized attachment listing or explicit service resolution.
An empty page, expired cursor, lost status reply, inaccessible history or
matching filename is never proof of safe retry. For multiple candidates
show distinct public IDs and require explicit resolution. Remount never
recreates a local grant. Discard stale session results. Apply only advancing
revisions, accept identical duplicates and reject equal-revision conflicts.

#### Client reconciliation

Keep this state per logical attempt, separate from the execution slot and
the file registry. An unresolved attempt blocks replacement even when no
file is held. The service enforces the same rule across mounts and clients.
Use an explicit history choice or service-issued predecessor to identify
a replacement. No filename, size, parent alone or local selection ID can
identify a prior attempt. A genuinely new attachment is a separate intent.

| Current state and input | Decision and next state |
| --- | --- |
| Uncertain, explicit check | Choose ByUpload if the ID is known, otherwise ByRequest. With neither, start ForParent at the first page → LookingUp. Acquire a bounded control ticket. |
| LookingUp, next page | Validate owner, parent, snapshot, cursor progress and page bounds. Show distinct choices. Advance only on an explicit page request. Restart an expired snapshot from the first page. Keep retry blocked. |
| LookingUp, empty, ambiguous, unavailable or denied | Release the ticket → Unresolved. Permit another authorized check, history selection or service escalation. Denial clears displayed private details. No automatic requests. |
| LookingUp, matched row | Check scope, IDs, state transition, revision and disposition before publication. Pending → WaitingForStorage, Stored → Confirmable, Closing → WaitingForFence, Attached → Complete. A fenced terminal row → Replaceable or Closed according to retry. A lookup can skip intervening phases only along a reachable service path. |
| WaitingForStorage, explicit cancel | After resolving an upload ID, stop any local attempt, issue one cancel → Cancelling. Without an ID remain Unresolved by request. Never reconstruct a grant or repeat a send. |
| Confirmable, explicit confirm or cancel | Issue the corresponding idempotent control for this upload → Confirming or Cancelling. No concurrent conflicting control from the same client. |
| Confirming or Cancelling, reply | A validated attachment → Complete. Apply an authoritative Entry as for lookup. Loss, timeout or inconclusive refusal → Unresolved. Keep prior evidence. |
| Unresolved, WaitingForStorage, WaitingForFence or Confirmable, explicit refresh | Start a fresh correlated lookup. A failed refresh cannot downgrade previously known facts. In WaitingForFence the only remote action is status. |
| Replaceable, explicit replacement | Require a live authorized file and a fresh lookup. Revalidate the predecessor revision transactionally on prepare. Consume the replacement right once → Preparing for a new attempt. On a conflict refresh the predecessor. On lost reply reconcile the successor by its new request ID. |
| Closed or Complete | No local transition back to send. Show the terminal result. A new user intent begins separately. |
| Any state, logout or teardown | Invalidate local tickets and clear local history. Keep server records. A new authorized session can start a fresh explicit history lookup. |

If prepare may still arrive and no row exists, service resolution must
serialize a tombstone against creation for that exact request before it
can declare a fenced rejection. Reject delayed prepare for that request.
If correlation cannot be established, keep the result unresolved. Bound
polling by explicit controls, deadlines and control quotas. Never infer
failure from the end of a page sequence.

**D1 recovery acceptance.** Lose the confirm reply after publication, clear all
actor state, remount and page through history. Find exactly one Attached
row and no new PUT. Repeat for Pending, Stored, Closing and each fenced
terminal state. Race cancel against confirm in both orders. Verify an old
status response, missing record, expiry without a fence and second
replacement request cannot unlock duplicate dispatch.


## D2 · Document delivery

### Open and download

Use the existing [external link pattern](../examples/p6-workspace.wodget)
and [host approval](../examples/p6-workspace-policy.json) for documents
already published by the service. This path needs no grammar extension.
T7 covers local exports. D2 covers navigation to a server-managed document.
Selection, successful PUT and possession of a receipt confer no read access.

The following fragments illustrate the existing syntax. Declare both operations
at app scope, add `uses open_document, download_document;` to the actor and place the links
in its view. The authorized document listing supplies the two HTTPS links
for a particular published revision. Both links contain only non-secret
identifiers. Render each control only when its action is available.

```text
record Empty {}
capability open_document mutation(text) -> Empty;
capability download_document mutation(text) -> Empty;

<a external:open_document={document.view_url}>Open PDF in a new tab</a>
<a external:download_document={document.download_url}>Download original</a>
```

```json
{
  "providers": {
    "open_document": {
      "transport": "host",
      "adapter": "external_open",
      "configuration": { "hosts": ["documents.example.invalid"], "new_tab": true }
    }
  }
}
```

The [reference policy](../examples/document-review/policy.json) grants a
separate `download_document` operation with the same host restriction.
Web defaults to same-tab navigation unless `new_tab` is enabled. Keep the existing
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

### Authenticated document delivery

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
| `GET /v1/documents/{id}/revisions/{revision}/preview.pdf` | Only a validated PDF for the pinned revision, with the D3 embedding policy |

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

## D3 · Embedded PDF review

### Split-screen workflow

The [review application](d3-viewer-prototype.md) uses the existing
[typed host view pattern](../examples/document-editor/app.wodget).
The compiler admits a closed versioned adapter. The Rust host module
handles reservations and routes. The browser creates and disposes the
native frame. Layout, draft, status, selection and save logic live in Wodget.
After A1 confirmation, the user selects a published revision and chooses
“Preview PDF”. Render the browser viewer on the left and an editable
review form on the right. Keep fields, validation, draft state and explicit
save or approve actions in the actor. The viewer needs no knowledge of
review actions. Use scoped styles for layout. At narrow widths or high zoom,
stack the panes or switch between them without dropping edits. Keep external
view, authorized download and close controls outside the frame.

The installed adapter uses the following shapes. Use the existing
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

The provider configuration includes this binding.

```json
{
  "providers": {
    "preview_document": {
      "transport": "host",
      "adapter": "document_preview",
      "configuration": {
        "version": 1,
        "origin": "https://documents.example.invalid",
        "parent_origin": "https://review.example.invalid",
        "route": "revision_pdf_v1",
        "max_live_views": 1
      }
    }
  }
}
```

The installer approves the exact dedicated origin, fixed route identifier,
allowed parent origins and finite limits. Each actor in a mount has a separate
broker with one live viewer and 64 reservations. Two actors may display the
same revision independently. Neither may spend the other's quota or release
its frame. Sharing a document field requires a separate declared write and
read. The [two-actor example](d3-viewer-prototype.md#two-actor-review)
checks the path through that write to a second actor's outbound mutation.
For display the actor supplies only two
opaque public identifiers. Require 1–128 ASCII letters, digits, hyphens
or underscores for each. Construct the D2 preview path from those segments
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
   zoom survive. Use state-preserving DOM moves for keyed reorders or retire
   the preview and report unavailability. During rollback match the exact
   template and keyed instance on every surface. Replacing a revision retires the old view before the next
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
the native viewer under its approved restrictions, expose D2 controls instead.
The trusted service must constrain content and redirects because the shell
cannot inspect cross-origin response bytes. Keep browser PDF parsing,
viewer controls and physical navigation outside claims about the Rust core.

## D4 · Document viewing qualification

Extend the T6 suite with local synthetic documents, a second HTTPS origin,
the authenticated D2 service and a multi-page PDF containing distinguishable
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
A12. Record a tested D2 fallback and its limitation for every declared
fallback-only configuration. A placeholder, successful HTTP response, frame
load event or external tab alone cannot pass embedded acceptance. Track
real Safari, Firefox and Opera independently under B3. Do not infer their
support from another browser engine or retire any backend through D4.
