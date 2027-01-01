# T3 · Explicit binary transport

The [upload app](t1-upload.wodget.txt) uses the same Wodget mutation for
direct POST and delegated PUT. The deployment chooses one reviewed binding.
This is an opt-in C1 runtime profile with local test evidence. No provider
installation or change to the default compiler is implied.

## Install and retire

1. Compile the exact source, policy, plan and independently approved report
   through [Deployment::reviewed_transport](../crates/transfer-runtime/src/package.rs).
   The compiler retains resolved routes from the checked plan. V1 accepts
   literal upload buttons, at most one await per click path, one file and
   scalar route fields, and a result record containing only `id:text`.
   It rejects mixed read, save and unrelated network operations.
2. Use `pins.assets(&image)` for the shell and exact CSP. Serve that policy
   before scripts, pin the image, ABI 7 helper and assets independently, and
   install with the [trusted loader](../crates/transfer-runtime/assets/bootstrap.mjs).
   Only the network shell includes the [Fetch adapter](../crates/transfer-runtime/assets/transport.mjs).
   Its connect policy adds the exact reviewed HTTPS origins to the existing
   self policy for assets. Origin permission alone never authorizes an effect.
   Old helper, shell or CSP pins require rebuilding the complete package.
3. Mount the host. A fresh trusted click on the live Upload button invokes
   checked author code. A selection, synthetic click or generic begin call
   cannot send bytes. The actor gets no port, File, request or fetch function.
   The trusted renderer commits the pre-effect frame first. The native
   picker and keyed Remove controls stay disabled during execution even if
   their author guards would otherwise permit changing the selection.
4. Close the host when retiring the owner. Close drains broker abort and file
   disposal. A timed-out job waiting for abort no longer contributes its
   expired deadline to the settled render. Late callbacks lose their controller
   or ticket. To disable
   transport, retire the generation and install a freshly paired
   `reviewed_image` selection package. A completed external effect persists.

## Wire contract

The [Rust exchange](../crates/transfer-runtime/src/transport/exchange.rs)
uses committed arguments, the matching private file slot and the reviewed
plan and step digests. It reserves and issues against the current broker
ticket. A new invocation requires a new activation. No automatic retry.

| Step | Request | Accepted reply |
| --- | --- | --- |
| Direct | POST original File with admitted media type | Bounded JSON result |
| Prepare | POST JSON with request_id, purpose, size and media_type | Private [descriptor](file-binary-transfer-spec.md#private-transfer-descriptor) |
| PUT | Original File, admitted content-type and if-none-match equal to `*`, credentials omitted | Approved status only, body cancelled |
| Confirm | POST JSON with request_id and upload_id | Bounded JSON result |

Direct and prepare carry the approved scalar route fields as sorted,
UTF-8 percent-encoded query parameters. A sanitized name is included only
with explicit disclosure. Confirm and storage never inherit those fields.
An application URL exceeding 8 KiB after encoding settles as
`Failed(Budget)` before reserve, with no network request.
Control requests use application/json. Preparation charges metadata and
serialized arguments against the control budget. Direct route arguments
have a separate 32 KiB serialization bound. The body budget counts only
the original file bytes. Oversized upload arguments settle as a budget
refusal without issuing a request. Application credentials follow the plan, either
`same-origin` or `omit`. Fetch uses CORS, redirect error, no referrer,
no store, no keepalive, and a separate abort signal per issued request.

Application replies must match the approved status set and byte limit.
The adapter streams strict UTF-8 up to that limit. Rust requires JSON
objects with exact named fields. Result IDs contain 1–128 visible ASCII
characters. Rust checks the preparation
correlation, body size, header set including case-folded duplicates, exact
HTTPS origin and staging prefix, one ASCII key, and an opaque query.
V1 requires the exact UTC form `YYYY-MM-DDTHH:MM:SSZ`. The broker caps the
lifetime and checks both clocks again at issue. The browser must serialize
the URL identically. A private grant is consumed once or discarded.
Storage success permits confirmation only. A missing or unusable reply
after a possible write yields uncertainty. Only a successful final decode
supplies an author result. The hosting page, browser, service workers,
network inspection and server logs remain trusted. Services retain
authorization, storage semantics, expiry enforcement and reconciliation.

## Regression evidence

Run the Rust tests and explicit Chromium suite from the repository root.

```text
cargo test --locked --manifest-path crates/transfer-runtime/Cargo.toml
cargo build --locked --release --manifest-path crates/transfer-runtime/Cargo.toml --target wasm32-unknown-unknown
cargo test --locked --manifest-path crates/transfer-runtime/Cargo.toml --test browser -- --ignored --nocapture --test-threads=1
```

The [ABI tests](../crates/transfer-runtime/src/transport_tests.rs) exercise
both protocols on all five projection paths and negative transitions.
The [loopback fixture](../crates/transfer-runtime/tests/common/https.rs)
uses ephemeral TLS keys and synthetic bytes in Chromium on WebStatic.
The test browser trusts only the additional ephemeral key for that run.
[T4](t4-provider-interchange.md) adds local provider interchange with
independent signing and storage implementations. [T5–T7](t5-t7-transfer.md) cover lifecycle evidence, the browser and
tooling matrix and explicit composition with local operations.
