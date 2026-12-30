# Pre-Stage 6C implementation evidence

This is an in-progress C1 record for the [implementation specification](pre-stage-6c-dom-shell-spec.md). Promotion is pending. A native state transition, a compiled artifact and an observation in Chromium provide distinct evidence.

## 6C.0 baseline

The implementation worktree starts at `d0a3b10`. The [6B measurements](pre-stage-6b-benchmarks.md) record 130,156 minified bytes and 38,177 gzip bytes for mask `0x1000`, and 187,235 minified bytes and 52,151 gzip bytes for `0x1800`. These are historical numbers. Use matched local rebuilds for deltas.

The local pre-change build used rustc 1.99.1 on Windows and `cargo build --locked --release --target wasm32-wasip1` from each individual crate. The SSR browser driver reads the actor and broker under the respective crate targets. It stages those files in a runtime directory. The digest of an artifact loaded through a catalog must be checked separately from embedded default pins.

| Artifact | Local bytes | SHA-256 |
|---|---:|---|
| actor_wasm_runtime.wasm | 682,948 | `8db149ee2edc920a80f2254764dde90e470667fd77fc04eec889ea109a8246b0` |
| fetch_broker_wasm.wasm | 311,533 | `4f4d710ae8ad8f1b87caba08fadc9f735d5cbf53f38eaa882631a431fa2ad048` |
| gateway_capability_wasm.wasm | 113,082 | `0eca318ab4505b38401acc3aa7d181f62a73790859b5df104fdedf7f2ef3cb32` |

The broker differs from the recorded 6B artifact (312,317 bytes). Preserve both identities until the build configuration and pin provenance have been reconciled. The first browser run lacked the unknown-unknown broker and document artifacts, and could not connect to Chromium in the sandbox. Exclude that run from timing comparisons.

### Reference paths to exercise

All paths below refer to the original isolated Rust emitter fragments under `src/backends/wasm/dom_shell/`. Masks identify representative cases. Check the actual emitted profile in each run. Capture actor binding, turn, intended work, ordinal result, applied count, published telemetry and remaining handles. Do not record user payloads or credentials.

| Entry points | Scenario and expected order | Owner after migration |
|---|---|---|
| `core.rs` mount helpers and `applyFrameForActor` | CSR 0x1000, initial mount before listener activation, headless and per-slot roots | Host session and DOM executor |
| `installDomListener`, `dispatchJsonEventForActor`, queued strict events | Click and native validation in 0x1000, held edit replay in 0x1800. Apply synchronous flags before frame application. | Browser event capture, bound actor, session |
| `deliverResponse`, tagged delivery, `deliverError`, `caps.rs` response handling | 0x1600, preserve successful, rejected and late result dispositions including any output on actor error | Broker effect coordinator |
| `brokerStep` wrappers for Enter, Open, Issue, Deliver, Return, Cancel, Dispose | 0x1600, preserve legal call order and terminal cleanup, never repeat a dispatched mutation | Broker session and existing admissions |
| `drainRelayQueue` store batch, single update and invalidation | 0x1000, transaction admission before ordered deliveries, reader fault isolated, deferred cancellation before dispatch | Broker relay drain |
| `hydrate.rs` preparation and `decodeHydrateEffects` after store or response replay | 0x1800, no live publication from replay, preserve replay cursor and matching | Hydration coordinator |
| `adoptSubtreeBeforeHydrateFrame`, final hydrate, fallback mount and snapshot delivery | 0x1800, confirm before activation in strict mode, preserve approved non-strict recovery | Gate and browser walker |
| `applyFrame` live containment checks, activation, sync, stats and hooks | Reparented anchor, focus reentrancy, adapter replacement, partial write and cleanup. Review logged skips individually before changing failure semantics. | Staged ownership and live host checks |

## 6C.1 staged ownership

The ordinary and staged paths share the existing validation walk. The focused native suite in `crates/fetch-broker-wasm` passed 21 cases including the four new `staged::` cases in `dom_hydration_broker`. They exercise wrong and duplicate tickets, both actors using local node 7, release of nested handles, every failed prefix of a five-command frame, disposal, incomplete acknowledgement and error-index parity with the immediate wrapper. This run preceded the addition of the candidate wire exports.

## 6C.2 protocol experiment

The re-run with `cargo test --locked --features candidate-host --test dom_hydration_broker --test host_wire` in the broker crate passed 21 DOM cases and three independent wire cases. The latter cover the timer release bytes and acknowledgement, malformed framing, protocol selection, request limits and pre-application rejection of an unsupported intent.

Local release builds for `wasm32-unknown-unknown` measured 293,814 bytes without candidate exports and 300,389 bytes with them (SHA-256 `b7bcd3eec76c21777487a249c5b115af1786239ce30a0d34c5d6ed6eceb89177`). Both include the refactored validator. The difference of 6,575 bytes isolates the incremental fixture exports and their reachable code in these builds. It excludes the JS bridge and any changes to the underlying validator since 6B.

Reproduce the browser experiment from the worktree root with the following commands. The separate target directory prevents the candidate from replacing the default broker.

```powershell
Push-Location crates/fetch-broker-wasm
cargo build --locked --release --features candidate-host --target wasm32-unknown-unknown --target-dir target/candidate
Pop-Location
cargo test --locked --manifest-path crates/wodget-ssr/Cargo.toml --features candidate-host --test pre_stage6_browser cdp_staged_ -- --ignored --test-threads=1 --nocapture
```

Use the `candidate-host` Cargo feature for the broker in a separate target directory. The initial fixture uses the 12-byte WHST envelope, isolated profile 1, a counted slot table and one pending ticket. The maximum request is 16 MiB plus 64 bytes. Command capacity is bounded by the actor frame ceiling plus 14 bytes per possible command and four bytes per possible release of a prior or newly allocated node. The timer recording sink consumes only acknowledged work. No real provider is involved.

### Decision on frame representation

The first release measurement showed a median of 156.6 µs for staging a 256 KiB text write compared with 17.3 µs for immediate validation. That projection copied 262,162 bytes. For validated CreateText and SetText operands at least 1,024 bytes long, the broker now returns the node ID and a byte range into the stable host-owned frame. The browser checks the range, decodes strict UTF-8 during synchronous preflight and retains no view into the frame. A golden case covers both opcodes and a following inline operand.

Run `cargo test --locked --release --features candidate-host --test dom_hydration_broker benchmark_projection_and_finish -- --ignored --nocapture` inside the broker crate. The driver alternates both paths on freshly populated 1,000-row fixtures for ten warmups and 100 measured pairs. Timings below cover native Rust validation and projection through finish. They exclude the browser, JS decoding, WASM transfer and paint. The immediate path returns only status and count.

| Update | Input bytes | Projected bytes | Immediate p50 / p95 µs | Staged p50 / p95 µs |
|---|---:|---:|---:|---:|
| Single text | 52 | 21 | 1.5 / 3.9 | 2.1 / 4.2 |
| 256 KiB text | 262,193 | 22 | 14.2 / 30.6 | 14.1 / 31.3 |
| Reorder 999 children | 13,027 | 21,978 | 666.9 / 1,498.6 | 661.2 / 1,647.5 |
| Remove 1,001 nodes | 45 | 4,022 | 461.6 / 876.4 | 431.7 / 1,473.8 |

The removal tail varies substantially across runs. The initial staged p95 was 740.1 µs. Investigate repeated subtree churn and allocator cost in the full workload comparison. Keep the compact text descriptors and continue candidate work. These observations do not clear the interaction or memory gates.

The descriptor-enabled candidate broker measured 300,487 bytes (`5686d024b69dc6a6529bc5e963997131135166005c4c6c0444ce5c6eb1958586`, wasm32-unknown-unknown). The release DOM suite passed 22 cases, the wire suite passed three, and the ignored native measurement ran separately. All 12 existing Chromium cases passed across runs after building the required targets and running outside the sandbox. The staged-listener case needed a separate retry after a navigation timeout.

### Browser fixtures

The partial-write fixture uses the actor encoder and an actual DOM. Its first two turns require four broker steps after Bind. The successful click changes text, inserts before a sibling and records timer 42 once. Externally removing the anchor causes a partial-write failure. The failed frame releases no timer. Both paths check that no old callback fires after release and the root is empty.

The separate compiled counter exercises 100 warmup clicks and 40 interleaved groups of 25 clicks per path. Both rendered 1,100, with 2,203 broker steps and 299,885 channel bytes for the candidate through the measured turns. The early prototype used different actor targets and measured 32 vs 40 µs median batch means. After reusing small response storage and simplifying message writes, the same-WASI-actor run measured 48 vs 40 µs. The reference path includes the full shell, while the fixture uses a direct binding and synthetic pointer payload. Treat these as feasibility samples. They cannot isolate the effect of the optimization or establish end-to-paint percentiles.

## 6C.3 integrated CSR candidate

The development-only local bundle API checks the exact broker version export, input and step signatures before it atomically changes the shell digest, runtime files and manifest. A second attachment of the original runtime fails. The original bundle stays usable after failed selection. The staged WASI broker measured 320,889 bytes (`13d0e9ec9583ab286ce84737b65d09c978f19879aff2efa108099193c94cc769`). The 6B actor is unchanged.

The first integrated two-actor Chromium run produced 103 callbacks for 103 validated frames on both raw and minified builds. Independent counters finished at 100 and 11. Unmount removed both buttons and the detached click produced no callback. The initial raw shell was 247,520 bytes and minified JS was 130,854 bytes before the nested focus queue. The duplicate JS tree and isolated raw frame parser are absent. The existing loader, relay pump, transport, optional adapter loading and hydration-related helpers still contribute substantial fixed cost. This increment does not establish a shell size improvement.

The channel suite added an empty live frame, failed rebind and stale turn. The emitter tests passed across the 12 cached variants and rejected every mask outside the candidate selection. During application at most 256 noncancelable focus observations are retained including those appended during the drain. A callback whose listener was replaced or whose owner was retired is discarded. A nested synchronous event that requires actor execution interrupts the mount. Treat that behavior as a rollout blocker pending browser parity. The test-only timer fixture remains profile 1.

### Paired full-shell measurement

Run `cdp_staged_measure_mounted` in the candidate-host Chromium harness. It alternates order for 100 pairs of mounts on one local page with identical compiled actors, measures 10 synchronous button clicks per mount, checks both counters, then unmounts. Modules are imported before timing. Warm module caches, the no-store HTTP server and runtime compilation all affect this result. It measures neither initial network transfer nor time to paint.

| Revision and profile | Minified JS bytes | Mount median / p95 (ms) | Click median / p95 / p99 (µs) |
|---|---:|---:|---:|
| 5d81e20 immediate | 130,240 | 26.4 / 49.5 | 100 / 200 / 300 |
| 5d81e20 staged | 131,737 | 26.2 / 39.5 | 100 / 200 / 400 |
| 6C.4a timer comparison, immediate | 130,237 | 21.97 / 38.655 | 50 / 165 / 240 |
| 6C.4a timer comparison, staged | 119,083 | 21.875 / 36.365 | 65 / 230 / 430 |

The first measurement was quantized to 100 µs. The second uses cross-origin isolation for the measurement page only. Both first mounts reported 131,072 bytes of broker memory. The first timer candidate broker was 352,188 bytes (`4e30f24ecebcba96712d91cdd9918f1fd145ea51bdfa634777bf50f1bdc4711d`). It excludes the later host subscription changes. The second series missed both click tail limits. Investigate the cost of repeated short-lived mounts separately from sustained updates. The Chromium fixture for partial insertion timed out at navigation and passed on its own retry. The measured runs completed with no retained terminal mappings.

## 6C.4a effect identity

The broker now prepares rows and delayed cancellations with the DOM delta. Profile 2 publishes opaque handles. The browser binds timers and host resources to these handles. Native coverage includes duplicate local IDs across actors, cancellation in the creating frame, replacement, late callbacks, observation during prepare, a persistent watcher receiving multiple values and a terminal error, and the exact row and exhaustion limits. These are C1 cases. Browser coverage of asynchronous cancellation and the relay drain is still required.

The follow-up at `d8cb932` reused WASM memory views until growth, avoided array callbacks for telemetry and skipped empty local resource lists. The staged shell was 121,371 minified bytes with the new host operations. The paired reference measured 130,237. Mount median / p95 were 20.495 / 34.435 ms reference and 20.715 / 35.81 ms staged. Click median / p95 / p99 were 50 / 170 / 305 µs reference and 60 / 205 / 330 µs staged. The p95 miss persists. The live event fixture exercised click, composition, keydown, form submission, shortcut interception, history navigation and removal. It ended at eight commits with zero faults and zero terminal mappings.

## 6C.4b relay candidate

The WASI broker measured 382,252 bytes (`8911c6fc64e5bb2910d94e12066767ec146973a9dd61cb317a3c73f608dd2dd0`). A native fixture exercises implicit grouping and explicit transaction 7, two writes to one field, recursive work, deferred timer cancellation, wrong cursors, and an empty final queue. The budget test covers exact and one-over counts and bytes. The initial browser run exposed a reserved dictionary tag and a reference-only cleanup call. After correction, Chromium delivered 40 transactions containing 80 writes. The synthetic actor trace was exactly 40 repetitions of writer 0 then readers 1 and 2. The first reader saw every combined result from dark1 through dark40, with no intermediate value. There were zero faults, terminal mappings or mounted children after cleanup. Snapshot eligibility during SSR recovery and dense fan-out costs remain open.

At `5740973` all six staged Chromium cases passed. In 100 alternating
pairs the reference and staged mounts took 21.06 / 38.57 and 21.30 /
35.53 ms at p50 / p95. Click p50 / p95 / p99 were 55 / 195 / 310 and
65 / 230 / 355 µs. The staged click tails missed both limits. The
two-actor staged shell measured 225,136 raw and 121,954 minified bytes
against 130,279 minified reference bytes.

## 6C.4c transport candidate

The candidate WASI broker measured 411,005 bytes
(`4d9dbc8a0809d86e57436f03e0ecff27b271248a1389b4294b8f0ccc37bf8ab6`).
Native tests cover out-of-order attempts, duplicate refusal, budget
exhaustion, split UTF-8, incomplete tails and EOF credits. The browser
uses synthetic responses and a locally built gateway capability. A
direct query followed by a mutation sent two requests on success,
refusal and lost reply. Disposing during the query sent one. The
injected WASM query and JS mutation each sent once and classified a
lost mutation reply as `unknown_completion`. With the chat policy and
a minimal stream actor the item counts were 2 for split UTF-8, 0 for
truncated UTF-8 and 1 for cancellation. All completed cases reported
zero active or terminal mappings. The full chat example failed to
compile at its dynamic attribute on line 41 and is outside that evidence.
The follow-up to `23a6bf9` registered neutral evaluator tables once
per route at bind. Native C1 evidence compares an HTTP 403 refusal
with the original evaluator and rejects kind changes and replacement
rules. Both transport browser fixtures passed again, as did the
non-ignored WASM target suite and all 12 emitter checks. The two
browser fixtures do not exercise a provider-neutral rule table.

The nine staged Chromium cases passed together. For the two-actor
mask the staged raw / minified shell measured 226,714 / 122,876 bytes.
In 100 alternating mount pairs p50 / p95 measured 15.57 / 28.875 ms
reference and 15.54 / 25.785 ms staged. Ten clicks per mount yielded
40 / 115 / 210 µs reference and 50 / 130 / 230 µs staged at p50 /
p95 / p99. The p95 regression was 13%. In a separate sustained run
of 100,000 updates per profile, alternating blocks of 1,000 clicks,
the respective values were 15 / 30 / 85 and 15 / 30 / 75 µs.
Both reached 100,002 frames with no unintended dispatches, live
effect mappings or remaining mounted children. Sampled high-water
WASM memory in each was 524,288 actor bytes and 131,072 broker bytes.
This excludes native DOM and JS heap. Compilation was concurrent with
the run. Repeat the short-mount comparison under quiet conditions.

## 6C.5 hydration and recovery

The candidate following `e8919c7` passed the native broker suites
(90 passed, one ignored) and strict broker Clippy. The hydration cases
exercise early swap validation, stale tickets, binding after the exact
acknowledgement, replay matching, replacement generations, bounded held
work and strict rejection. The staged browser suite exercised six
isolated SSR cases. The two-actor fixture suppressed clicks while binding
and during confirmation. After release the count advanced once.
Replacing the mismatched second actor preserved the first button and
made no extra request. The other cases cover staged listeners, structural
mismatch, long input, edits during 300 ms preload and streamed templates.
For the last case the initial non-strict run propagated the rejection.
Moving scratch validation ahead of the first actor allowed clean CSR
recovery. Strict confirmation still rejected the tampered template.

### First size audit

The ignored `export_shell_audit` library test writes fresh output to
`target/6c-audit`. These are measurements before the subsequent loader
and lifecycle split. Gzip uses .NET GZipStream with Optimal compression
on individual artifacts. The generator contributes 1,374 raw bytes of
schema and constants per staged variant. The handwritten counts include
the bridge and comments and exclude its generated switch and constants.
Treat each row independently. The SSR variant includes the CSR runtime.

| Profile and mask | Raw | Minified | Gzip | Nonblank handwritten lines |
|---|---:|---:|---:|---:|
| Shared 0000 | 200,336 | 103,949 | 31,934 | 4,720 |
| Shared 0800 | 286,998 | 149,831 | 43,141 | 6,705 |
| Immediate 1000 | 255,453 | 130,279 | 38,687 | 5,977 |
| Staged 1000 | 228,926 | 124,296 | 38,621 | 5,371 |
| Immediate 1800 | 366,734 | 187,250 | 52,815 | 8,525 |
| Staged 1800 | 313,501 | 169,759 | 51,222 | 7,385 |
| Immediate 17e0 | 463,338 | 222,766 | 61,696 | 10,861 |
| Staged 17e0 | 418,814 | 210,271 | 60,338 | 9,791 |
| Immediate 1fe0 | 574,677 | 279,575 | 76,292 | 13,410 |
| Staged 1fe0 | 503,409 | 255,646 | 73,029 | 11,805 |

The local WASI actor compressed to 252,287 bytes. The reference broker
compressed to 99,537 bytes and the 466,618-byte candidate
(`94f3e9ea5ef8cd1bc5267853f83860668d8ab5a9362dfedbeaf027cfc3c99fc5`)
to 140,549. The minimal CSR subtotal increased from 390,511 to 431,457
bytes (+10.5%). This subtotal excludes manifest, WIR, page and stylesheet.
No rich adapter is needed for the counter. The increase alone warrants
investigation before promotion. No size target has been relaxed.

### Buffer reuse and scaling

The first staged implementation retained the projection while copying it to
the broker output. Peak sampled WASM bytes for 1,000 cells were 2,686,976
immediate and 3,080,192 staged (+14.6%). The live frame path now borrows
the output allocation and reserves the ticket prefix. Failure discards
the entire buffer. The mount-local JS readers also separate frame replies
from observations, so a stats read cannot overwrite an outstanding ticket.

The following paired CDP run used the 468,232-byte staged WASI image
(`0b7dd526338ad1b83e636eac43b620426461708228ef1cbb2c568e5546a08bf7`).
The 130,627 / 119,888 byte minified counter shells include the startup
split. In each row 100 alternating pairs issued ten synchronous updates
per mount. Each list sample includes insertion, reversal and removal.
Times are immediate / staged, with three percentiles in each cell.
These runs overlapped builds. Use quiet paired repetitions for promotion.

| Workload | Mount p50/p95 ms | Update p50/p95/p99 µs | Peak WASM KiB |
|---|---|---|---|
| 1 actor | 15.00/31.99 → 15.75/34.60 | 30/90/120 → 40/100/150 | 384 → 384 |
| 2 actors | 15.25/31.28 → 15.92/31.32 | 35/95/130 → 45/105/165 | broker 128 → 128 |
| 8 actors | 20.93/31.68 → 21.28/34.31 | 40/100/160 → 45/115/190 | 2,176 → 2,176 |
| 32 actors | 52.07/63.99 → 53.15/66.02 | 35/115/150 → 40/130/200 | 8,384 → 8,384 |
| 64 actors | 92.20/107.24 → 92.10/107.93 | 30/120/145 → 40/135/165 | 16,576 → 16,576 |
| 32 actors sharing two fields | 52.73/77.60 → 52.62/72.59 | 790/1490/2230 → 590/1230/1750 | 8,384 → 8,384 |
| 1,000 cells | — | 5500/7135/8675 → 5470/7260/8325 | 2,624 → 2,752 |
| 100 rows | — | 1960/2715/3380 → 2055/2910/3435 | 640 → 640 |
| 500 rows | — | 9700/12490/15390 → 9975/13060/15010 | 1,600 → 1,664 |
| 2,000 rows | — | 28645/39845/45600 → 29040/42000/52870 | 5,312 → 5,632 |
| 100,000 sustained clicks | — | 15/20/40 → 15/25/40 | 640 → 640 |

The dense fixture counted the writer once and each of the 31 readers once
per click, with 352 frames after ten clicks including mount. All scaling
cases finished without active or terminal mappings or residual children.
The sustained run ended at 100,002 frames per mount. Peak WASM now meets
the 10% threshold on these rows. Dense relay timings improved. Small
click p95 and p99 and the 2,000-row list tails remain over budget.

### Integrated confirmation and compatibility

The host prepares the replay plan from store batch keys and effect rows
before replay begins. Rust charges adjacent nonzero store groups once
and each standalone update or response once, caps the plan at 1,024
steps per actor and rejects inspection with outstanding steps. The
six focused Chromium cases passed with this implementation. They cover
strict release, early swaps, structural recovery, slow preload edits,
long values and staged event delivery.

The two ignored Chromium cases in `tests/wasm_target.rs` passed with
`WODGET_TEST_STAGED_HOST=1` and `WODGET_BROKER_WASM` pointing at the
candidate WASI binary. They exercise JS and WASM capabilities, neutral
admission, refusals, delivery loss and the standalone generation served
by the CLI. The aggregate malformed-WIR controls use the shared profile.
The isolated controls load their own pinned actor slices. The standalone
case imports the page's selected generation and loads the separately
served third-party capability at its root URL. These checks exercise
observable behavior. Capability drivers still own response decisions in
JS. The parity suite enumerates 23 current HostAdapter variants. Track
the specification's reference to 28 separately from that enumeration.

### Event, delivery and runtime identity checks after `ac867da`

Rust and the browser share an ordered declaration of all seven native
DOM event payloads. The Chromium live-event case compares eight literal
little-endian byte strings, including both optional number cases, with
the generated browser output and the independent actor decoder. The
rebuilt WASI actor still matches the 6C.0 digest. The reentrancy case
observed commits 1, 2, 3 for mount, text change and nested focus. A
cancelable nested click or unmount inside the text write left only
commit 1. Remount restored the first sequence. The nested click is a
fail-closed behavior change requiring review.

The staged parity run exercised document codecs, both editor harnesses,
standalone editor export, and the services, form controls, clipboard
and NDJSON case. All five passed. The relay reply fixtures then rejected
incorrect recipient, generation, turn, entry, cursor and duplicate frames
and checked explicit empty, error and trap outcomes. The corresponding
browser case observed [0, 1, 2] forty times, 80 writes and no terminal
mappings. Both readable and minified bundle cases rejected a missing
or wrong host version and an immediate shell with a staged manifest.
Each valid case committed 103 frames including 101 clicks.

### Paired startup and compilation

The first `host::measure` runs used the event writer revision before the
relay reply key. The staged WASI broker was 455,323 bytes (140,026 gzip),
SHA-256 `6fa1ee830e6b6a9a0eecd20165ded8c23e27d7bebeafcae3305c45e185f481a8`.
Each profile used its own local origin. The driver fetched a fixture page
and stylesheet, imported the shell and timed mount with the actual
manifest, actor slices and WASI loads. Resource Timing measured uncompressed
response bodies for the first and next mount. The server sends
`Cache-Control: no-store`. The second mount reuses the imported module.
These totals exclude browser transfer headers. The strict fixture uses
the rendered page as input. Its separate streaming script and parser
are covered in the streaming suite. Neither case loaded a rich adapter.

| Scenario | First / repeat body bytes | Mount p50 / p95 ms | Peak WASM KiB |
|---|---:|---:|---:|
| CSR 1000 immediate | 1,132,259 / 1,001,064 | 16.3 / 38.4 | 640 |
| CSR 1000 staged | 1,265,371 / 1,144,879 | 17.3 / 37.1 | 640 |
| Strict SSR 1e00 immediate | 1,285,169 / 1,017,226 | 16.8 / 38.1 | 640 |
| Strict SSR 1e00 staged | 1,405,449 / 1,161,066 | 17.2 / 39.8 | 640 |

All 100 pairs per scenario mounted, clicked once and unmounted without
residual children, terminal mappings or unexpected dispatch. Strict
confirmation occurred once per mount. Mount p95 passed in this run.
The minified 1000 JS sizes were 131,195 / 120,492 bytes and gzip sizes
39,014 / 37,892. Combined with both WASM images, the compressed
subtotal grew from 390,838 to 430,205 (+10.1%). The 1800 shells were
188,166 / 170,130 minified and 53,143 / 51,535 gzip.

The debug Rust driver times compile plus local attachment including
file reads. One cold sample precedes 100 alternating warm pairs.
Caching minified JS alone yielded 13,451 / 15,166 µs CSR median and
16,237 / 19,785 µs SSR median. Caching each generated digest alongside
its immutable source brought CSR p50/p95 from 13,481/15,081 to
13,819/15,972 µs and SSR from 17,272/19,673 to 17,215/20,098 µs.
Those pairs met both compiler thresholds. The per-file ABI and digest
checks for runtime inputs still run at attachment.

## Promotion ledger

| Increment | Status |
|---|---|
| 6C.0 | Local artifact identities recorded. Matched performance series pending. |
| 6C.1 | Native handoff and error parity cases passed. |
| 6C.2 | Proceed with the candidate using range descriptors. Keep the previous default. Revisit tail latency before promotion. |
| 6C.3 | Integrated minimal isolated mask in progress. Broader event, surface, failure, size and timing gates remain open. |
| 6C.4 | Timers, relay drain, transport and neutral routing exercised. Capability response ownership and click tails remain open. |
| 6C.5 | Staged replay, adoption and recovery implemented. Broader coverage and review remain open. |
| 6C.6 | Blocked by size and interaction tails. The default remains immediate. |
