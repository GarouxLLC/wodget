# T1 · Resource and effect lifecycle

These proposed transition rules cover [T1–T7](file-binary-transfer-spec.md).
The [D1 application and service](document-reference-application.md#durable-service-state-and-reconciliation)
own durable recovery. The runtime has two machines, one for the lifetime
of each selection and one for each authorized execution. Neither assumes
a database, publication phase or server history.

## Common rules

The mount owns selection. The actor owns execution. Keep private transport
authority inside the broker. Each deterministic transition takes a typed
event and returns a bounded delta, at most one command and one observation.
Serialize competing events, drain follow-up work in order and never run
callbacks during mutation.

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
  deadlines, abort IO and drain held objects. Keep uncertain writes classified as uncertain. Never deliver old-session results to a new user.
  Retire exhausted generations permanently. A new mount starts empty.
- Apply the [two accounting ledgers](t1-file-transfer-design.md#accounting-contract)
  atomically. A stale callback cannot refund a newer attempt. Keep a physical
  file charged until the host releases it, even after logical retirement.

## 1. Resource lifecycle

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


**Optional row identity.** Allocate a fresh private identity for every
accepted file, including identical reselections. A picker can separately
project a bounded public `selection_id:text` for stable row keys. Never
reuse an ID in the mount. Resolve actions against the current accepted
generation and recheck the actual registry entry. Reject stale or duplicated
rows, including after sorting, deletion or replacement. No name, position
or public ID grants access. Track this projection as metadata. Single-file
pickers need no row ID.

## 2. Effect lifecycle

Keep execution, segment and provider step indices separate. A step ticket
is bound to the committed invocation, approved plan digest, actor and file
generations, attempt and exact predecessor. A successful segment commit
admits only the declared sequence. Every subsequent private step must
consume a matching predecessor reply and pass fresh authorization. No new
actor action or frame acknowledgment is inferred from a provider callback.

| From and event | Decision and next state |
| --- | --- |
| Idle, explicit invocation | Check grants, ownership, purpose, arguments, concurrency and budget. Refusal leaves Idle. Otherwise create a fresh execution and expose pending → Running. |
| Running, transfer await | Park the continuation. Stage writes, invalidations and at most one authorized effect. Reserve capacity without sending → AwaitingCommit. |
| AwaitingCommit, accepted frame | Commit the segment once. Bind a fresh attempt and safe correlation before release → Ready. |
| Ready, direct or next protocol step | Recheck owner, file, digest, predecessor, expiry, disclosure, destination and budget. Reserve one permit and a unique ticket → Reserved. A delegated descriptor is private and bound to this attempt alone. |
| Reserved, issue | Revalidate all guards. Consume the ticket and any private grant and charge the step before releasing one command → Issued. Only a body step charges the full file size. |
| Issued, matching intermediate success | Retain evidence of the prior effect outside render state. Release the step permit. Validate any returned descriptor. Advance to the single approved successor → Ready. No actor-visible grant or second upload. |
| Issued, final success | Release the step permit and holds. Decode only the approved portable result → Settling. |
| Ready or Reserved, refusal, cancellation or expiry | Discard unsent work, private descriptors and permits. No charge for this step. Preserve evidence from all prior steps → Settling. |
| Issued, rejection, abort, timeout, lost or invalid reply | Stop IO, release the permit once and retain charges. Record any ambiguity → Settling. Ignore late replies. |
| Settling, live owner | Destroy unused authority. Record one terminal outcome, consume the reply, and resume the parked continuation once → Running in a fresh segment. No automatic replay. |
| Running, normal return | Commit the last segment. Drop temporary holds and clear the execution slot, pending state and deadlines → Idle. |
| Any live segment, failed commit, exception, stale continuation or lost acknowledgment | Enter Recovering once. Invalidate tickets and stop further dispatch. Earlier commits and terminal evidence survive. |
| Recovering, live owner | Roll back unpublished changes only. Drain holds, pending markers and concurrency slots. Retire the continuation. Expose the recorded outcome through a host-owned channel and try one recovery render → Idle. |
| Partial DOM application or failed recovery render | Retire the actor. Disable stale controls and provide an accessible host remount path outside the failing view. No recursive retries. |
| Any state, revocation, release or owner loss | Invalidate related authority first. Abort outstanding work, retain incurred charges and clean up exactly once. Resolve a live waiting owner through Settling or Recovering. Never resume a retired owner. |

**Certainty across steps.** A definite pre-dispatch cancellation can yield
Cancelled. A known non-effect or conclusive rejection can yield Failed.
Return success only on the declared final evidence. If any possible write
remains unresolved, including a successful intermediate write followed by
a local refusal, preserve Unknown with safe correlation. Never infer that
a timeout undid a write. A known final result survives a failed delivery.
Report only sanitized facts. Clear UI busy state independently of author
state. Recovery messaging, history, retry and any new invocation belong to
the application. The host never sends a recovery request on its own.

**Required traces.** Race two attempts for one ticket, cancel before and
after each step, replay a callback, expire a private descriptor, replace a
file while issued, lose each reply and reject the frame before and after
each await. Include failed recovery rendering, owner loss and teardown.
Check actual request counts, both ledgers and the next independent action.
For direct transport run with no preparation or service history at all.


## Independent approval profiles

A deployment lists only required profiles. Each has a version, actor,
purpose, operation bindings and finite actor and mount limits. A picked
file is scoped to its picker and owner. Compose permissions by explicit
reference to that picker, never by sharing a type name. Every profile
requires independent approval. Deny unknown keys and partial profiles.

| Profile | Required bindings and limits | Authority excluded |
| --- | --- | --- |
| `selection-v1` | Picker, optional release, media and multiplicity filters, picker deadline, held count and byte limits | No body read, export or network |
| `read-utf8-v1` | Approved selection reference, read operation, named text bound, per-call and cumulative read bytes and concurrent read count | No upload, export or new picker |
| `save-text-v1` | Explicit activation, save operation, text and file byte limits, URL count and cleanup deadline | No picker, file read or network |
| `upload-v1` | Approved picker reference, one upload operation, a closed plan of approved steps and limits per actor, mount and attempt | No new picker, local read or export |

The [local composition example](t1-local.example.json) needs no network
fields. A picker may offer explicit release. Without it, mandatory cleanup
on replacement, expiry, revocation and teardown still applies. The
[delegated example](t1-delegated-put.example.json) illustrates an upload
binding with extra private steps. Resolve references by actor, purpose and picker
binding. Validate the full graph before installing anything. A missing
selection invalidates both read and upload references. A policy change
retires revoked paths and in-flight grants before admitting new work.
An explicitly approved save remains available without a selection. Explicit
selection plus read and independent save can run without any control
routes, storage destinations, transport credentials or added connect-src
origins. Reject an extra network field in those three profiles. Removing
one grant removes just its dependent path. Reject duplicate or conflicting
bindings on composition. T7 tests must cover select-only, select plus read,
save-only and their union with zero network requests, then add an upload binding and verify
that only the approved upload path gains network access.
