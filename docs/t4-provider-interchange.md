# T4 · Local provider interchange

[The A1 test](../crates/transfer-provider-tests/tests/interchange.rs) runs
one [two-capability application](t1-upload.wodget.txt) and one
[policy](t1-upload.policy.json) on all five Chromium projection paths. The user chooses
a local PDF, sees its safe name and size, and explicitly clicks Upload.
The synthetic record is `document-17`. All three deployments must render
the same confirmed public identifier, `attachment-17`.

| Binding | Application API | Storage |
| --- | --- | --- |
| [Direct](t1-upload.plan.json) | Authenticated POST of the original PDF and approved document argument | No storage request |
| [Delegated](t1-delegated.steps.json) with AWS signing | Authenticated preparation and confirmation | One S3 PutObject request to a separate TLS origin |
| Same delegated plan with alternate signing | Identical application messages and result | One PUT to another origin with opaque expiry and authentication fields |

## Run the isolated suite

From the repository root with Chromium installed, optionally set
`BROWSER_BIN` to the browser executable. The profile uses short-lived
loopback listeners, an ephemeral browser profile and two disposable
TLS keys per Rust browser test. The test browser trusts those additional
public keys only for that process. Each scenario uses a separate browser
context, new session cookie, fresh service listeners and private storage.
The driver disposes the context before checking the observed requests.
Use synthetic local files only.

```text
cargo build --locked --release --manifest-path crates/transfer-runtime/Cargo.toml --target wasm32-unknown-unknown
cargo test --locked --manifest-path crates/transfer-runtime/Cargo.toml --lib
cargo test --locked --manifest-path crates/transfer-provider-tests/Cargo.toml
cargo test --locked --manifest-path crates/transfer-provider-tests/Cargo.toml --test interchange -- --ignored --nocapture --test-threads=1
```

The [separate manifest](../crates/transfer-provider-tests/Cargo.toml) and
lockfile keep the provider libraries out of the Wodget distribution.
The [local adapter](../crates/transfer-provider-tests/tests/support/storage.rs)
uses AWS SDK for Rust `aws-sdk-s3 1.157.0` for path-style presigning only.
It supplies the endpoint, region and per-run credentials directly. It
never loads an environment profile, instance credentials or remote bucket.
The S3-compatible service uses `s3s 0.17.0` to authenticate and decode
the HTTP request, with a single in-memory private object. Only the exact
staging bucket, ephemeral key, signing principal and required headers
are accepted. Both signers bind the original content type and
`If-None-Match: *`. The alternate service uses `ring` HMAC-SHA256 with
its own origin, query encoding and key. The generic transport has no
provider-specific query parser.

## Evidence and boundaries

The ABI 7 Windows Chromium run passed all 15 tests, including the seven
explicit browser groups, with 30 successful transfers and 88 fault traces. Each run selected the same 352-byte PDF
and rendered `attachment-17`. The services observed no upload traffic
before the second activation. Each row matched the compiler's disclosure
report, including the document argument on the application route only.

| Binding | Application POSTs | Storage preflights | Storage PUTs | Verified bytes |
| --- | ---: | ---: | ---: | ---: |
| Direct | 1 | 0 | 0 | 352 |
| S3 | 2 | 1 | 1 | 352 |
| Alternate | 2 | 1 | 1 | 352 |

- The [review tests](../crates/transfer-provider-tests/tests/support/review.rs)
  independently constrain the two ports and allowed destinations. Negative
  cases remove individual port grants, action permissions, flow entries,
  origins and step permissions before installation. The synthetic approval
  is test input. Deployments require independent operator approval.
- The [browser harness](../crates/transfer-provider-tests/tests/support/check.mjs)
  uses the native picker and two distinct trusted activations. It checks
  selection before upload, one successful completion, public output, host
  notifications, local and session storage, and control teardown. It
  rejects binary objects in public snapshots and counts unexpected
  console messages and unhandled errors without saving their contents. The
  driver classifies CDP request starts in memory and disables raw event and timeout snapshots for these
  runs, then removes the disposable browser profile after the group. A test-only observer and an independent browser timestamp check
  count request starts through the trusted Upload event, including asset
  requests. The server also rejects extra asset requests. Both listeners
  stop and join their workers before the final comparison. Malformed or
  truncated HTTP input invalidates the run even when the service handler
  never receives the request. Each notification
  is checked at delivery against its closed schema. Require one physical
  file drop and inspect the post-acknowledgement resource counts.
  The ABI tests check file drops and zero remaining controls, bodies,
  grants and reservations after closure on all five projection paths.
- The [application service](../crates/transfer-provider-tests/tests/support/application.rs)
  authenticates a synthetic session using a secure HTTP-only cookie.
  In this fixture the origins use different ports on one loopback host.
  The cookie covers both paths so the storage service can check that
  the browser actually omitted credentials.
  It authorizes the record, keeps a pending request in memory before
  signing, and checks the request and upload IDs at confirmation. Only
  the service can verify and clean up the private object. It checks the
  stored bytes against the exact expected PDF and binds the result to a
  private immutable copy. After the browser run and staging cleanup, the
  service replays the confirmation through its handler. It rejects the
  wrong session and a mismatched upload ID and returns the original result
  for the matching request.
  The fixture also checks authorized and refused status lookups.
- The independent request recorders compare method, origin, path and
  observed field names with the compiler's step and flow reports. The
  services check exact query arguments, metadata, body bytes, signed
  headers, length, storage preflight and omitted storage credentials.
  Negative service tests cover duplicate JSON keys, extra headers,
  mismatched preflight targets, stale signatures, changed signed headers
  and conditional overwrite rejection.

This is C1 evidence for the local T4 transport slice of
[A1](document-reference-application.md#a1--direct-upload-to-a-presigned-s3-url).
The fixture uses a single synthetic principal and in-memory reservation.
It implements the required S3 PUT subset with local CORS and no public
read or delete operation. It does not exercise AWS IAM, deployed bucket
policy, AWS regional routing, malware scanning or durable publication.
The same minimal Wodget source deliberately grants no D1 operations.
D1 owns persistent status, cancellation, recovery and history across
remounts. [T5 and T6](t5-t7-transfer.md) extend the failure matrix and browser coverage.
