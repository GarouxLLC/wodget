# Transfer execution and evidence

This is C1 test evidence for the opt-in paired profile. The language and
shipping gates remain in the [release plan](language-stability-plan.md).
A transfer app uses the paired helper even for WebStatic and WebSes. Ordinary
Wodget targets have no implicit file authority. A provider still has to
authorize every request independently.

## T5 · Effects and recovery

The [decision core](t1-transfer-lifecycle.md) owns ticket validity, budgets
and outcome certainty. The [runtime](../crates/transfer-runtime/src/abi.rs)
keeps the current invocation, continuation, step cursor and staged view
separate. The [exchange](../crates/transfer-runtime/src/transport/exchange.rs)
checks the approved route and consumes a step once. The host can execute
the returned operation and report its outcome. It cannot nominate a URL,
supply a different file index on completion or manufacture a continuation.

| Observation | Decision and visible consequence |
| --- | --- |
| Start frame rejected or stale acknowledgement | No release. Discard the proposal or retire on partial application. |
| Commit, then cancellation before dispatch | Settle without starting that request. Preserve evidence from earlier steps. |
| Issued step loses its reply, times out or is cancelled | Stop outstanding IO. Preserve uncertainty for any unresolved write. Never advance on a late callback. |
| Valid final response or definitive refusal | Settle once. A later cancellation cannot change that outcome. |
| Rejected final view | Use the saved outcome for the allowed recovery frame. Skip recovery on an unsafe projection. A partial or failed recovery retires the mount. |
| Owner loss or shutdown | Stop new work. Drain aborts, URL revocations, file drops and retirement observations. A new mount requires its own session. |

The cancel control requires a trusted event. Busy state belongs to the
host. The host removes private commands before calling observers. A failed
view can require explicit remount. The broker never resubmits a body or
queries remote history. Durable reconciliation belongs to D1.

## T6 · Deployment and tooling

Use the [review guide](t1-transfer-review.md) and the [fixture directory](../fixtures/language/transfers/).
For example, from the repository root use the following read-only report.

```text
cargo run --locked -- --target-profile=web-uix-1 transfer-requirements fixtures/language/transfers/read.wodget fixtures/language/transfers/read.policy.json fixtures/language/transfers/read.plan.json
```

Review each purpose, grant, limit, route and flow independently. Use
`transfer-check` with the same three arguments followed by the operator's
approval file. A generated report by itself grants nothing. LSP offers
completion and hover for `local::file`. MCP `describe_policy` accepts a
single `transfer` object containing inline strings `source`, `policy`,
`plan` and optional `approval`, each at most 1 MiB. The tool checks the
same documents without opening paths or installing a host.

Use [Deployment](../crates/transfer-runtime/src/package.rs) with the
helper digest, actor, slots and projection path. Choose exactly one method.

| Method | Inputs and host authority |
| --- | --- |
| `reviewed_image` | Selection and optional release. |
| `reviewed_transport` | Selection and an approved direct or delegated upload. |
| `reviewed_local` | Read with selection, save alone, or both. No network route. |
| `reviewed_combined` | Explicit local and upload profiles with shared picker identity and separate budgets. |
| `reviewed_simulation` | Synthetic facts only. Cannot operate a native picker. |

Use the exact shell and CSP from `Pins::assets` with the matching image.
The outer transfer image uses version 14 and helper ABI 7. Rebuild and
repin the helper, loader, shell, image, review documents and policy together.
Retire the old mount before switching. Roll back by restoring the entire
previously approved set with fresh instance, session and namespace values.
Do not transplant selections, queued activations or private grants. No
change to the ordinary WIR encoding or generic adapter catalog is required.
The existing compiler diagnoses unsupported standalone emission. Server
rendering emits the initial inert view only. An interactive deployment
requires adoption even when the initial text already matches.

### Evidence layers

| Layer | Scope | Remaining gate |
| --- | --- | --- |
| Rust decision core | Actor, ticket, accounting, expiry and certainty transitions | Synthetic traces only |
| Paired runtime | Checked transfer evaluator and five text projections with a private ABI | Ordinary emission remains disabled |
| Paired Chromium | Fresh mounts and streamed inert adoption, native selection, combined local operations and loopback uploads | Require completed browser and provider runs including teardown |
| Shipping backend | General WIR actors, shared siblings, full SSR and production shell | Pending integration and A1–A9 on every supported deployment |

The native host projects the committed authored status separately from
file contents. The SSR paragraph remains inert until adoption. A rejected
frame cannot publish a speculative status. Rebuild the synthetic review
fixtures for additional host sinks and obtain new operator approval for
changed manifests. Save handlers accept only the original activation event.
Missing save acknowledgement reports `save-unacknowledged`. An issued
request retains its result even if the handler or view fails. Polling URL
expiry never replaces an in-time reply or shortens its frame lifetime.

### Evidence map

**Validation status.** The final Windows Chromium run with the ABI 7
helper passed the runtime crate's 63 tests including eight explicit browser
tests, and the provider crate's 15 tests including seven explicit browser
tests. The provider recorders matched 30 successful uploads and 88 fault
traces. All groups completed teardown. These local results supersede earlier
incomplete runs. The [CI workflow](../.github/workflows/ci.yml) runs the
same gates on Linux. This record covers only the opt-in profile.

| Case | Checks and location |
| --- | --- |
| A1 | [Interchange](t4-provider-interchange.md) compares the same Wodget source against three independent loopback bindings. Five paths × fresh and hydrated × three providers define 30 expected successful transfers. |
| A2 | [Picker](../crates/transfer-runtime/tests/picker.rs) and [browser driver](../crates/transfer-runtime/tests/browser.rs) cover native input, limits, replacement, cancellation, inaccessible stale rows, keyboard and pre-adoption events. |
| A3 | [Admission](../tests/transfer_admission.rs), [handshake](../crates/transfer-runtime/tests/handshake.rs) and [decision core](../crates/transfer-core/) check separate grants, actor and session identity, expiry and step ownership. |
| A4 | [ABI tests](../crates/transfer-runtime/src/transport_tests.rs) and [local services](../crates/transfer-provider-tests/tests/interchange.rs) check rejected descriptors, expiry, headers, redirects, CORS, 409 and 412. |
| A5 | The same tests count physical writes, race cancellation and callbacks, reject duplicate acknowledgements and exercise partial application, disposal and next actions. |
| A6 | Drop the direct, preparation, PUT and confirmation replies separately. The browser failure matrix exercises eleven scenarios on all five fresh paths and on the three hydrated WASM projections. The decision tests also cover earlier and later interruption points. |
| A7 | [Transfer review](../tests/transfer_admission.rs) checks metadata, selection, content, control and payload provenance, including content passed through a helper and a derived value into a separate ordinary query. Removing an edge invalidates approval. [Type tests](../tests/file_transfer_design.rs) cover nonportable values. |
| A8 | [Legacy inventory](../crates/transfer-runtime/tests/legacy.rs) compares ordinary emitted artifacts against the pinned baseline. Handshake tests reject mixed bundles. CLI, editor and [MCP](../tests/mcp_server.rs) tests cover review tooling. |
| A9 | [Local tests](../crates/transfer-runtime/tests/common/local.mjs) exercise real File streams and actual downloads with synthetic text. The Rust driver compares file bytes and restricts observed network requests to fixture assets. |

All five paths use one Rust decision implementation. WebStatic and WebSes
project text, Immediate, Shared and Staged use their paired frame paths.
The test browser is Chromium on Windows. These are scoped transfer
projections. B3 still needs Safari, Firefox and Opera. Review of human
assistive technology behavior, live cloud deployment and R2 qualification
remain separate.

### Runtime inventory and assurance mapping

B24 includes the Rust core, paired ABI, private exchange, local decoder,
author evaluator and projection adapter. The trusted browser assets are
`bootstrap.mjs`, `picker.mjs`, `transfer.mjs`, the profile-specific
`transport.mjs` and `local.mjs`, the CSP and the host renderer. The
[registry](systems.json) lists these sources and executable evidence.
The host supplies trusted activation, File identity, clocks, stream and
network outcomes, DOM acknowledgements, isolation and cleanup. Browser
timing and ambient activation remain outside the flow model.

For [S1 review](t1-file-transfer-design.md#assurance-targets), map mediation
to A1/A3/A7, authority to A3/A9, destination to A1/A4, information flow to
A7, identity to A2/A3, revocation to A3/A5, implicit disclosure to A1/A7/A8,
dispatch integrity to A4–A6 and resource bounds to A2/A5/A9. These cases
add no proof obligations to existing verification projects.

## T7 · Independent local operations

Read requires a live file from the approved picker. Validate length before
opening a stream and bound every chunk by the remaining bytes. Retain one
bounded byte buffer and send the exact bytes privately to Rust. Reject
truncation, invalid UTF-8 and byte or UTF-16 overflow. A reply at the
deadline settles once as a failure without publishing the bytes. Remove one leading
UTF-8 BOM and preserve line endings. Only a complete successful value can
reach the continuation. Content provenance follows the value to later
operations. Review of an ordinary query does not install an additional
transport implementation.

Save evaluates the approved expression and guard from committed state.
The trusted activation is single-use. Validate a safe .txt basename and
the named text bounds, reserve URL capacity, request a UTF-8 plain-text
Blob download and remove the temporary anchor. Report only that the
request was made. The host revokes URLs on refusal, expiry and teardown.
The application learns neither a pathname nor whether the browser wrote
the file.

The combined fixture caps each read and export at 65,536 bytes, allows one
active read, charges up to 131,072 cumulative read bytes per actor and
limits it to one outstanding URL. File retention, dispatch and text budgets
are independent. These bounds exclude engine allocations, browser buffering
and user-authored state. No read or save issues a network request.

### Historical ABI 6 cost

With the locked size-optimized ABI 6 helper on Windows the uncompressed
WASM module was 1,831,701 bytes. The standalone bootstrap was 1,722 bytes
and picker CSS was 492 bytes. The selected shell includes only the IO
assets needed for the reviewed deployment.

| Paired shell | Bytes |
| --- | ---: |
| Selection | 23,210 |
| Selection and upload | 25,365 |
| Local text | 25,500 |
| Combined | 27,655 |

In six WebStatic Chromium runs (read, save and both, fresh and hydrated),
the helper's linear memory grew from 1,310,720 to 1,376,256 bytes, one
64 KiB page. This measures the tiny Unicode and malformed-input fixtures,
excluding browser heap, file storage and worst-case input. The ordinary
non-transfer fixture still matched the baseline artifact inventory and
hashes, with zero additional emitted bytes.

### Full-family regression requirements

| Findings | Regression and required observation |
| --- | --- |
| 1, 3 | Cross a URL deadline at each active predecessor, including delegated steps and cancellation. Retire before processing expired author work. |
| 2, 5 | Compare object URL creation and revocation around a delayed save. Reject a save view after one click and retain only the requested observation. Drop stale acknowledgements. |
| 4 | Overflow a resumed projection before a frame exists. Count one observation across recovery or retirement. |
| 6, 7 | Reject substituted save arguments, removed host sinks and omitted cancellation controls. Include retention and release in display dependencies. |
| 8, 9 | Activate focused remount by keyboard. Check live text after retry and recovery without announcing the file body. |
| 10 | Select equal names with different contents. Commit the surviving rows in the release segment and read the other identity even if the continuation is rejected. |
| 11, 12 | Classify CDP events before recording. Check request starts against activation timestamps, reject substituted IDs and scan for synthetic sentinels. |
| 13, 14 | Decode every delivered command before injecting faults. Check physical file counts after acknowledgement. Hold the PUT reply until the browser observes abort and exercise another selection. |
| 15 | Combine local operations and loopback upload in fresh and hydrated cases. Reject any extra request starts. Confirm process and server shutdown within bounded waits. |

The [CI job](../.github/workflows/ci.yml) builds the pinned helper and
executes the isolated suites. It checks explicit browser test counts. Each
case uses a fresh browser context. The driver reuses the group's process
and checks teardown when the group ends.

### Reproduction

Run from the root with a wasm32-unknown-unknown toolchain and a local
Chromium installation. Use only synthetic local data.

```text
cargo test --locked --test boundary_model --test file_transfer_design --test transfer_admission --test transfer_lifecycle --test cli_lsp_mcp --test mcp_server
cargo test --locked --manifest-path crates/transfer-core/Cargo.toml
cargo build --locked --manifest-path crates/transfer-runtime/Cargo.toml --target wasm32-unknown-unknown --release
cargo test --locked --manifest-path crates/transfer-runtime/Cargo.toml -- --include-ignored --test-threads=1
cargo test --locked --manifest-path crates/transfer-provider-tests/Cargo.toml --test interchange -- --include-ignored --test-threads=1
```
