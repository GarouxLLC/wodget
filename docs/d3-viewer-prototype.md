# Document review on local Chromium

Run `cargo run --locked --example document-review` at the repository root.
Install the Rust `wasm32-unknown-unknown` target first. Set `BROWSER_BIN` if
Chrome is outside its usual Windows or Linux location. The launcher builds
the transfer helper and starts a dedicated browser profile with loopback
host mappings and temporary certificate pins. Close that window to stop
the service. Use synthetic data only.

## Walkthrough

1. Sign in as the demo reviewer. Choose **Get sample PDF**. Save the
   supplied two-page binary PDF without editing it. This is the only file
   the synthetic content check accepts.
2. Choose **Attach PDF**, **Choose PDF**, then **Attach**. Selecting a
   file does not send it. Return to review and choose **Check history**.
   After a lost reply, check history before trying again. Select the exact
   request, use **Confirm** for a stored object or cancel an open reservation.
   After the service fences an attempt, choose **Request retry**, then
   **Retry PDF** and make a fresh selection.
3. On a fresh ledger choose **Review R2** and **Preview PDF**. Compare
   HERON on page 1 with REED on page 2. The east and west counts are 8 and
   10. Enter reviewer and notes alongside the PDF and save while on page 2.
   Approval locks the current revision. Changing documents with unsaved
   edits requires a choice. Use R1 to exercise stale approval refusal.
4. Try **PDF blank? Show other options** or R0 for fallback. Open and
   download are separate user actions. Closing the preview, switching to
   the links or resizing the window keeps the current draft. Save before
   leaving the page. Unsaved drafts are local to the review mount.

## Two-actor review

Run `cargo run --locked --example document-review -- --handoff` and sign in.
Both actors can preview R1 independently. Enter a synthetic document field in
Studio, choose **Share document field**, then **Send shared field** in Audit.
The local HTTPS endpoint echoes the field as a receipt. Typing in private
notes leaves the shared value unchanged.

The [example](../examples/document-review/handoff.wodget) follows the
studio and audit split in the signing prototype on `feat/pdf-viewer-prototype`
at `19285b4`. Studio owns the editable fields. Its `handoff` capability
writes only `workspace.packet`. Audit reads that field and alone has
`dispatch_packet`. The [policy](../examples/document-review/handoff.policy.json)
binds the outbound mutation to the synthetic `/api/dispatch` endpoint.
No file handle, document bytes, preview ownership or session credential
crosses the shared store. There is no third-party transmission.

The [flow contract](../examples/document-review/handoff.flow.json) lists both
the write and the send under `allow_only`. Authorizing the write alone fails
the check. Substituting private notes also fails because the checker follows
the dependency through the store to the other actor's mutation argument.
Run `cargo test --locked --features release-evidence --test document_review`
to check both outcomes and replay their evidence.

## Application and trust boundaries

- [Attachment](../examples/document-review/attach.wodget) uses the opt-in
  paired transfer runtime and one held file. [Review](../examples/document-review/app.wodget)
  uses ordinary Wodget actor state, typed operations and scoped CSS.
  These screens share an authenticated service. Remounting discards file
  grants. The [local session worker](../examples/document-review/session.js)
  adds same-origin credentials and the review generation on eight exact JSON
  routes, including action lookup and dispatch. It also reports a 401 from
  prepare or confirm without changing the paired transport request.
  Attachment tabs check the session generation before receiving mount pins.
  A new sign-in aborts setup, retires held files and pending work and clears
  the old attachment UI. The attachment page also checks the generation on
  return to the foreground and on a three-second timer. A failed check
  retires the page, even if the new sign-in never sent a notification.
  Storage and PDF delivery
  are separate. The app displays permitted actions for the selected revision.
  The service rechecks authorization on every write and read.
- The [service](../examples/document-review/service.rs) runs one synthetic
  principal and parent. The application and document hosts have separate
  secure host-only cookies. A one-use handoff follows sign-in. The session
  lasts 30 minutes. A new sign-in rotates both cookies, retires the previous
  view and clears mounts, retry tickets and page cursors. Signed conditional PUTs go to a third origin without
  credentials. The local provider harness runs the AWS SDK with s3s or
  the alternate opaque signer. No cloud account is involved.
- The [ledger](../examples/document-review/ledger.rs) serializes updates,
  journals complete snapshots by rename, and keeps the write-once object
  under the upload ID. It checks the selected bytes before publication
  and again on read. Review saves and approvals require the current
  published revision. A terminal predecessor can have one successor.
  The desktop demo persists under `test-output/document-review/ledger`.
  Run one instance per directory. Limits are 64 attempts, four active,
  a 90-second reservation and two entries per history page. Continuations
  are single-use and expire after 60 seconds. The retry link carries a
  single-use ticket bound to the selected request and revision for 180
  seconds. Up to 128 mounts can await selection for five minutes each.
  A prepared mount takes the reservation deadline. The demo keeps terminal
  history and journal files locally until the operator removes them.
- [Delivery](../examples/document-review/delivery.rs) checks session,
  parent, revision and action on each GET or HEAD, including ranges.
  It buffers at most a 64 KiB admitted file and writes in bounded chunks.
  It supports a single byte range, ETags and distinct inline, attachment
  and PDF-only frame routes. Only the preview route permits the review
  origin as an ancestor. Office renditions and originals are fixed samples.
- The [view grant](../examples/document-review/policy.json) pins both
  HTTPS origins. [Rust](../crates/document-preview/lib.rs) validates
  identifiers and constructs the route, tracks owner and generation, and
  limits each actor to one live frame and 64 reservations per mount. The
  [shell](../src/backends/web/preview.mjs) checks browser support, acknowledges
  the retained node, creates the frame and handles disposal. It cannot
  observe native rendering success. There is no PDF grammar or script
  bridge. A blocked frame needs an explicit user fallback. Moving a keyed
  row uses the browser's state-preserving move. Without that operation, the
  adapter releases the frame and reports `unavailable` before a normal
  insertion can reload it. Web recovery matches the original template site
  and all ancestor keys on both single-root and named-surface layouts.

## Reproduce A10–A13

From the root, with the same browser and Rust target available, run

```sh
cargo build --locked --release --target wasm32-unknown-unknown --manifest-path crates/transfer-runtime/Cargo.toml
cargo build --locked --release --target wasm32-unknown-unknown --manifest-path crates/actor-wasm-runtime/Cargo.toml
cargo build --locked --release --target wasm32-unknown-unknown --manifest-path crates/fetch-broker-wasm/Cargo.toml
cargo build --locked --release --target wasm32-unknown-unknown --manifest-path crates/fetch-broker-wasm/Cargo.toml --features candidate-host --target-dir crates/fetch-broker-wasm/target/candidate
cargo test --locked --test document_review
cargo test --locked --manifest-path crates/transfer-provider-tests/Cargo.toml --example review -- --include-ignored --test-threads=1 --nocapture
```

The transfer CI job also runs the native reservation tests and compares a
fresh module byte for byte with the compiler-pinned artifact. Reproduce the
comparison from the repository root with the pinned toolchain.

```sh
rustc +1.99.1 --edition 2024 --crate-type cdylib --target wasm32-unknown-unknown -C opt-level=z -C panic=abort -C strip=symbols -C lto=fat crates/document-preview/lib.rs -o target/preview.wasm
cmp target/preview.wasm crates/document-preview/preview.wasm
```

For the local drift check, building the unchanged source reproduced the
embedded SHA-256 digest `9dca3470ec75e8c2ca73d947d526a7126ca13d249dc884157b04c86873610e7c`.
Changing only the reservation ceiling from 64 to 63 in a temporary source
copy yielded `55d7636ec63f8b30714115c3267c7374c378e3f5d8891918c6f280983d2cd32d`.
The checked-in implementation retains the 64-reservation limit.

### Local evidence

Windows, headless Chrome 159.0.8154.113, fresh profiles, built-in PDF
viewer, synthetic salt marsh R2. [Service cases](../examples/document-review/acceptance.rs)
cover restart, lost state, cancellation order, replacement fencing, paging,
representations, access denial, validators and byte ranges. The
[browser driver](../examples/document-review/journey.rs) drops the actual
confirm response, remounts, recovers one attachment after one PUT and
exercises the published revision.

| Review path | Attachment | Preview and save |
| --- | --- | --- |
| Web/SES, fresh | Paired SSR, S3-compatible | HERON then REED, saved R2 |
| Shared WASM, fresh and hydrated | Paired fresh and SSR, alternate signer | Both passed |
| Immediate isolation, fresh and hydrated | Paired fresh and SSR, alternate signer | Both passed |
| Staged isolation, fresh and hydrated | Paired fresh and SSR, alternate signer | Both passed |

The hydrated paths use the SSR stream renderer. The driver checks distinct
colored banners in the main page area of captured pixels and counts frame
navigations separately from byte ranges. Check `heron.png`,
`reed.png` and `narrow.png` under the reported `test-output/D4-*`
directories. Compare the page marker, counts and saved revision. A
successful request alone cannot establish visible PDF rendering.
The journeys check frame identity across edits, response loss, stale
approval, fallback, focus return, revocation, narrow reflow, isolated
new tabs and downloaded bytes. The additional Web/SES keyboard case
checks native Tab entry and exit, Enter to close, accessible names in
the Chromium accessibility tree, 2× page scale, and simulated popup
refusal and disabled PDF support. Additional journeys cover recovery in all
seven attachment states, conflicting history, retry after reopening history,
late patch failure, session retirement and two concurrent actor viewers.
The two-tab journey rotates the session with a selected file, a held
prepare response on a retry, a pending helper download and an interrupted
second sign-in. It checks the physical cleanup receipt for held files and
counts attempted PUTs before server authorization. The keyed
fixture moves the live page-two viewer and forces a patch failure with
two identical inputs in one actor, including provisional deletion of the
original owner. The strict hydration host checks both
labelled placeholders before release and at replay confirmation. It first
rejects replay, then accepts a fresh page and checks two navigations.

This is local test evidence. Human screen-reader and native viewer
usability review, the R1 shipping selection, R2 candidate qualification
and B3 Safari, Firefox and Opera runs remain open. The example makes
no production authorization, general file scanning or proof claim.
