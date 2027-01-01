# T1.4 · Runtime handshake

The [opt-in adapter](../crates/transfer-runtime/src/lib.rs) connects the
[T1.3 broker](t1-transfer-lifecycle.md) to the two reviewed Wodget examples.
The earlier ee089bf experiment was reopened because a separately supplied
projection and host-chosen arguments could pass its tests. This revision
executes the checked selection handler, click action and continuation. It
uses synthetic input through `reviewed_simulation`. The
[T2 extension](t2-selection.md) uses `reviewed_image` for native input.
Only [T3](t3-transport.md) opts into uploads with `reviewed_transport`.
Ordinary builds still reject `local::file`.

## T1.4a · Checked author execution

The native [compiler entry point](../crates/transfer-runtime/src/package.rs)
requires the complete independent approval. The transfer checker resolves
the typed actions, activation event, click bindings and view expressions.
[Lowering](../crates/transfer-runtime/src/lower.rs) builds a closed program
for the [Rust executor](../crates/transfer-runtime/src/author.rs). The host
can supply physical facts and select a checked click. It cannot submit a
projection, retention mask, local handle, Stage, Finish or continuation.

The five paths share this executor in the helper. Local leaves exist only
in private Rust values. Metadata comes from the broker's approved row fields.
A successful picker binds the declared single record or list. Empty input
and cancellation deliver Cancelled. Invalid input and timeout deliver Failed
with a language-owned HostProblem code and retry disposition. A synchronous
handler can still read the pending flag of the parked action.
Evaluate the handler against a copy of committed state. Intersect reachable
leaves with the exact candidate generation. Publish its roots and writes
only on an accepted frame. Cancelled or failed delivery keeps the previous
generation. A committed replacement invalidates all previous aliases,
including those still present in another field.

A checked click evaluates its disabled guard, branches and argument expressions.
The executor separates the file from the canonical portable argument map
and parks the remaining statements with their lexical bindings. Commit
the candidate before Ready, cancellation or a settled release. Resume the
parked code once with the typed outcome. Native synthetic replies carry
an upload ID or read text. Invalid current replies settle through the broker
as malformed. A stale reply cannot release a newer reservation. The browser
has no physical IO entry point.
The private broker observes the exact authority and ticket before Issue.

The renderer projects checked text expressions in document order into a
single paragraph. Packaging, SSR and live rendering enforce the same
262,144-byte bound incrementally. The VM paths dispatch the compiler's fixed text setter
on a speculative VM and VDOM. Immediate and shared frames pass the DOM
broker. Staged 6C holds the HostSession ticket through acknowledgement.
Web executes a pinned SES or static text function. The DOM adapter applies
the synchronous batch and reports the exact count. It never receives roots.

This profile supports the [upload](t1-upload.wodget.txt) and
[local notes](t1-local.wodget.txt) examples, one transfer owner, inert
sibling slots, one active action, scalar and collection literals, field
access, option and outcome matches, find, presence and pending guards,
whole-field assignments and settled awaits. The picker and click controls
are represented by checked bindings. Full UI, save activation, generic
response schemas, provider-neutral resolutions and arbitrary Wodget
programs are outside the trial. The physical picker and accessible controls
belong to T2. Provider IO starts at T3. The simulation performs no browser
file access, transport, provider installation or durable storage.

## T1.4b · Recovery and cleanup

The [bridge](../crates/transfer-runtime/src/abi.rs) consumes one-use
predecessors. The [shell](../crates/transfer-runtime/assets/transfer.mjs)
uses an opaque per-offer callback. More than eight rows, malformed envelopes
or input over the bridge bound terminate the picker with a bounded failure.
A stale same-owner read settles unavailable and repeated release is harmless.
No wrapper table in JavaScript holds a generation alive.

Preparation failure rejects provisional delivery before DOM application.
Missing, partial, late or malformed acknowledgement retires the owner.
A clean rejection permits one recovery render where the backend allows it.
A rejected staged application follows HostSession retirement. Resume,
recovery and retirement carry the last outcome to the trusted observer,
including the public request correlation for Unknown. Never relay that
observer stream to a replacement actor. Closing denies admission while
bounded polls still report retired work and dispose resources. Drain on
every path, even without a frame, and schedule the next deadline. Synthetic
disposal is immediate. A physical registry must acknowledge actual disposal.

## T1.4c · Pairing

The deployment host supplies trusted pins and the
[bootstrap](../crates/transfer-runtime/assets/bootstrap.mjs). The bootstrap
checks the single CSP meta profile and requests the exact shell using browser
subresource integrity before evaluation. Serve the declared policy before
scripts. SES uses its evaluation profile. Static Web and the VM paths permit
WebAssembly compilation without general JavaScript evaluation. Additional
HTTP policy and the bootstrap itself remain deployment responsibilities.

Header schema 3 now binds transfer ABI 5 (ABI 4 at T2.1), the
compiled program digest (including native or simulated input mode and
the resolved source identity), owner slot order, binding, plan, shell,
renderer, CSP profile and helper. The transfer checker emits IR 62 for
explicit operation grants. Neutral transfer IR 63 is reserved and rejected
until the checker admits neutral resolutions. Web uses WTJS 2. VM uses
WIR1 version 14 containing an ordinary portable renderer. There is no
legacy fallback. These versions apply only to the private image. Pins do
not authenticate an operator or confer server authorization.

## T1.4d · Evidence

[Native traces](../crates/transfer-runtime/tests/handshake.rs) change the
author program and check changes in retained state, arguments and terminal
behavior. They exercise synthetic Issue and typed replies. The
[Chromium suite](../crates/transfer-runtime/tests/browser.rs) runs loopback
fixtures under both CSP profiles. Paired SSR derives escaped initial text
from the same image with empty roots and no activation controls. The fixture
compares the prepared paragraph with SSR, adopts matching nodes or rebuilds
a mismatched tree. Activation requires a fresh trusted click after commit.
The fixture DOM consumer covers only this text vocabulary.

[Disabled-feature evidence](../crates/transfer-runtime/tests/legacy.rs)
compares the complete default Web file inventory, sizes and SHA-256 hashes,
including HTML policy and feature metadata, plus shared and isolated WIR.
The [baseline](../crates/transfer-runtime/tests/common/14a92b2.json) came
from an isolated git archive of 14a92b2 running the same inventory function
on the ordinary projection fixture. It contains 469,488 Web bytes, 315
shared WIR bytes and 357 isolated WIR bytes. The binary asset map is empty.
This fixture is independent of the transfer renderer.

Run from the repository root with a local Chromium installation.

```text
cargo test --locked --manifest-path crates/transfer-runtime/Cargo.toml --test handshake --test legacy
cargo build --locked --manifest-path crates/transfer-runtime/Cargo.toml --target wasm32-unknown-unknown --release
cargo test --locked --manifest-path crates/transfer-runtime/Cargo.toml --test browser -- --ignored
```

Rebuild the helper after shell or runtime changes. The evidence is C1 test
coverage only. Runtime latency, broader browser support, formal assurance
and production acceptance remain open.
