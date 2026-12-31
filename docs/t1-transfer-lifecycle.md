# T1 · Transfer lifecycle and reconciliation

This is the proposed transition contract for [T1–T7](file-binary-transfer-spec.md).
It supersedes abbreviated examples where they omit an error or terminal case.
Only the T1.1 language work is in scope for this change. These tables specify
future runtime and service behavior.

## Common rules

Keep four independent states per operation family. The mount owns selection,
the actor owns an execution, the transfer core owns a grant and attempt, and
the service owns a durable reservation. Committing one never implicitly commits
another. A transition takes an admitted event and returns a bounded delta,
at most one command and one public observation. Drain follow-up work in order.
No callbacks during mutation. Serialize competing events at the owning core.

- Check mount, actor, session, purpose, policy revision, operation, resource
  generation, attempt and expected predecessor on every callback. Commit
  requires the exact outstanding ticket. Duplicate tickets and late replies
  produce no observation, dispatch or second release. Dispose orphaned host
  resources even when ignoring a callback. Unknown input fails closed.
- Unlisted actor requests leave state unchanged and yield a bounded refusal.
  Malformed current replies settle as a protocol error before any possible
  remote write, otherwise as uncertain. Consume every timer and reservation
  exactly once. A missing acknowledgement uses the same deadline as the
  segment's operation. Check deadlines again on issue.
- Logout, actor retirement, revocation and teardown preempt all local states.
  Close admission, invalidate generations, discard provisional work, disarm
  deadlines, abort IO and drain held objects. Preserve service reconciliation
  for possible remote writes. Never deliver old-session results to a new user.
  Retire exhausted generations permanently. A new mount starts empty.
- Apply the [two accounting ledgers](t1-file-transfer-design.md#accounting-contract)
  atomically. A stale callback cannot refund a newer attempt. Keep a physical
  file charged until the host releases it, even after logical retirement.

## 1. Selection and local operations

A binding has an accepted set, initially empty, and a separate candidate.
The single mount-wide picker permit covers opening through delivery.

| From and event | Decision and next state |
| --- | --- |
| Idle, native activation | Check owner, adopted view, live trusted gesture, role, multiplicity and permit in this task. Open once → Picking. Busy, replay or lost activation stays Idle for that request. |
| Picking, terminal result | Cancel, empty selection, missing event at deadline, explicit dismissal or open error → Idle, keep the old set. Otherwise validate the entire ordered batch and reserve peak capacity → Delivering. Invalid batch discards all candidates. |
| Delivering, accepted handler frame | Publish retained candidates and retire the previous generation as one change. Drop unretained candidates, restore focus and release the picker permit → Idle. |
| Delivering, rejected frame, obsolete target or timeout | Undo the candidate's state and dependency changes. Discard candidate files and grants, keep the old set, release the permit → Idle or retire on partial DOM application. |
| Accepted file, remove or replace | At commit invalidate all aliases and dependent grants. Abort any active attempt using the cancellation rules below. Repeated owner release is harmless. Other files remain live. |
| Live file, authorized read | Check per-call and cumulative read bounds, acquire a hold → Reading. Successful strict decoding returns one bounded named text. Any refusal, malformed input, abort or deadline returns no content. Release hold → Idle. |
| Explicit save activation | Validate bounded text, safe name, gesture and URL budget → Exporting. Report requested only after issuing the host request. Refusal or timeout never implies completion. Revoke URL on consumption or bounded cleanup → Idle. |

**Selection is network silent.** Include writes by every picker outcome,
not just the success arm. Compute the closure of actor writes and handler
status through derived values, resource inputs, watch conditions, query
keys, automatic refresh, nested callbacks and output effects. Reject an
automatic effect reachable from selection with `TRANSFER_PICK_EFFECT` at
the first edge and a witness back to the handler. Unknown edges also reject.
Do this in T1.2 before enabling a picker. At runtime stage invalidations
until commit. Do not flush resource requests from a provisional handler or
replay a suppressed request later. A later explicit action may use the
accepted metadata subject to its own grants. Test an indirect watch via
`length(files)`, and a cancelled selection that only changes the message.
The storage and application recorders must both see zero requests.

**Row identity.** The picker returns a bounded public `selection_id:text`
per file. Allocate a fresh opaque display identifier unique for the mount,
including reselection of identical metadata. Keep it stable across sorting
and filtering. It grants no access. Use it as the row key and the sole
selection argument to remove or attach. Resolve it against the current
accepted generation inside the action. Reject missing, stale, duplicated
or mismatched rows without falling back to position or name. Check the
actual file against the registry at use. Never recycle an ID on removal or
replacement. Scope queued events to the originating mount. Keep IDs out
of control metadata, persistent storage and telemetry.

## 2. Action segments and mandatory recovery

| From and event | Transition |
| --- | --- |
| Idle, explicit action | Require no outstanding conflicting operation or unresolved retry fence. Create a fresh execution → Running. Derive temporary UI busy state from the execution, not a sticky author boolean. |
| Running, transfer await | Park the continuation, stage writes, invalidations and candidate effects → AwaitingCommit. Each segment has one ticket and at most one new command. |
| AwaitingCommit, accepted | Publish local state and release the authorized command after checks → Waiting. If revalidation refuses, deliver a definite local outcome instead. |
| Waiting, matching terminal fact | Capture correlation and certainty outside the render transaction. Consume the reply once → Running in a new segment. A returned prepare grant may be used provisionally for that segment's reservation only. Promote and consume it together on commit. |
| Running, normal return | Commit the final segment without a new command → Idle, or Reconcile if durable work is uncertain. Drop unused provisional values. |
| Any live segment, rejection, exception, expiry, cancellation or stale continuation | Enter Recovering exactly once. No ordinary handler or competing release may resume that continuation. |
| Recovering, cleanup | Roll back only unpublished writes, invalidate reserved tickets, release provisional holds and outputs, clear pending execution and busy markers, drain the concurrency slot. Preserve earlier published values. Classify each remote phase separately. |
| Recovering, live owner | Publish one host-owned terminal observation and request one recovery render. A known local refusal → Idle. Possible remote work → Reconcile. A recorded attachment → Attached. Never restart an effect. |
| Recovery render fails or partial DOM apply | Retire the actor, disable stale controls, display a host-owned accessible recovery notice with remount and authorized history lookup outside the actor. No recursive retries. |
| Reconcile, authoritative result | Apply table 4. Enable status and permitted cancellation even while a fresh send is blocked. An explicit new operation starts a new execution. |

The host owns a recovery surface independent of the failed view. It
overrides stale phase text, exposes a bounded outcome and offers reset or
status even if the actor's last committed controls were disabled. Reset
recreates empty local state. It cannot clear a durable fence. Record the
request ID before prepare leaves the host and the upload ID before delivering
its reply. A failed frame must never erase the last correlation evidence.
Test a rejected frame after each await, including after an accepted
“Preparing” render, and a second rejection during recovery.

## 3. Grant, attempt and cancellation

| From and event | Transition |
| --- | --- |
| Selected, prepare commit | Reserve capacity and create request ID → Preparing. On definite non-dispatch release capacity → Selected. |
| Preparing, valid reply | Validate the descriptor, file and request. Keep the descriptor private → Provisional. A lost reply → Reconcile by request. A known service refusal ends preparation. |
| Provisional, delivery | Accept → Ready or reserve immediately within the same candidate. Rejection discards private material → Reconcile any existing reservation. |
| Ready, send | Atomically check exact pair, epoch, expiry, purpose and permit → Reserved. Competing sends fail without consuming the winner's permit. |
| Ready or Reserved, revoke, deadline, cancel or rejected commit | Destroy descriptor and grant, release permit, charge no bytes → Retired. Abandon or reconcile any durable prepare. No PUT. |
| Reserved, accepted ticket | Recheck all guards, consume the grant, charge count and full size before releasing one private command → Issued. Refusal follows the previous row. |
| Issued, approved response | Release permit and physical hold, retain the charge → Stored. Release private material. Confirmation may now be requested. |
| Issued, definite refusal | Keep the charge and destroy the descriptor. Settle Failed only on validated evidence that no write occurred. Close or reconcile the existing reservation. Otherwise use Unknown. |
| Issued, abort, timeout, malformed reply, uncertain transport or owner loss | Stop host work, retain the charge, release permit and hold once → Reconcile. A terminal actor outcome is Unknown if dispatch may have occurred. |
| Stored, confirm commit | Use the existing upload ID → Confirming. Matched authoritative success → Attached. Definite refusal or ambiguous result → Reconcile unless terminal evidence is already available. |
| Any pending reservation, explicit cancel | A separate action addresses the exact upload and attempt. Stop local work and request authorized abandonment. Before the upload ID is known use status by request first. An ambiguous cancel remains in Reconcile. An already attached object wins. |
| Attached or Retired, late event | Ignore. No second issue, charge, terminal delivery or refund. |

A local Cancelled refers only to definite non-dispatch of that phase.
Abandonment is a service decision. A transport success cannot publish an
attachment, and a timeout cannot establish that storage had no effect.

## 4. Durable service state and reconciliation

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
request cannot create two live successors. The adapter supplies that
predecessor from a verified lookup, never from a free-form actor assertion.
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

### Client reconciliation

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

**A6 acceptance.** Lose the confirm reply after publication, clear all
actor state, remount and page through history. Find exactly one Attached
row and no new PUT. Repeat for Pending, Stored, Closing and each fenced
terminal state. Race cancel against confirm in both orders. Verify an old
status response, missing record, expiry without a fence and second
replacement request cannot unlock duplicate dispatch.

## Independent approval profiles

A deployment lists only required profiles. Each has a version, actor,
purpose, operation bindings and finite actor and mount limits. A picked
file is scoped to its picker and owner. Compose permissions by explicit
reference to that picker, never by sharing a type name. Every profile
requires independent approval. Deny unknown keys and partial profiles.

| Profile | Required bindings and limits | Authority excluded |
| --- | --- | --- |
| `selection-v1` | Picker, release, media and multiplicity filters, picker deadline, held count and byte limits | No body read, export or network |
| `read-utf8-v1` | Approved selection reference, read operation, named text bound, per-call and cumulative read bytes and concurrent read count | No upload, export or new picker |
| `save-text-v1` | Explicit activation, save operation, text and file byte limits, URL count and cleanup deadline | No picker, file read or network |
| `upload-v1` | Approved selection reference, prepare, transfer, confirm, status, cancel, four control routes, one destination and per-attempt and cumulative upload limits | No new picker, local read or export |
| `delegated-put-v1` | A1 shorthand for one selection plus its five remote operations, route and destination approval, and both accounting ledgers | No local read or export |

The existing [A1 example](t1-delegated-put.example.json) is the shorthand
only. Normalize it to one `selection-v1` and one `upload-v1` referencing
that selection. Use the [local composition example](t1-local.example.json)
as the explicit envelope. Resolve references by actor, purpose and picker
binding. Validate the full graph before installing anything. A missing
selection invalidates both read and upload references. A policy change
retires revoked paths and in-flight grants before admitting new work.
An explicitly approved save remains available without a selection. Explicit
selection plus read and independent save can run without any control
routes, storage destinations, transport credentials or added connect-src
origins. Reject an extra network field in those three profiles. Removing
one grant removes just its dependent path. Reject duplicate or conflicting
bindings on composition. T7 tests must cover select-only, select plus read,
save-only and their union with zero network requests, then add A1 and verify
that only the approved upload path gains network access.
