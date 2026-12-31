# T1.4 · Runtime handshake

The [opt-in adapter](../crates/transfer-runtime/src/lib.rs) connects
[T1.3](t1-transfer-lifecycle.md) to a synchronous host turn. This is a
pre-IO integration path. Normal language builds continue to reject
`local::file`. There is no user file access, provider installation, signed
descriptor, transport or durable storage in the browser harness.

## Pairing and ownership

The native `Deployment::reviewed_image` entry point recomputes
`transfer::reviewed_binding` before it builds
a [deployment image](../crates/transfer-runtime/src/package.rs) with a
separately compiled portable view and pins the complete image, module,
shell, path, plan and IR generation independently. The typed Rust builder
and synthetic fixtures are trusted host code. Neither a package digest
nor a valid pairing establishes operator identity or server permission.

The schema-2 header names `transfer.local.v1`, transfer ABI 1, IR profile
62 or 63, the ordered actor slots and the owning actor, the exact lowerings
of the reviewed actions and ports, and the view digest. The VM envelope
uses WIR1 version 14. Its embedded portable renderer uses the existing
WIR generation. No local tag is added to the ordinary value codec.
Web uses a WTJS envelope. Replacing any part requires a new paired set.
No legacy retry is permitted. These version allocations apply only to
the opt-in path and do not promote the shipping compiler or runtime catalog.

Install a fresh instance per reviewed owner with a unique mount epoch
and authenticated scope. Only trusted host code holds the returned
`Caller`, helper exports, approval, current tickets and private slots.
Never pass these into an actor. The current compiler review admits one
transfer owner. A shared WIR program can contain other portable actors.
The loader checks their names in order and selects the bound actor.
Isolated WIR must bind exactly one matching actor at its global index.

## Publication

1. Mount or reconstruct an empty view. Gate activation until live DOM
   adoption is acknowledged. SSR uses only the ordinary projection. Omit
   controls, local roots, activation queues and private messages from SSR.
   Discard old state on fallback and require a new trusted click.
2. The host accepts a picker envelope into a provisional row set. The core
   returns only approved metadata and opaque identities. A retained mask
   refers solely to positions in this candidate. Publish selected roots only
   after the exact frame acknowledgement. Keep private slot numbers fixed
   until replacement even as individual roots are released. The [Web host](../crates/transfer-runtime/assets/transfer.mjs)
   uses empty frozen wrappers with a private map. The VM adapter uses a
   redacted `Local` variant separate from portable values.
3. Stage the settled operation and its immutable argument context. Keep
   the continuation parked through render. Apply synchronously and acknowledge
   the exact owner, serial and patch count once. A successful commit can
   return Ready. Reserve and issue remain separate T1.3 decisions.
   The browser bridge serializes one active action per helper in this
   trial. The host passes the exact previous observation for each action
   callback. Old observations cannot advance another continuation.
4. Before application, render failure discards speculative state. After
   application starts, partial, malformed or lost acknowledgements require
   retirement when publication is uncertain. A rejected 6C application
   follows HostSession retirement. Recoverable failures permit one recovery
   render. Preserve previous terminal evidence and drain on close.
5. The host pumps `poll` to completion and schedules `deadline` between
   turns. Discard orphaned candidate envelopes and acknowledge physical
   disposal only when complete. The browser adapter schedules a wake and
   passes asynchronous status to the trusted observer. The synthetic WASM helper holds no physical
   objects and acknowledges disposal immediately.

[VM preparation](../crates/transfer-runtime/src/view.rs) clones the VM and
VDOM for this experimental path. Shared and immediate execution validate
against a candidate DOM namespace. Staged execution keeps the exact
`HostSession::prepare` ticket through `finish`. Portable projections cannot
install providers or release independent effects. Web runs a pinned SES
projection or compiler-supplied static function. Its trusted renderer
prepares a separate transaction with apply, commit and rollback callbacks.
The application callback must return synchronously. It must not initiate IO.

## Evidence and limits

[Native traces](../crates/transfer-runtime/tests/handshake.rs) use reviewed
plans and synthetic facts. The [browser suite](../crates/transfer-runtime/tests/browser.rs)
drives real Chromium clicks on loopback, applies a small text projection
and tests cancellation, rollback and retirement. Its command consumer
covers only the fixture vocabulary. The pinned SES asset is unchanged.
The browser exercises the handshake through Ready and cancellation.
Only the Rust traces emit a recorded Issue command. The deployed language
still needs general action lowering, the physical picker and file registry
(T2), provider IO (T3), conformance and measurements (T4–T7). The host
owns authentication, projection correctness and all physical effects.

Run from the repository root with a local Chromium installation.

```text
cargo test --locked --manifest-path crates/transfer-runtime/Cargo.toml --test handshake
cargo build --locked --manifest-path crates/transfer-runtime/Cargo.toml --target wasm32-unknown-unknown --release
cargo test --locked --manifest-path crates/transfer-runtime/Cargo.toml --test browser -- --ignored
```

Rebuild the helper after any shell or runtime edit. A mismatched pair is
expected to fail. The disabled-feature check compares ordinary Web files
and WIR bytes before and after pairing. The optional helper is absent from
ordinary bundles. The fixture measured 469,488 Web bytes and 315 shared WIR
bytes in both cases. This check does not measure runtime latency. These are
C1 tests, with no new formal assurance or production acceptance.
