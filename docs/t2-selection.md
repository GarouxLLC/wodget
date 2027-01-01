# T2 · Accessible native selection

The [example](t2-selection.wodget.txt) selects plain text files and releases
an individual row. Its [policy](t2-selection.policy.json) and
[plan](t2-selection.plan.json) have one selection profile with an explicit
release operation. The plan grants no read, save or network operation.
Unused mount ceilings do not grant capabilities.

## Try the local example

Build the helper, then export the fixed example into a new directory
under an existing parent.
Use synthetic files. Serve the exported directory on loopback as static
files with JavaScript modules served as JavaScript. The browser needs a
secure context such as localhost.

```text
cargo build --locked --release --manifest-path crates/transfer-runtime/Cargo.toml --target wasm32-unknown-unknown
cargo run --locked --manifest-path crates/transfer-runtime/Cargo.toml --example selection -- selection-example
```

The [sample export](../crates/transfer-runtime/examples/selection.rs)
uses WebStatic and a [fixed fixture report](t2-selection.fixture.json).
Do not reuse that report as an operator approval. A deployment must obtain
the actual operator's approval, trusted asset pins, mount epoch and scope.
Ordinary app builds still reject file values. No general deployment catalog
entry or provider transport is enabled by this opt-in route.

## Admission and resource ownership

1. After exact source, grant and plan matching, the
   [host schema check](../src/backends/web/activation.rs) admits a literal
   multiplicity and the declared single result or list. Only the named local
   file field plus optional name, byte size, MIME and stable public row ID
   are allowed. The synchronous picker handler passes the existing transitive
   effect checks. The ordinary file input and generic host adapter remain
   unavailable to authors.
2. The paired program binds the native or simulation mode, label, guard,
   limits and optional keyed action. ABI 7 requires a matching helper and
   shell. The native path offers no synthetic delivery callback. Create
   controls only after live adoption. Require an original trusted click
   on the bound button, active transient activation, a connected owner,
   current epoch and an available picker permit. No activation is queued.
3. The [browser adapter](../crates/transfer-runtime/assets/picker.mjs)
   owns a fresh hidden file input without a form, submission name, directory
   mode or capture. Native keyboard activation follows the same click path.
   The accept attribute is only a hint. Rust validates every candidate and
   charges the entire old and proposed generation before publication. MIME
   is a declaration. Neither file contents nor application-level file type
   are established by that declaration.
4. Rust strips path components, controls and directional overrides and uses
   a fallback for empty, dot or oversized display names. Names are text,
   never markup, storage keys or authority. Selection does not inspect
   file contents. Browser File objects stay in a private ordered table.
   The helper mirrors the order with private Rust leaves. On disposal the
   shell removes the physical reference before acknowledging the charge.
   An unaccepted envelope never reaches actor state.
5. A visible pending state offers cancellation. Native cancel, no files,
   explicit dismissal, validation failure, open failure, expiry or teardown
   clean up the input and its listeners. A cancelled or rejected replacement
   keeps the previous selection. The five-second timeout is specific to the
   example. The host cannot forcibly close an OS dialogue. Late events on
   retired inputs have no authority. Restore focus to the launcher or the
   next remove button. A single status region announces pending and terminal
   changes. Failed attempts associate the error with the launcher.
6. The [Rust row lookup](../crates/transfer-runtime/src/picker.rs) checks the
   current accepted identity, actor, live broker entry and unique membership
   in the keyed state list. It evaluates the reviewed release action and
   checks the exact file and operation before staging. The committed release
   revokes all aliases. The continuation updates the list. Deleting one
   duplicate name cannot redirect the next release to a different row.

## Reopened T2 acceptance criteria

- **T2.1** Count the maximum sequential awaits on each possible removal
  path, including continuations and nested matches. A set of permission
  names alone loses repeated invocations. Check the actual file and
  operation before staging, carry the binding through resume and forbid
  further suspension. Evaluate disabled conditions against committed
  state and the current row key. Unsupported control attributes fail
  packaging. The outstanding picker ticket disables keyed removal during
  replacement. Dismissal and expiry recompute the guards from actor state.
- **T2.2** Rust directs settlement and recovery. Finish the frames, drain
  disposal and reconcile the UI, including status and focus, before
  notifying native observers. Report a thrown value or rejected observer
  promise as `TRANSFER_OBSERVER` without embedding the original error.
  Never await an observer during activation. Intersect
  the ordered list from the checked view with the accepted inventory.
  Exclude stale, duplicate and mismatched keys. A cancellation handler
  may clear the visible list. That assignment does not grant a release
  operation or free the existing generation's charge.
- **T2.3** Subtract all held files and bytes, including retiring files,
  before presenting count, per-file and aggregate limits. A nonempty
  file needs at least one byte. At zero capacity, disable selection and
  direct focus to an enabled removal or the status region. If the app
  offers no usable removal, the host must start a new session to reclaim
  the retained selection. Each backend gets a fresh page. The streaming
  fixture withholds the end of the response until the browser reports
  trusted keyboard and pointer input.
  Repeat those inputs after installation before adoption and fallback.
  Require a new gesture to open the live picker.

## Evidence and remaining limits

Run the focused tests after the helper build above.

```text
cargo test --locked --manifest-path crates/transfer-runtime/Cargo.toml --test picker --test handshake --test legacy
cargo test --locked --manifest-path crates/transfer-runtime/Cargo.toml --test browser -- --ignored --nocapture --test-threads=1
```

The Chromium suite intercepts the browser file chooser using CDP. The Rust
driver supplies fixed local synthetic files. The browser dispatches input
changes from a real file input. The suite exercises cancellation via a
cancel event and explicit dismissal, plus an unanswered chooser through
expiry. It checks fresh mounts, paired SSR adoption, fallback, trusted
keyboard input, focus, announcements, invalid batches, repeated names,
same-file reselection, removal and disposal. CDP network evidence covers
the local fixture assets. The suite does not automate OS dialog chrome,
screen readers or other browsers. Real Safari, Firefox and Opera remain
under B3. C1 evidence only. T3 owns transport and T7 owns reads and save.

## Local measurements

One Windows run of the loopback suite with headless Chrome 159.0.8154.113
used the release WASM helper. Uncompressed asset sizes exclude the application
image, page, harness and optional SES runtime.

| Asset | Bytes |
| --- | ---: |
| WASM helper | 1,635,750 |
| Combined browser shell including picker | 18,345 |
| Bootstrap | 1,722 |
| Picker stylesheet | 492 |

Across 75 trusted keyboard activations on all five paths, synchronous click
handling took **1.0 ms median**, **2.8 ms p95** and **4.4 ms maximum**
(nearest rank). The fixture times from the capture listener to the listener
after the picker handler, including synchronous opening, DOM work and test
assertions. It excludes startup, user wait and subsequent delivery. These
figures describe one local run and do not isolate WASM crossing cost.

The largest browser-reported retained charge was 131,072 bytes. The native
Rust case reaches exactly 131,072 bytes with the previous and provisional
selections both held, then tests rollback and replacement. These charges
represent file lengths and do not measure browser memory allocation.

The [disabled-feature comparison](../crates/transfer-runtime/tests/legacy.rs)
matched the file inventory and hashes from `14a92b2` exactly. The ordinary
fixture still emits 469,488 bytes for Web, 315 bytes for shared WIR and
357 bytes for isolated WIR, a zero-byte change on each path.
