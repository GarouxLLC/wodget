# Pre-Stage 6C implementation evidence

This C1 record tracks the [implementation specification](pre-stage-6c-dom-shell-spec.md). See the [current measurements](#after-the-decision-conversion) and [promotion ledger](#promotion-ledger) for the release decision. A native state transition, a compiled artifact and an observation in Chromium provide distinct evidence.

## Integrated authoring decision

After CSS/WCAG and editor integration at `6f97e67`, the owner selected
6C from `20e9771` for isolated CLI, editor and MCP builds to reduce the
JavaScript audit surface. This accepts the performance tradeoff for
development. The earlier timing gates and browser qualification remain
open. See [runtime selection](wasm-target.md#selecting-the-isolated-runtime)
for explicit rollback and the Rust emitter compatibility default.

Local Windows builds of the integrated sources produced the following
uncompressed byte counts. Run `compile-wasm` and repeat with
`--immediate-shell` on each example's `app.wodget` and `policy.json`.
Use the example directory as module root for CRM and the repository root
for the editor. Compare the emitted minified `dom-shell.mjs` files.
The final column combines the shell and broker only.

| Example | Immediate JS | 6C JS | JS saved | Net bytes added with broker |
| --- | ---: | ---: | ---: | ---: |
| Store (`ecommerce-store`) | 204,769 | 129,000 | 75,769 | 240,120 |
| CRM (`crm`) | 213,752 | 141,962 | 71,790 | 244,099 |
| Editor (`document-editor`) | 204,769 | 135,474 | 69,295 | 246,594 |

Both profiles reference the same 684,419-byte actor. The full WHST broker
is 623,941 bytes and the immediate broker is 308,052 bytes. Checked the
manifest lengths and SHA-256 digests against both local pairs. These
figures exclude lazy adapters, application data, compression and caching.
They cannot determine latency or how much Rust has proof coverage.
The historical paired results below predate integration.

All three examples also compiled on web/SES and shared VM. The integrated
run passed 185 focused tests across `ide_recovery`, `ide_core`, `lsp_server`,
`mcp_server`, `cli_lsp_mcp`, `a11y_primitives`, `scoped_css_and_tokens`,
`wcag_a11y`, `wasm_actor_isolation` and `wasm_target`. Two separate ignored
gateway browser cases in `wasm_target` were outside this run.

The [CSS browser integration suite](../crates/wodget-ssr/tests/css_wcag_ssr_browser.rs)
passed all four cases in each of two configurations using local WASM
artifacts and Chrome. It covers fresh rendering, SSR markup, style parity,
confirmation, live-region ordering, actor recovery and disposal. For the
staged run set `WODGET_TEST_STAGED_HOST=1` and set `WODGET_BROKER_WASM`
to the staged binary. For the immediate run leave both unset. Both runs
require prebuilt release WASI actor and immediate broker binaries in the
corresponding crate target directories. Use
`cargo test --locked --manifest-path crates/wodget-ssr/Cargo.toml --test css_wcag_ssr_browser -- --include-ignored --test-threads=1`.
The immediate fixture checks seven single updates when batch delivery
is unavailable. The staged runtime rejects that incomplete actor without
single writes. The staged fixture counts WHST APPLY replies at the broker.
Real Safari, Firefox and Opera remain open.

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

### Lifecycle and transfer audit at `f6d13c5`

The staged mount now lives in `lifecycle.rs`. The emitter parses its
component functions independently in the emitter suite. The public mount
still closes over most helpers. This revision flagged the 151-line
surface initializer for extraction. The broker now
tracks the next observation ordinal for each effect. The wire and effect cases
exercise duplicate, skipped, retired and exhausted observations. The host
drops its ordinal before calling external abort or release code.

Run the ignored library case `export_shell_audit`. In these masks the
generated event writers account for 1,286 bytes of unminified source.
The staged opcode switch and constants bring generated source to 2,773
bytes. The line count omits generated source and blank lines. Matching
the ordered lines in the two minimal staged variants once gives **7,297**
lines, including three unique to CSR. The lazy adapter modules are
separate from both fixed shells.

| Profile and mask | Raw bytes | Minified | Gzip | Handwritten lines |
|---|---:|---:|---:|---:|
| Shared 0000 | 198,355 | 102,624 | 32,151 | 4,639 |
| Shared 0800 | 285,021 | 148,511 | 43,428 | 6,625 |
| Immediate 1000 | 251,527 | 127,605 | 38,967 | 5,857 |
| Staged 1000 | 216,628 | 117,720 | 38,158 | 5,061 |
| Immediate 1800 | 362,812 | 184,565 | 53,089 | 8,406 |
| Staged 1800 | 310,363 | 167,360 | 51,779 | 7,294 |
| Immediate 17e0 | 460,315 | 220,338 | 61,971 | 10,763 |
| Staged 17e0 | 407,774 | 204,193 | 59,908 | 9,508 |
| Immediate 1fe0 | 571,658 | 277,142 | 76,540 | 13,311 |
| Staged 1fe0 | 501,529 | 253,726 | 73,645 | 11,741 |

For matched builds the minimal JS savings are 9,885 bytes (7.7%) in CSR
and 17,205 (9.3%) in SSR. Gzip savings are 809 and 1,310 bytes.
Against the historical 6B gzip figures the differences are just 19 and
372 bytes. None of these differences offsets the larger broker.

| Minified resource | SHA-256 |
|---|---|
| Immediate 1000 | `80118c67e5e9e481c18c593a95bc63ab0dcc4ac129b4eb26328bc4e82b2a31ea` |
| Staged 1000 | `ac4ae0c32db60cb3bd968fc32990b84425542ecdfc4810421aafd3ae13462bef` |
| Immediate 1800 | `2ac4b70d94fcee1f16aa35e3233a49bd90ced64417150cd1909f811023a568bf` |
| Staged 1800 | `d72a57e6f3c63e69b873b07b948c2d09c7fe75d985dcaa8fbe9e1fad5d27ad93` |

Oxc source maps attribute each span to the preceding mapped token,
converting UTF-16 columns to byte offsets. The attribution sums to the
actual minified module size. Moving a boundary can move punctuation
between categories. Compressed sizes are meaningful for whole files.

| Staged 1000 emitter | Minified bytes |
|---|---:|
| Runtime helpers | 28,932 |
| Loader | 16,122 |
| Browser DOM | 14,155 |
| Lifecycle and shared state | 9,882 |
| Broker and grants | 8,682 |
| Adapters | 8,091 |
| DOM executor | 7,729 |
| Events | 6,601 |
| WHST bridge | 5,934 |
| Wire and probes | 3,856 |
| Effects | 2,969 |
| Relay | 2,106 |
| Session | 1,672 |
| Event writers | 989 |

The staged WASI broker was 457,262 bytes (140,753 gzip), SHA-256
`72b20277929844b6156b9d6dd7e15091890ee4578d86bc89a495a1d499b7db42`.
The unknown-unknown build was 436,962 bytes, SHA-256
`49d209394f6f7e7a5e70a45302cda275b2e74082df4d1fb088cb9f791123143d`.
The immediate WASI and actor digests appear in 6C.0.

### Integrated comparison at `f6d13c5`

Rust and Cargo 1.99.1 on Windows, Chrome 159.0.8154.113. Build both
broker targets with `--features candidate-host --target-dir target/candidate`
in the broker crate. Keep the immediate builds in its ordinary target
directory. With the pinned local artifacts above run the following from
the repository root, keeping other builds and browser tests idle.

```text
cargo test --locked --manifest-path crates/wodget-ssr/Cargo.toml --features candidate-host --test pre_stage6_browser -- --ignored --test-threads=1 --nocapture
```

All 27 cases passed. This includes the paired measurements. A test pass
checks behavior and accounting. Apply the performance thresholds to the
printed distributions separately. The immediate-only browser suite
passed all 12 across runs. One initial CDP connection timed out. The
interactive site and the staged editor codec case also passed separately
after retries. The local site build produced 380 files and 24 examples.

| Scenario | First / repeat body bytes | First / repeat gzip bytes | Mount p50 / p95 ms | Compile + attach p50 / p95 µs |
|---|---:|---:|---:|---:|
| CSR 1000 immediate | 1,128,669 / 1,001,064 | 390,418 / 351,757 | 16.2 / 36.5 | 17,537 / 24,848 |
| CSR 1000 staged | 1,264,538 / 1,146,818 | 430,571 / 392,709 | 16.7 / 34.0 | 17,499 / 21,642 |
| Strict SSR 1e00 immediate | 1,281,533 / 1,017,231 | 427,067 / 355,116 | 16.5 / 33.4 | 24,631 / 26,206 |
| Strict SSR 1e00 staged | 1,404,589 / 1,163,010 | 465,415 / 396,076 | 17.1 / 34.7 | 24,750 / 26,948 |

The driver refetched each distinct local resource after timing, checked
lengths against Resource Timing and compressed each response body with
Chromium's gzip stream. Totals count every load, including repeated
loads of one file. The no-store server transferred uncompressed bodies.
The eight cold requests added 2,400 bytes of reported HTTP overhead.
The seven repeat requests added 2,100. Neither fixture loaded a lazy
adapter. Both used 640 KiB sampled WASM memory. The gzip estimate for
cold transfer grew 10.3% in CSR and 9.0% in strict SSR, over the 5% gate.
Mount and compiler p95 stayed within budget across these pairs.

| Workload | Mount p50/p95 ms | Update p50/p95/p99 µs | Peak WASM KiB |
|---|---|---|---|
| 1 actor | 15.21/29.82 → 15.74/31.94 | 35/100/165 → 45/110/205 | 384 → 384 |
| 2 actors | 15.35/27.25 → 15.77/29.13 | 30/80/110 → 35/90/150 | broker 128 → 128 |
| 8 actors | 20.92/33.34 → 21.28/31.75 | 30/90/140 → 40/105/165 | 2,176 → 2,176 |
| 32 actors | 52.36/65.16 → 52.83/70.03 | 30/105/130 → 40/125/175 | 8,384 → 8,384 |
| 64 actors | 99.29/127.41 → 102.86/117.77 | 35/120/155 → 40/140/195 | 16,576 → 16,576 |
| Dense 32 | 53.85/65.92 → 53.66/67.23 | 800/1125/1660 → 580/965/1220 | 8,384 → 8,384 |
| 1,000 cells | — | 3020/5660/7795 → 3070/6010/8190 | 2,624 → 2,752 |
| 100 rows | — | 2285/3630/3900 → 2085/3820/4170 | 640 → 640 |
| 500 rows | — | 5630/8700/13075 → 5775/8665/13860 | 1,600 → 1,664 |
| 2,000 rows | — | 24275/32730/37735 → 24705/31560/35495 | 5,312 → 5,632 |
| 100,000 sustained clicks | — | 10/20/45 → 15/20/45 | 640 → 640 |

Each list sample times insert, reverse and remove together. Dense
delivery improved and the 2,000-row tail varied across runs. The small
click tail consistently missed budget after fresh mounts. The sustained
case alternates 1,000-click blocks across two long-lived mounts. Use the
paired runs above for the fresh-mount regression. These timings cover
synchronous work and exclude paint. WASM memory excludes JS heap and DOM.

### Bound deliveries and broker storage

Revision `4e99b1b` binds a timer, value, failure or stream completion to
one outstanding actor delivery. `executeActorDelivery` and
`settleActorDelivery` handle host and relay responses. The broker
checks the binding, mode and cursor before consuming a frame and still
requires the expected turn and matching finish. Negative actor returns
now retire the recipient, as for a failed relay. An empty result needs
an explicit acknowledgement. The wire fixture tries the wrong epoch,
actor, generation, turn, entry point, cursor, an ordinary event and a
duplicate before and after the valid timer response. A valid key permits
exactly one frame. The DOM initializer now passes the same ordered list
to both slot checks, with names only in the ownership registration.

Dynamic effects, reader bodies and held replay intents now share the
ordered Rust index implementation. Values are stored densely. Removing
a row repairs the moved entry without recycling the public handle.
A native case checks sorted lookup after removal and replacement.
The index change saved 32,606 bytes of WASI code before adding the
new delivery checks. The resulting WASI image is 424,926 bytes (134,960
gzip), SHA-256 `f6bb5b6d073e0140ad2fd2986ead96d826cffbd2b138d005c67f1c5eb124f13a`.
The unknown-unknown image is 404,630 bytes, SHA-256
`efdaac421bcb12506b0556e4b0bfaaad6401e1e678b7d924d9cfe9b2013cf253`.

| Profile and mask | Raw | Minified | Gzip | Handwritten lines |
|---|---:|---:|---:|---:|
| Shared 0000 | 196,685 | 101,240 | 31,985 | 4,597 |
| Shared 0800 | 283,324 | 147,119 | 43,273 | 6,583 |
| Immediate 1000 | 249,857 | 126,215 | 38,800 | 5,815 |
| Staged 1000 | 215,045 | 116,270 | 38,014 | 5,017 |
| Immediate 1800 | 361,115 | 183,173 | 52,874 | 8,364 |
| Staged 1800 | 308,753 | 165,902 | 51,627 | 7,250 |
| Immediate 17e0 | 458,645 | 218,954 | 61,824 | 10,719 |
| Staged 17e0 | 405,017 | 202,075 | 59,602 | 9,433 |
| Immediate 1fe0 | 569,961 | 275,750 | 76,328 | 13,269 |
| Staged 1fe0 | 498,745 | 251,602 | 73,336 | 11,666 |

The staged union is 7,253 lines. Generated source accounts for 2,793
raw bytes per staged mask and 1,286 per immediate mask. The reduction
is 9,945 minified bytes for isolated CSR and 17,271 for SSR. For 1000,
runtime helpers (27,743), loader (16,113) and browser DOM (13,968)
alone total 57,824 minified bytes. They already exceed the provisional
40,000 byte budget. The bridge and DOM executor together cost 13,626.
A further reduction requires removing startup work and browser helpers
from minimal deployments. Reformatting the source or splitting modules
would leave those bytes in the cold path.

| Minimal JS | SHA-256 |
|---|---|
| Immediate 1000 | `b5a2458d755b299b2fe3f7303be34ec86478d7bac0ac2e46196fc6dfeb1b2c81` |
| Staged 1000 | `aab7cf9fd4296f55efd738319d10534513a60bc22d9f61f957baa40c0f98fae8` |
| Immediate 1800 | `9b350ca349aaf708984b610b259e9632211b2125b3bd6c95f7ac8d1435c6e946` |
| Staged 1800 | `c4b36030bb6315851f44cadbc81ed6bceb54639753ee8b7378930393471e511d` |

The fresh immediate WASI build for this comparison was 313,605 bytes
(99,868 gzip), SHA-256
`b7a5ee6583c6db0b1025523a052d8f70b7b31daa2578fc47f2da8b0a93e518e1`.
Rebuilding both releases from this revision matters. The 6B local
binary is 2,072 bytes smaller. The 6B published digest also differs.
No built-in catalog entries were changed to match local files.

From `crates/fetch-broker-wasm`, run the following with the targets
installed. The browser suite also expects the existing local release
actor, document and capability fixtures described above.

```text
cargo test --locked --features candidate-host --tests
cargo clippy --locked --features candidate-host --all-targets -- -D warnings
cargo build --locked --release --target wasm32-wasip1 --target wasm32-unknown-unknown
cargo build --locked --release --features candidate-host --target-dir target/candidate --target wasm32-wasip1 --target wasm32-unknown-unknown
```

Run these from the repository root. Generate the immediate variants
only when the source changes. The normal emitter checks compare cached
and fresh output. Use the release WASI broker for the chosen protocol
in the compatibility suite. Keep the opt-in variable unset on the
immediate run.

```text
cargo test --locked --lib backends::wasm::dom_shell::tests
cargo test --locked --lib export_shell_audit -- --ignored --nocapture
cargo test --locked --lib backends::wasm::bundle::tests -- --include-ignored --test-threads=1
cargo test --locked --test pre_stage6_dom_freeze --test wasm_target --test wasm_parity --test wasm_serve -- --include-ignored --test-threads=1
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo run --locked -- registry-check
```

The native broker passed 94 cases with one benchmark ignored. All
14 regular emitter checks and 21 packaging cases passed. Formatting,
strict Clippy, the 181-entry source inventory refresh and registry
validation succeeded. The registry reported 58 C1 obligations,
34 boundaries and 116 flow-path families.

### Matched comparison at `4e99b1b`

The staged WASI image saved 32,336 raw and 5,793 compressed bytes
against `f6d13c5`. These 100 alternating pairs use the fresh immediate
build as the comparator. All four rows peaked at 640 KiB of WASM memory.

| Fixture | First / repeat body bytes | First / repeat gzip bytes | Mount p50 / p95 ms | Compile + attach p50 / p95 µs |
|---|---:|---:|---:|---:|
| CSR 1000 immediate | 1,129,351 / 1,003,136 | 390,582 / 352,106 | 20.6 / 38.8 | 18,979 / 21,733 |
| CSR 1000 staged | 1,230,752 / 1,114,482 | 424,592 / 386,888 | 19.0 / 37.7 | 19,016 / 21,290 |
| Strict SSR 1e00 immediate | 1,282,213 / 1,019,303 | 427,174 / 355,466 | 15.8 / 36.7 | 22,606 / 28,361 |
| Strict SSR 1e00 staged | 1,370,129 / 1,130,674 | 459,264 / 390,255 | 16.4 / 36.9 | 22,744 / 27,646 |

Compressed cold bodies grew **8.7%** and **7.5%**. At unchanged baseline
cost the staged bundles need to shed at least another 14,481 and 10,732
compressed bytes respectively to reach the 5% limit. Mount and compiler
comparisons passed their p95 thresholds. In a separate two-actor run
mount p95 fell from 35.89 to 28.12 ms. Synchronous click p50/p95/p99
rose from 55/150/215 to 70/175/255 µs. The p95 increase of 16.7% and
p99 increase of 18.6% exceed both thresholds. In the 100,000-update run
the corresponding values were 15/30/90 and 15/35/100 µs. Both finished
at 100,002 frames, with no dispatches, live or terminal mappings.

| Workload | Immediate p50/p95/p99 µs | Staged p50/p95/p99 µs | Peak WASM KiB |
|---|---:|---:|---:|
| 1,000 cells | 4495/7720/9440 | 4675/7955/9440 | 2,624 → 2,752 |
| 100 rows | 2010/3505/4610 | 2095/3750/5280 | 640 → 640 |
| 500 rows | 7985/10805/13455 | 8215/11650/13885 | 1,600 → 1,664 |
| 2,000 rows | 29795/39670/48875 | 30495/46135/56460 | 5,312 → 5,632 |

The subsequent `host::measure::paired_click_paint` trace uses the same
artifacts. It schedules one synthetic click per animation frame, alternating
the order within each pair. Each of ten trace blocks contains 100 pairs.
The Rust driver matches the pre-click user timing mark to the end of the
first Chromium `Paint` event on the same renderer thread. It rejects a
missing paint, lost trace data or a mismatched count. Both counters
reached 1,000 and cleaned up. Immediate p50/p95/p99 were 378/641/786 µs,
staged 399/670/849 µs. The p95 and p99 changes (+4.5% and +8.0%) are
within the proposed limits for this measure. These timings include
tracing and exclude hardware input, compositor presentation and display
latency. They do not supersede the handler measurements.

The browser suite at this revision had 25 passes and two navigation
timeouts. The compiled counter and the entire scaling case passed
individually on retry. The new trace brings the total to 28 browser
cases across runs. The compiled counter reported 2,203 calls and
299,885 bytes through the channel. In the scaling retry the ordinary
click p95 exceeded the 5% budget at each actor count. The dense case
improved, with the writer and each of the 31 readers updating once
per click. Peak WASM memory was identical within each pair.

| Actors | Mount p95 ms | Click p50/p95/p99 µs | Peak WASM KiB |
|---|---|---|---:|
| 1 | 31.010 → 31.825 | 45/110/155 → 50/125/160 | 384 |
| 8 | 29.605 → 31.325 | 40/105/165 → 50/120/195 | 2,176 |
| 32 | 87.750 → 93.850 | 40/125/235 → 45/145/270 | 8,384 |
| 64 | 153.970 → 147.155 | 35/130/195 → 40/150/210 | 16,576 |
| Dense 32 | 78.810 → 86.255 | 880/1505/2535 → 650/1300/1880 | 8,384 |

The root compatibility run covered 5 DOM freeze, 11 serving, 54 target
and 12 parity cases. With `WODGET_TEST_STAGED_HOST=1` and
`WODGET_BROKER_WASM` set to the candidate WASI image, the two target
browser cases and the five editor and service cases passed. Four
immediate and two staged cases required retries after CDP socket
timeouts. Timing out also occurred with serial execution. The cause
is unresolved. No failed run counts as a successful measurement.

## Attempt-bound responses

The candidate WASI broker now takes response facts for a live attempt.
The browser no longer resends the rule table on stream start or selects
the response slot. A direct `not_applied` failure previously reached two
refusal calls. One broker transition now consumes the attempt. The
immediate shell keeps its existing batch evaluator and uses a shared
response adapter for direct, WASM and JS drivers.

With `candidate-host`, the broker library, DOM/hydration and host-wire
suites passed 15, 22 and 15 cases. The wire fixtures include a wrong
attempt, stale ordinal, duplicate refusal, substituted completion,
multiple dispatched mutations and premature stream delivery. The
emitter suite passed 14 checks, including fresh emission against all
12 precomputed variants.

Chromium ran `cdp_staged_transport` and `cdp_staged_transport_stream`.
All 13 transport scenarios and five stream scenarios ended with zero
active and terminal mappings and zero isolated faults. Each load
issued once. Disposal skipped the save. Every other save issued once.
Direct and JS mediated refusals delivered `denied`, while lost or
mismatched mutation completions delivered `unknown_completion`.
The WASM adapter served the injected load. A matching stream header
released two items, a rejected header released none, and cancellation
after one item prevented another. These local synthetic cases supply
neutral metadata to an existing compiled route at mount time. Policy
lowering needs separate evidence.

## Protocol-specific bundles

Starting from `108a91f`, the staged broker retains the admissions it
uses while dropping 16 immediate or diagnostic WASM exports. Native
Rust retains the functions for the independent fixtures. Packaging
chooses the signatures by declared protocol. A cached parse cannot
authorize a different role. The browser fixture rejects the staged
image under an ordinary catalog both before and after staged attachment.
The shared WIR negative controls in `wasm_target` use the ordinary
broker at a separate URL. The five staged editor and service cases
and two target cases passed in Chromium.

The staged cache distinguishes a shell with the lazy loader from one
without it. All rich masks still share one loader for otherwise identical
features. The loader-free variant refuses a manifest with lazy refs or
feature flags. A local-only shell excludes the fetch drivers, request
encoding and network probes that need grants. Ambient checks still go
through the broker. The staged ES module also mangles private top-level
names. Exported names and manifest masks are unchanged.

The release candidate uses the linker’s relocation compression. From
`crates/fetch-broker-wasm` run the following once per target, substituting
`wasm32-unknown-unknown` for the second build. The ordinary release
build retains the original settings. Plain `cargo build` on the same
candidate output directory can replace the measured binary.

```text
cargo rustc --lib --locked --features candidate-host --release --target wasm32-wasip1 --target-dir target/candidate -- -C link-arg=--compress-relocations
```

| Staged WASI build | Bytes | Gzip estimate |
|---|---:|---:|
| Attempt-bound responses | 429,531 | 136,732 |
| Shared indexes for attempts, effects, recipients and hydration roots | 409,931 | 133,950 |
| Staged exports | 390,822 | 128,116 |
| Compressed relocations | 358,414 | 125,687 |

The last WASI SHA-256 was
`181e30b6c51ba5fd35a0d0c106e51d3151b2cc3906915c3f2f0a6013a2c402ee`.
The unknown-unknown SHA-256 was
`d5fbd5764bf95c4ee5b4037aa060b2a09ae6c4e46bfa88c8c4d6bb99652ad076`.
The table uses .NET gzip for artifact estimates. Browser totals below
use Chromium compression on actual loaded resources, including the
same 682,948-byte actor and all manifests and WIR inputs. Cold means
the first mount. Repeats use the no-store harness described above.

| Fixture | Shell minified | First / repeat gzip bytes | Mount p50 / p95 ms | Compile + attach p50 / p95 µs |
|---|---:|---:|---:|---:|
| CSR 1000 immediate | 126,325 | 390,741 / 352,228 | 16.1 / 36.4 | 14,750 / 18,324 |
| CSR 1000 staged | 98,175 | 409,676 / 377,245 | 15.5 / 32.5 | 14,855 / 18,133 |
| Strict SSR 1e00 immediate | 256,862 | 426,629 / 355,585 | 15.8 / 35.7 | 17,021 / 19,154 |
| Strict SSR 1e00 staged | 213,432 | 443,760 / 380,610 | 16.1 / 38.4 | 17,561 / 19,320 |

Over 100 alternating pairs, cold transfer grew 4.85% and 4.02%.
The cold, mount, compiler and memory gates passed on these workloads.
All four rows peaked at 640 KiB WASM. The separate minimal 1800
shell was 144,858 bytes and 45,627 gzip. Minimal CSR was 32,716
gzip. The provisional shell targets remain open.

The two-actor synchronous click p50/p95/p99 rose from 30/90/160 to
35/110/190 µs. First Paint end rose from 457/699/850 to 478/738/841 µs
at p50 and p95, with a lower p99. The 100,000-event comparison was
10/15/30 versus 10/20/30 µs. Both finished with 100,002 frames,
zero retained mappings and a 640 KiB WASM peak. The interaction gate
remains open.

## Application and adjacency review

The follow-up to `0a7754b` splits bind, observation and held work from
frame prepare and finish. Effect-free preparation skips the effect delta.
The live node carries its own opacity. Child sets supply their own counts.
The namespace and adjacency tables share the broker's ordered row index.
An initial publication moves validated trees into the empty namespace.
The rollback cases include restoring a removed edge, moving a child twice,
reusing a cleared parent and reusing an opaque ID before a later failure.

The WASI candidate was 345,374 bytes (124,312 gzip), SHA-256
`190060cfbe06e1b5b055bcb4bd6737378eb499259dbd1756dfa936d19c2c4f52`.
The import-free build had SHA-256
`f55908f3f1bea66e259beeaccb021b7a2f0e093faa10027f5a8ad478884a514b`.
The fixed immediate comparison used the 313,752-byte WASI broker
`577f25691c8145cf871467e20c64f99715073d01f7d7a94b5380f577967d1a9f`
and the same actor as the previous checkpoint. The staged CSR module
measured 98,328 minified bytes. The immediate module measured 126,325.

### Local Chromium corpus

Use the pre-stage browser command above with the `paired_applications`
filter. The test runs 100 alternating pairs for each example. The first
mount charges gzip for actual loaded route bodies, including the shell,
manifest, WIR, runtime binaries and loaded adapters. The harness page and
application stylesheet are outside this measurement. The loader checks
the pins on both profiles. Each origin uses its own browser. Demo POSTs
receive a local 503. This exercises refusal and initial rendering. The
separate parity suite exercises successful service and editor paths.
All pairs matched on request order, node count, rendered text length,
patch count, frame count and loaded adapter names. These checks do not
establish pixel equality. Unmount left zero terminal mappings.

| Application | First lazy module | Gzip bytes | Mount p50 / p95 ms | WASM KiB |
|---|---|---:|---:|---:|
| CRM | none | 499,248 → 518,320 | 34.4 / 49.9 → 35.1 / 52.1 | 5,696 → 5,760 |
| CRM Board | drag | 414,856 → 434,152 | 19.1 / 35.7 → 18.1 / 41.0 | 576 → 576 |
| Interactive Map | canvas | 416,245 → 435,539 | 20.3 / 43.1 → 20.4 / 42.3 | 768 → 768 |
| Plan Review | none | 417,846 → 434,872 | 18.1 / 40.6 → 18.3 / 39.8 | 768 → 768 |
| UI Controls | none | 391,778 → 409,490 | 15.4 / 33.2 → 15.6 / 36.1 | 448 → 448 |
| Canvas Board | canvas-board | 402,955 → 422,786 | 18.7 / 38.5 → 17.5 / 39.8 | 576 → 640 |
| Force Graph | force-graph | 421,395 → 440,687 | 19.7 / 40.1 → 18.3 / 34.4 | 1,024 → 1,024 |

Cold transfer passed for all seven. Canvas Board uses one extra page
(+11.1%). CRM Board missed the p95 mount target (+14.8%). The
1,000 synchronous two-actor clicks measured 30/90/140 → 40/95/165 µs.
The first click on each mount measured 80 → 90 µs at the median,
with the following nine at 30 → 35 µs. A separate direct actor event
call increased shell bytes without a consistent speedup and was removed.
The earlier import-free broker reduced cold bytes but increased memory
including UI Controls at 448 → 512 KiB. Keep WASI as the primary
comparison. Set `WODGET_TEST_IMPORT_FREE_HOST=1` to repeat that target.

The `paired_site` filter requires the CI build under `target/ci-site`.
It reads the prerendered page and the original site host, reattaches
the paired runtimes to the compiled manifest in memory and measures
navigation until the existing host publishes its handle. It includes
document and stylesheet loads. The page must hydrate without fallback.
The separate playground parity test exercises the browser compiler.

Over 100 pairs the site p50/p95 was 92.0/147.1 → 95.6/138.2 ms.
The first staged navigation took 5,601.5 ms. Both sides hydrated 208
patches, reached 1,984 KiB and ended with zero mappings. Gzip was
651,973 → 667,158 bytes. On the separate paired counters, click to
first Paint end measured 447/670/857 → 465/703/870 µs. This passed
the proposed paint gates narrowly. Synchronous handlers still missed.
The initial browser run passed 29 of 30 cases. A Windows socket
timeout interrupted navigation before the sustained click case began.
That case passed on its own. Both profiles produced exactly 100,002
frames after 100,000 clicks and retained zero terminal mappings.
Sustained p50/p95/p99 was 15/35/60 → 15/35/65 µs. Both profiles
peaked at 640 KiB of WASM memory.

### Adapter inventory

At `d0a3b10` the executable list in `src/providers/host.rs` has 23
entries. The older 28-entry count predates changes to the registry.
Commit `05da25a` removed six document operations from a 29-entry list.
The current editor remains a host adapter. Document parsing and export
use the document capability. The reader is ordinary application code.
Drag adds a lazy module independently of the registry. The six module
pins are drag, canvas, canvas-board, force-graph, tile-map and document
editor. Do not add lazy modules to the adapter count.

The artifact test compares the compiled adapter set to
`HostAdapter::ALL`. Browser interaction evidence is separate. The
staged parity command also accepts `chromium_plan_review` and
`chromium_uix_presentation`. Both passed alongside the five editor
and service cases and two target cases on the earlier phase split.
The development catalog path uses the linked compiler API for those
two examples. Their ordinary runs continue to exercise the CLI.

## Large operands and repeatable gates

After `520cfa3` the broker checks the trailing UTF-8 value of CreateText,
SetText, SetAttr and SyncHost once. Starting at 1,024 bytes it emits an
offset and length into the owned frame snapshot. The generated reader
checks both bounds and decodes before any DOM write. Shared wire cases
cover the cutoff on both sides, a 64 KiB payload and multibyte text.
The synchronous ticket still covers the whole batch. This changes the
development wire contract. Package matching binaries and shell together.

The local-only shell registers its empty grants and plans directly.
The network path keeps the full registries. The staged WASI broker was
345,596 bytes (124,415 gzip), SHA-256
`36f56a40f2eabb6dcf998b8bc43c3ab448b3d4fafbe04f768dafe18dcfe48564`.
The import-free digest was
`3a594eb9eba6d2b2d2d9166c6d3cbb8ef5791337f8710121789af7652e46c2e3`.
The paired comparison uses the same immediate WASI broker as the
adjacency measurement.

| Mask | Immediate min / gzip | Staged min / gzip | Staged minified SHA-256 |
|---|---:|---:|---|
| 1000 | 126,440 / 38,875 | 96,771 / 32,255 | `d6ce38c7144e145c289a39a9716b9a3be1d5abeb22e6b335743fd5d7322691b3` |
| 1800 | 183,394 / 52,982 | 143,454 / 45,198 | `1ba63eae54361f23b04eb0c19f268bd1495ec493db576f53778ce8a18225cfa8` |
| 1fe0 | 269,824 / 75,732 | 225,756 / 67,566 | `f2d3134d9ba8501ff3cb2a6981abde9ea377c758f7185c8c928aedd1643d000d` |

The Rust CDP driver now prints each gate against its matched reference.
A normal run checks behavior and records all timing misses. Run with
`WODGET_ENFORCE_6C_GATES` set for promotion. Its presence makes any
measured miss fail the corresponding case after all its rows have been
collected. Use the full command below after staging both target builds,
the ordinary artifacts and the CI site. Do not run other builds or
browser jobs concurrently. A passing filtered run covers only its rows.

```powershell
$env:WODGET_ENFORCE_6C_GATES = '1'
cargo test --locked --manifest-path crates/wodget-ssr/Cargo.toml --features candidate-host --test pre_stage6_browser -- --ignored --test-threads=1 --nocapture
```

In the first 100 pairs per example all seven cold and memory checks
passed. Canvas Board returned to 576 KiB on both profiles. CRM Board
mount p95 grew from 41.3 to 47.2 ms (+14.3%) and UI Controls from
33.5 to 37.1 ms (+10.7%). The other five passed. On the two counters
mount p95 fell from 31.455 to 30.090 ms. Click p50/p95/p99 in µs
was 25/75/115 → 35/90/185 for 1,000 events on fresh mounts and
10/15/30 → 10/20/35 for 100,000 sustained clicks. The sustained means
were 10.94 → 11.50 µs. The observed clock step is 5 µs. Keep the raw
tail misses visible even when the median ties. Both sustained runs
delivered exactly 100,002 frames and peaked at 640 KiB.

The 17 library, 35 broker, 22 DOM, 16 host wire and 11 additional
broker integration cases passed with the candidate feature. One
opt-in DOM case was excluded. The shell cache checks, 21 packaging
cases, 58 C1 registry obligations, formatting and strict Clippy passed.
The five freeze, 11 serving, 54 target and 12 ordinary parity cases
passed across runs. The seven selected staged parity and two staged
target cases passed across runs. The web editor, staged codec,
presentation and staged hydration required retries after Windows
socket timeouts. The instrumented presentation failure was in
`Page.navigate` before the behavior assertions. A fresh session
passed. These are separate observations from a clean single suite run.

## Startup, reply buffers and fault scope

The follow-up to `6f45591` requires the explicit `per_actor` declaration
for WHST. A missing or null declaration cannot opt into the old aggregate
WIR behavior. The ordinary and shared loaders keep their existing inputs.
The browser retains one exact-size reply reader per request tag for
responses up to 1,024 bytes. It checks memory identity and output position
before reusing a view and always copies the new reply. Stats observations
use a different tag from pending writes. A mount-local channel owns the
views and outgoing ordinals. Its named methods share one prototype.

### Review decisions

- Keep an actor-only failure local when a required DOM setter throws
  on an owned node and its binding can be retired. A successful sibling
  can continue. An invalidated ticket, an unknown finish result or
  displaced live ownership stops the session. Never replay a failed
  write. Cleanup must leave mixed subtrees alone.
- The admitted synchronous flags apply inside the listener. Queue only
  noncancelable focus observations and check the original listener
  again before dispatch. A synthetic cancelable event inside a required
  write can require an actor decision that cannot be replayed. The
  current interruption behavior remains a compatibility constraint.
- Accept the staged strict order for further comparison. Capture the
  receipt while held, require synchronous confirmation, preload, rescan
  edits, confirm the broker and then release. Reserve held resources
  before exposing listeners, host views, image notifications and DOM
  activations. Start the reserved work and replay pending events last.
  Structural mismatch in non-strict mode can replace one generation.
  A failed strict confirmation cannot take this path.
- Keep capability-specific input and result formatting in the capability
  driver. Delivery requires an admitted attempt and, for neutral routes,
  a matching registered evaluation. An actor error or trap consumes
  its delivery and retires the recipient. A missing actor result cannot
  authorize another send or turn an uncertain mutation into a retry.

### Timing methodology

The first enforced matrix used the staged 97,083-byte CSR closure
before converting the channel to methods and adding the containment
check. Of 30 cases, 22 passed, six encountered Windows 10060 on
`Page.navigate` and two failed thresholds. The affected navigations
were staged listener controls, application startup, large updates,
actor scaling, transport and the site. Retain these gaps separately
from any later targeted runs.

| Metric | Immediate | Staged | Result |
|---|---:|---:|---|
| CSR cold / repeat gzip bytes | 390,739 / 352,185 | 408,120 / 376,021 | Cold +4.45% |
| Strict SSR cold / repeat gzip bytes | 426,698 / 355,616 | 442,858 / 379,456 | Cold +3.79% |
| CSR mount p95 ms | 32.0 | 31.8 | Pass |
| Strict SSR mount p95 ms | 36.2 | 35.9 | Pass |
| CSR compilation median / p95 µs | 14,513 / 22,663 | 14,434 / 21,361 | Pass |
| Strict SSR compilation median / p95 µs | 19,219 / 24,966 | 18,930 / 24,600 | Pass |
| First Paint end p95 / p99 µs | 501 / 725 | 522 / 768 | Pass |
| Fresh click p95 / p99 µs | 95 / 140 | 100 / 165 | Miss both |
| Sustained click p95 / p99 µs | 20 / 45 | 25 / 50 | Miss both |

With `WODGET_PROFILE_CLICKS` set, `cdp_staged_sustained` also samples
50,000 clicks per unminified profile after a separate 1,000-click
warmup. The largest category on both sides was WASM. A prototype
reused a synchronous pointer packet per mount. It passed the byte
fixtures and nested conversion case. Fresh click p95 still grew
17.65% and 15% in two runs. The prototype was removed.

With `WODGET_CALIBRATE_6C` set, `cdp_staged_measure_mounted` runs
100 additional pairs per profile. Each pair imports identical bytes
under distinct module URLs and creates independent mounts. These
controls report variation without changing the enforced comparison.
The timing harness now opens its empty measurement pages directly.
Navigation of the production-shaped site still uses CDP. Each runtime
fixture owns its two temporary WASM copies and cleans up on drop.

The channel implementation below measured mount p95 of 29.005 ms
immediate and 29.765 ms staged in the calibration run. Across 100 fresh
mounts per profile, click p95 / p99 went from 85 / 105 to 95 / 125 µs.
Identical immediate controls tied at both percentiles. Identical staged
controls varied by −5.26% and +8.70%. The separate 100,000-click series
tied at 20 / 35 µs and 655,360 peak WASM bytes. The fresh miss remains.

The six focused Chromium cases passed, including a failed text setter
and a text node moved under a sibling in both readable and minified
shells. The former retired one actor with the sibling still usable.
The latter stopped both without clearing the mixed subtree. All twelve
`wasm_serve` tests passed, including the fresh navigation rollback case.
It compares manifest, shell and runtime bytes for pinned generations
across a profile change. This is HTTP serving evidence.

### Source audit of the channel and containment change

The ignored `export_shell_audit` parses each staged source with OXC
and reports every function and arrow over 150 lines, including closures
inside other functions. Shared references count only their event writers
as generated glue. Staged variants also include the command schema.

| Profile | Min / gzip bytes | Handwritten lines | Raw generated bytes |
|---|---:|---:|---:|
| Shared 0000 | 101,414 / 32,029 | 4,613 | 1,286 |
| Shared 0800 | 147,288 / 43,315 | 6,599 | 1,286 |
| Immediate 1000 | 126,440 / 38,875 | 5,832 | 1,286 |
| Staged 1000 | 98,073 / 32,547 | 4,349 | 3,035 |
| Immediate 1800 | 183,394 / 52,982 | 8,381 | 1,286 |
| Staged 1800 | 144,756 / 45,517 | 6,582 | 3,035 |
| Immediate 17e0 | 213,019 / 61,209 | 10,366 | 1,286 |
| Staged 17e0 | 180,467 / 54,621 | 8,613 | 3,035 |
| Immediate 1fe0 | 269,824 / 75,732 | 12,916 | 1,286 |
| Staged 1fe0 | 227,058 / 67,899 | 10,846 | 3,035 |

The minimal staged union is 6,585 lines including three CSR-only
lines. Of 98,073 minified CSR bytes, runtime helpers account for
24,910, the loader 14,786, browser DOM 13,367, the DOM executor
7,557, lifecycle and shared state 9,550, the bridge 6,449, event
handling and writers 7,444, grants 5,016, relay 2,443, effects
2,410, session 1,923, adapters 1,662 and wire/probes 556. Runtime
helpers and loading alone consume 39,696 bytes. No size target
has been revised.

The only flagged function among 379 in CSR is the 3,327-line mount.
It encloses the per-mount functions and storage. SSR adds the shared
420-line prehydration journal and 163-line replay collection. In the
rich masks also review credential injection (234 lines), direct fetch
(400), WASM capability invocation (944), JS capability invocation
(514) and its nested fetch callback (255). These are inclusive source
spans. Do not add the nested spans to the size totals.

The staged minified digests for the four rows are as follows.

| Mask | SHA-256 |
|---|---|
| 1000 | `c676cbec26d3b5ac2fe11386d62ac83780315b660b02d40bfbc8123392a852db` |
| 1800 | `5eb124887d5dca794aca1623bc76e694d4adcc46aa1d73d96b6c4c121643b17d` |
| 17e0 | `3d11cc1f4969a253531e7f6a3dcf8f5b027643f90e429a63d8ce3952770aabd7` |
| 1fe0 | `12c836980f401eb032fc47823d179081a0d26324560ae4f613c790b540dcf5a0` |

### Full browser run at `69f54e2`

The reporting run completed 23 of 30 cases. Two CDP navigations
(lazy adapters and live events) hit Windows 10060. Five empty measurement
pages failed to load for applications, mounted clicks, dense relay,
paint and SSR startup. Partial series below completed their full
sample counts before those failures. Timings in a reporting run can
miss a threshold even if the behavior assertions pass.

| Workload | Immediate p95 / p99 | Staged p95 / p99 | Peak WASM KiB |
|---|---:|---:|---:|
| Grid 1,000 cells, ms | 5.480 / 7.015 | 5.180 / 6.340 | 2,624 → 2,752 |
| List 100 rows, ms | 1.935 / 2.395 | 2.025 / 2.705 | 640 → 640 |
| List 500 rows, ms | 8.825 / 11.070 | 8.595 / 10.310 | 1,600 → 1,664 |
| List 2,000 rows, ms | 35.975 / 41.000 | 36.745 / 44.150 | 5,312 → 5,568 |
| 1 actor, µs | 125 / 215 | 185 / 260 | 384 → 384 |
| 8 actors, µs | 90 / 140 | 115 / 170 | 2,176 → 2,176 |
| 32 actors, µs | 90 / 130 | 100 / 140 | 8,384 → 8,384 |
| 64 actors, µs | 90 / 110 | 105 / 125 | 16,576 → 16,576 |
| 100,000 sustained clicks, µs | 15 / 35 | 15 / 35 | 640 → 640 |

All four actor counts passed mount p95 and missed interaction p95.
Only 32 actors passed interaction p99. The 100-row list missed p99
by 2.94 percentage points. Both compiler profiles passed. CSR cold
gzip grew from 390,781 to 408,343 bytes (+4.49%), repeat from 352,227
to 376,064. CSR mount p95 fell from 37.3 to 36.2 ms. The site adopted
208 patches without fallback, reached 1,984 KiB on both paths and
went from 651,973 to 667,926 gzip bytes. Its navigation p95 went
from 86.2 to 87.2 ms. No production selection follows from this run.

### Optional bindings and complete mask coverage

OXC found free references to optional helpers even in the smallest
module. For example, a page property named `inspectHydration` could
affect relay selection. Bind absent features inside the module and
reject unavailable adoption and transport commands. Check module
scope after assembly and minification against an independent list of
browser and language globals. Keep the existing host assumptions.

Run the full comparison explicitly with the default compiler features.

```text
cargo test --locked --lib staged_all_mask_cache_parity -- --ignored
```

All 8,192 isolated masks passed. Seven kernel bits and the presence
of any of six lazy adapters give 256 distinct cache keys. For each
key the test parses the full source, checks lexical bindings, runs
independent minification, checks the resulting module, then compares
source, cached bytes and digest for each alias. This checks emission
and cache identity. Browser interaction evidence covers selected masks.

| Mask | Handwritten lines | Min / gzip bytes | Minified SHA-256 |
|---|---:|---:|---|
| 1000 | 4,375 | 98,183 / 32,624 | `469fb2e41cbb5f1cf934673f4398411cbe9577f56dfa22d68b4d3e5e7d038d84` |
| 1800 | 6,606 | 144,785 / 45,562 | `61b323537d67c0b4dc121c3e7bfa91bc00ab4b09cb25a9d786bd1afff78a6407` |
| 17e0 | 8,633 | 180,605 / 54,686 | `7b0ade9d57043f451811c201d4634e1b13f7689ec44d3c828b901ec7e841db2b` |
| 1fe0 | 10,864 | 227,251 / 67,956 | `2385d04cf0c6253f704316f7bb7afb55c7cd301254c7f7c6dd94339bc812472c` |

The two minimal variants share all but five CSR lines, for a union
of 6,611 handwritten lines. Each includes 3,035 raw generated bytes.
In 1000, the loader uses 14,957 minified bytes, runtime helpers 24,918,
DOM primitives and executor 20,772, events and writers 7,444 and bridge
6,488. The isolated release broker and actor remain unchanged. A trial
with `CARGO_PROFILE_RELEASE_OPT_LEVEL=s` and compressed relocations grew
the broker to 371,048 bytes (135,413 gzip), exhausting the cold budget.
A short ASCII reader missed fresh click p95 by +9.09%, +6.67% and
+10.53% against the immediate control in three runs. Keep the native
strict decoder.

All seven focused staged Chromium cases passed, including malformed
and truncated strings, NUL, BOM, multibyte text, page property getters,
a root moved by a throwing setter, live events, replay and streams.
The live events setup required one retry before the server received
any request. The driver can replace the initial browser once after
an unserved socket timeout. It also permits one restart of an empty
measurement wrapper before importing any modules. It logs those retries
and never retries a timing sample. The seven staged compatibility cases
and two target cases passed together.

### Enforced run at `ba461d9`

The full command with `WODGET_ENFORCE_6C_GATES=1` reached all 30
cases. One empty application wrapper needed a restart after remaining
at `about:blank`. All behavior assertions passed. Four cases failed
performance thresholds, so the command exited with status 101. The
following measurements precede the shared request cleanup change.

| Application | Cold gzip bytes | Mount p95 ms | WASM KiB |
|---|---:|---:|---:|
| CRM | 499,267 → 518,854 | 56.9 → 57.3 | 5,696 → 5,760 |
| CRM Board | 414,870 → 434,662 | 43.2 → 44.4 | 576 → 576 |
| Interactive Map | 416,260 → 436,051 | 44.4 → 43.5 | 768 → 768 |
| Plan Review | 417,874 → 435,397 | 41.5 → 39.2 | 768 → 768 |
| UI Controls | 391,861 → 409,506 | 34.0 → 37.0 | 448 → 448 |
| Canvas Board | 403,039 → 422,787 | 44.2 → 41.5 | 576 → 576 |
| Force Graph | 421,409 → 441,202 | 44.1 → 42.0 | 1,024 → 1,024 |
| CSR counters | 390,781 → 408,426 | 35.8 → 38.4 | 640 → 640 |
| Strict SSR counters | 426,672 → 443,102 | 36.0 → 36.4 | 640 → 640 |
| Site navigation | 651,973 → 667,718 | **79.4 → 95.6** | 1,984 → 1,984 |

Compiler median / p95 in µs was 14,588 / 16,981 → 14,683 / 16,225
for CSR and 16,078 / 17,119 → 16,179 / 16,863 for SSR. Both passed.
Site navigation missed p95 by 10.40 percentage points. It passed
in the previous full comparison. All measured memory limits passed.

| Interaction | Immediate p95 / p99 | Staged p95 / p99 |
|---|---:|---:|
| Grid 1,000 cells, ms | 3.895 / 5.880 | 3.850 / 5.265 |
| List 100 rows, ms | 2.480 / 3.850 | 1.680 / 2.225 |
| List 500 rows, ms | 7.235 / 12.115 | **7.685** / 12.135 |
| List 2,000 rows, ms | 26.360 / 29.780 | 25.945 / 29.675 |
| 1 actor, µs | 90 / 195 | **110** / 210 |
| 2 actors, µs | 100 / 205 | 105 / 205 |
| 8 actors, µs | 75 / 105 | **90 / 165** |
| 32 actors, µs | 95 / 115 | **105 / 140** |
| 64 actors, µs | 95 / 130 | **100** / 130 |
| 32 actors with dense relay, µs | 1,030 / 1,710 | 835 / 1,075 |
| 100,000 sustained clicks, µs | 20 / 30 | 20 / **35** |
| Click through first Paint, µs | 742 / 829 | 775 / 903 |

Bold values missed the measured gate. The 5 µs timer step can move
the sustained result across the threshold. The repeated misses on
fresh actor mounts also include larger gaps. A two-actor pass alone
cannot clear the interaction gate.

### Shared request lifetime

After `ba461d9`, the direct fetch, WASM and JS capability drivers
use `browserRequest` for per-request deadlines and dispatch accounting.
Issue order stays specific to each protocol. The staged broker admits
the send before the shell counts it. Parent abort clears an outstanding
deadline immediately, even if the transport has yet to settle. A single
finally block per driver closes the request, including on preparation
errors. The synthetic header conversion failure armed two deadlines,
sent only the initial load and left zero timers, in-flight requests and
terminal mappings. Unmount removed the deadline before the response
was released. Both focused Chromium transport tests passed.

This affects both protocols in network-capable masks. The 1000 and
1800 digests are unchanged. The 17e0 staged module is now 180,102
bytes (54,719 gzip), SHA-256
`e2bda749c60be1477b9b5a7091461d3821ecf9ed32edb5fe58ff11148938f192`.
The 1fe0 staged module is 226,745 bytes (67,989 gzip), SHA-256
`16438b0aba761d7c110236bb797fbb4a56a52b251715607a8d9e93a303abdbe2`.
The immediate equivalents are 212,512 / 61,263 and 269,308 / 75,779.
The WASM capability driver still spans 920 lines, direct fetch 377
and JS capability invocation 489. Continue reviewing the stream and
completion paths separately.

Regenerated all twelve precomputed variants. All 14 regular emitter
checks, the full mask audit, 21 packaging, 5 freeze, 12 serving,
54 target, 12 ordinary parity and 9 staged compatibility checks passed.
Formatting, strict Clippy and all 58 C1 registry obligations passed.

### Pinned loader after `153c178`

The WHST loader checks every module position before starting runtime
loads, including sparse entries. It checks both declared and relocated
identities in one pin table. Distinct actor WASM and slice resources
load once per mount, with independent actor instances. Aggregate WIR,
unpinned WASM compilation and the legacy binding calls remain confined
to compatible profiles. The shared copy helper now views ArrayBuffer
inputs as bytes. Previously the copy was all zeroes, which caused
the digest check to reject even the correct runtime.

Chromium exercised both raw and minified WHST modules. Ten invalid
configurations each recorded zero runtime fetches, zero commits and
an empty root. A valid mount used keyed WASM and WIR overrides and
caller-owned actor and broker buffers overwritten immediately after
calling mount. The second counter alone advanced. The ordinary mount
published 103 frames and left zero buttons after teardown. The
hydration, transport and stream fixtures also passed.

The following counts use the same local audit command and gzip
settings as above. The line columns separate nonblank handwritten
source and generated bytes. The size columns count the entire module.

| Profile and mask | Lines | Generated bytes | Minified bytes | Gzip bytes | SHA-256 |
|---|---:|---:|---:|---:|---|
| Shared 0000 | 4614 | 1286 | 101457 | 32036 | `01862ff150c95bd165bfbaad2c0d6fcc2a6442a63813f5cac79cb1b6ec11daee` |
| Shared 0800 | 6600 | 1286 | 147331 | 43321 | `779382d4b11fda8490447bc7337476cbddde9ea76f1deca79de1a1f9d50c40d2` |
| Immediate 1000 | 5833 | 1286 | 126483 | 38890 | `a513f69bed57c00ce3d36f64b83b25d1916df62baff55dc8f630aae3d0ff7e5d` |
| Staged 1000 | 4039 | 3035 | 90281 | 30710 | `32bd984d674995e66e06ea715f64fe6967b4b0949d18efa9d6b15863068d21bc` |
| Immediate 1800 | 8382 | 1286 | 183437 | 52988 | `bf5d4a4ba761ce5c6af46e0fd3bfc11bece357fb4dec927dd9de324f1dce60d6` |
| Staged 1800 | 6270 | 3035 | 136857 | 43441 | `0063ffecb6e49d3ae1cf9ca22c9feff9326e19a2c0eae97afbb5f891ca71ad2f` |
| Immediate 17e0 | 10332 | 1286 | 212555 | 61266 | `56ab4cb7738f9584a03cff9d086c92df03a3919ab3c076c4db192157c074f943` |
| Staged 17e0 | 8262 | 3035 | 172181 | 52774 | `a924b06d84c85b3a514daefea34486a90ffe75aae4938b0cf17e1ad405f673f4` |
| Immediate 1fe0 | 12882 | 1286 | 269351 | 75773 | `e3355f9a02da2f3115936ede4c7f3808cf97d703bde95b78cbcc3feda4e0db0f` |
| Staged 1fe0 | 10493 | 3035 | 218806 | 66049 | `cd808c3e8e6aa685f43c7ec2943ccaa3342a899a5889d17f171ca572cb7d1e5a` |

The staged minimal union fell from 6,611 to 6,275 handwritten lines.
Relative to the matched immediate profile, CSR saved 36,202 minified
bytes (28.6%) and 8,180 gzip bytes (21.0%). Strict SSR saved 46,580
minified bytes (25.4%) and 9,547 gzip bytes (18.0%). These counts
exclude the broker. All four provisional size goals remain open.

| Staged CSR attribution | Minified bytes |
|---|---:|
| Runtime helpers | 23,385 |
| Loader | 9,455 |
| DOM helpers and executor | 20,752 |
| Events and generated writers | 7,426 |
| WHST bridge | 6,498 |
| Broker, grants, wire and probes | 5,567 |
| Session, relay and effects | 6,847 |
| Adapter hooks | 1,658 |
| Lifecycle and shared state | 8,693 |
| **Total** | **90,281** |

A separate fixed-width Work encoding experiment added 239 compressed
broker bytes and missed fresh click p95 in three paired trials.
Reverted that encoding. Retained the test that truncates Finish at
each byte boundary and checks every telemetry word after a valid
retry of the incomplete input. A handled or lost acknowledgement
must never be retried. The rebuilt candidate WASI and import-free
broker digests returned to `36f56a40…` and `3a594eb9…`.

The broker suite passed including 17 wire tests. All 14 regular
emitter checks, both audits including 8,192 masks, 21 packaging
cases and 58 registry obligations passed. Formatting and strict
Clippy passed. The initial compatibility build ran out of disk
space while linking. With one build job the 5 freeze, 12 parity,
12 serving, 54 target and 9 staged compatibility cases passed.

### Enforced loader run at `0b4660e`

The full serial Chromium command with `WODGET_ENFORCE_6C_GATES=1`
completed all 30 cases in 392 seconds. It returned 101, with 25
passes and five failures in performance cases. All behavior assertions
passed, including the early streaming handshake, staged listeners,
strict edit preservation and recovery. The following table lists
every missed threshold, with the immediate value first.

| Measurement | Immediate | Staged | Increase | Limit |
|---|---:|---:|---:|---:|
| CRM mount p95 ms | 49.4 | 56.5 | 14.37% | 10% |
| List 500 p99 ms | 10.060 | 13.040 | 29.62% | 10% |
| 1 actor p95 / p99 µs | 125 / 205 | 155 / 240 | 24.00% / 17.07% | 5% / 10% |
| 2 actors p95 / p99 µs | 90 / 165 | 105 / 185 | 16.67% / 12.12% | 5% / 10% |
| 8 actors p95 µs | 90 | 100 | 11.11% | 5% |
| 32 actors p95 / p99 µs | 95 / 115 | 110 / 150 | 15.79% / 30.43% | 5% / 10% |
| 64 actors mount p95 ms | 103.110 | 114.420 | 10.97% | 10% |
| 64 actors p99 µs | 125 | 140 | 12.00% | 10% |
| First Paint end p95 µs | 670 | 709 | 5.82% | 5% |

The 32-actor dense relay passed at 1,015 / 1,210 → 840 / 1,140 µs.
Sustained clicks passed at 15 / 35 → 15 / 25 µs. First Paint end p99
passed at 795 → 858 µs. The grid, 100-row and 2,000-row lists passed.
All measured cold transfer and peak WASM gates passed.

| Startup | Cold gzip bytes | Repeat gzip bytes | Mount p95 ms | Compiler median / p95 µs |
|---|---:|---:|---:|---:|
| CSR | 390,794 → 406,496 | 352,230 → 376,064 | 39.4 → 36.5 | 14,340 / 15,986 → 14,288 / 15,868 |
| Strict SSR | 426,683 → 441,125 | 355,590 → 379,433 | 38.3 → 37.3 | 16,344 / 18,173 → 16,544 / 18,434 |
| Site | 651,973 → 665,712 | — | 85.6 → 90.4 | — |

Keep the immediate profile as the default. The loader reduced fixed
cost. Fresh clicks remain the repeatable performance problem.

### WASM capability driver after `0b4660e`

The shared driver now separates module lifetime, operation start, request
dispatch, streaming, single-result transport and typed completion. One
invocation holds the live grant and records whether dispatch and refusal
occurred. The outer finally block owns the instance even if cancellation
races instantiation. The request owns its deadline through completion.

The reader uses a single slice loop. A buffered response marks EOF on
its final slice. A reader reports EOF separately, and any earlier
capability EOF still requires checking for trailing data. Empty packets
count against the chunk limit. Failure cancels unread input once and
releases the lock. Single-result operations still buffer through EOF.
The new Chromium fixture compares split NDJSON over both input paths
and checks an empty packet followed by data after capability EOF.

The function audit no longer flags the former 920-line WASM driver.
Credential injection (234 lines), direct fetch (377), JS invocation
(489) and its mediated fetch (230) remain review items. Both minimal
shell digests are unchanged. The following byte counts include the
generated readers. The rich CSR profile saved 651 minified bytes and
grew by 568 compressed bytes.

| Mask | Immediate min / gzip | Staged min / gzip | Staged SHA-256 |
|---|---:|---:|---|
| 17e0 | 211,904 / 61,815 | 171,530 / 53,342 | `be0207f86852f2f4636393362b90635040e3c80400dca6ba04a40aa6e136249f` |
| 1fe0 | 268,700 / 76,324 | 218,156 / 66,597 | `9fedff1c3c45e36b765291f805aaedf4e5dd48687406157bb9638fcfc1eb10f2` |

Two static checks first failed because they located the non-2xx branch
by indentation. They now check the named handler, its position before
stream admission, the bounds and the typed failure path. All 54 target,
12 parity, 12 serving, five freeze, nine staged compatibility and 21
packaging cases passed. The complete mask audit, formatting, strict
Clippy and registry checks passed.

Set `WODGET_PROFILE_FRESH=1` on `cdp_staged_measure_mounted` to repeat
the component diagnostic. It uses a separate page after the paired
samples and wraps three WebAssembly entry points. Each click checks the
counter and requires one immediate validation or one staged prepare
and one finish. Wrappers and the 5 µs timer granularity affect these
numbers. The residual includes browser dispatch, DOM work, all JS and
other exports. These are means in µs across 100 fresh mounts per
profile. The 900 subsequent clicks follow the first in the same mounts.

| Profile | Actor | Validate or prepare | Finish | Residual | Total |
|---|---:|---:|---:|---:|---:|
| First immediate | 72.00 | 5.20 | 0 | 48.05 | 125.25 |
| First staged | 62.85 | 6.30 | 4.85 | 54.80 | 128.80 |
| Later immediate | 29.92 | 3.14 | 0 | 16.72 | 49.78 |
| Later staged | 29.66 | 3.87 | 2.64 | 20.77 | 56.93 |

The extra acknowledgement and the residual both warrant attention.
The diagnostic does not alter the independent promotion samples.

### Reply binding after `227b6b5`

The common reader checks the 20-byte owner and the expected turn
before decoding commands, including during inspection. Retirement
requires the same owner, exact length and, for Finish, the reported
prefix index. A malformed reply takes the channel failure path.
Seven focused Chromium cases passed, with a fresh browser retry for
an unserved transport fixture. The synthetic reader cases rejected
truncated batches, a wrong turn and a retirement naming another owner.

The browser retained exact-size views. A trial with variable-size
views over reusable backing storage missed fresh-click p95 on all
three runs (20.00%, 5.88% and 12.50% slower). A separate Rust trial
skipped empty deltas after validating the full frame. That also missed
p95 three times and added 64 gzip bytes to the WASI broker. Reverted
both optimizations. The native regression case still checks that
value-only frames require acknowledgement and publish telemetry,
and that reparenting with an unchanged node count updates both
parents. The 17 broker library, 23 DOM and 17 wire tests passed
with the original broker code and the rebuilt binaries match the
previous hashes.

| Staged mask | Handwritten lines | Generated bytes | Minified bytes | Gzip bytes | SHA-256 |
|---|---:|---:|---:|---:|---|
| 1000 | 4051 | 3035 | 90521 | 30806 | `81aa0bfdcc58aa6dcec816a21ccafd55b01831dfff49c9f01a7497ed05ebcc4c` |
| 1800 | 6281 | 3035 | 137074 | 43519 | `5456360a92b8fe17b298069eceb6af6d98165b336850018f409db273119f3a14` |
| 17e0 | 8181 | 3035 | 171770 | 53430 | `0e2f863f983cf014fc5dec231a9a859d3b34c34a7cc1de2f1779cb3e700739f8` |
| 1fe0 | 10411 | 3035 | 218373 | 66693 | `25fcb70a1b34cb39027220ca1049c7447d0df1abfe8115a765db938633ba9c31` |

The minimal union has 6,286 handwritten lines. Relative to the
pinned loader measurement, the bridge now accounts for 6,788
minified CSR bytes, DOM execution for 7,343 and relay for 2,424.
The other categories are unchanged.

### JavaScript outside the formal scope

The following counts use unminified source emitted by
`export_shell_audit` after the reply binding checks. They count
nonblank lines including comments, with generated glue included in
the totals. The browser shell and the glue both remain C1. A line
count measures review volume. It cannot establish whether a property
could be proved.

| Isolated shell | Immediate handwritten | Immediate total | Staged handwritten | Staged total |
|---|---:|---:|---:|---:|
| Minimal CSR 1000 | 5,833 | 5,874 | 4,051 | 4,124 |
| Minimal SSR 1800 | 8,382 | 8,423 | 6,281 | 6,354 |
| Minimal union | 8,386 | 8,427 | 6,286 | 6,359 |
| Rich CSR 17e0 | 10,239 | 10,280 | 8,181 | 8,254 |
| Rich SSR 1fe0 | 12,789 | 12,830 | 10,411 | 10,484 |

For the union, start with SSR and count the nonblank CSR-only lines
in an ordered comparison of `1000.raw` against `1800.raw` under
`target/6c-audit`. The immediate pair has four CSR-only lines, the
staged pair five. Both profiles in each pair share the same generated
glue, 41 lines immediate and 73 staged. No mount loads the union.
The staged pair saves 2,068 total lines (24.5%). It still exceeds
the handwritten goal by 2,286 lines. These are shell-only figures.
Separate adapter modules, bootstrap, stream swap, vendor runtimes
and app-specific JS are outside this count.

### Historical estimate for the retired 4,000-line target

The owner retired this target. The earlier estimate below is retained
for comparison. A 3,900-line design would have to remove
2,386 handwritten lines from the minimal union. The following budgets
are proposals for the next measurement, with no change to the gate.

| Scope | Current | Proposed | Required reduction |
|---|---:|---:|---:|
| Minimal CSR | 4,051 | 2,700 | 1,351 |
| Additional SSR lines | 2,235 | 1,200 | 1,035 |

1. Keep the authority to resolve overrides, check bytes and select
   actual browser instances in the loader. Have the compiler emit
   compact per-actor startup tables and the broker admit their effective
   relationships after its own pin check. Replace redundant surface,
   grant and relay bookkeeping with the accepted registration. Measure
   descriptor bytes and check rejection before any affected load.
2. In the current minimal SSR source, replay admission helpers account
   for 145 nonblank lines and the block from prefix checks through
   collection for 482. Keep script discovery, root identity and
   observation capture in the browser. Extend Rust's existing replay
   matching with bounded record validation and admission encoding.
   Preserve strict duplicate, ordering, number and malformed-input
   behavior. Even deleting all 627 lines would leave 408 more lines
   to cut from the proposed SSR budget. Review fallback planning,
   activation scheduling and edit journal decisions next.
3. Count the entire JS output as well as handwritten source. At the
   current 73 generated lines a 3,900-line handwritten shell would
   have 3,973 total lines. Recompute this whenever the generator changes.
   The fixed CSR runtime helpers (23,385 bytes), loader (9,455) and
   DOM (20,699) already sum to 53,539 minified bytes. The former 40 KB
   target is now a historical reference. Prioritize eliminating duplicated
   policy and making remaining host effects easy to audit.

Stop an experiment if it shifts work into a second required script,
compromises early rejection, increases the per-event call count or
drops a supported mask. Recheck total cold transfer and first-click
time with the same independent reference mount.

### Enforced run at `3982b19`

The 30 paired and compatibility cases finished in 349 seconds in local
Chromium. Twenty-five passed and five failed their performance assertions.
Functional assertions passed. The failures were force graph mount p95
(+18.50%), list 100 p95/p99 (+10.00%/+25.15%) and list 2000 p99
(+10.37%), two-actor click p95/p99 (+11.76%/+20.00%), the fresh
scale sweep (1, 8, 32 and 64 actors missed p95, 1 and 8 missed p99),
and click-to-paint p95 (+6.97%). The first site sample was unusually
slow on the candidate (3,308 ms). The 100-pair site p95 was 175.1 ms
immediate and 88.9 ms staged. The site median rose from 56.5 to 68.2 ms.
Compiler, memory and startup gates passed. The compressed cold totals
increased by 4.04% CSR, 3.40% SSR and 2.22% site. Keep the candidate opt-in.

### Shell source extraction after `3982b19`

The compiler embeds 218 JS, HTML and CSS inputs under
`src/backends/wasm/dom_shell/assets/`, including 12 generated modules.
The SSR crate embeds 23 streaming templates. See the
[audit guide](../src/backends/wasm/dom_shell/ASSETS.md). The source
inventory grew from 183 to 424 entries. The pre-extraction parity test
checked all 12 cached variants against live Oxc before cache regeneration.
All ten audit masks and profiles matched their prior SHA-256 digests
for both raw and minified output. The source move earns zero reduction
in JS lines or bytes. All 36 SSR library cases, the 14 ordinary emitter
tests and the two mask audits passed.

### Broker-owned effect and store replay after `72d4c4c`

The staged SSR shell no longer selects host replay classes or query
grants, supplies approval slots, maps store names to numeric IDs,
reconstructs admitted response bytes or maintains a separate admission
call for each store update. Rust holds an ordered plan, accepts one
observation per step and requires admission before its response frame.
The old immediate replay API rejects calls on a bound WHST channel.
See [the staged replay protocol](pre-stage-6c-dom-shell-spec.md#81-staged-replay-observations).
This changes the experimental pair. Never mix old and new artifacts.

| Mask | Raw JS bytes | Minified | Gzip | Handwritten nonblank lines |
| --- | ---: | ---: | ---: | ---: |
| 1000 | 173,489 | 90,532 | 30,798 | 4,051 |
| 1800 | 258,763 | 132,597 | 42,472 | 6,101 |
| 17e0 | 346,816 | 171,780 | 53,430 | 8,181 |
| 1fe0 | 432,110 | 213,896 | 65,631 | 10,231 |

Five CSR-only lines bring the minimal handwritten union to 6,106,
down 180 from the extraction and 2,280 from the immediate path. The
73 generated lines remain in scope for review. All six reference
profiles still match both prior hashes. The new wire tag changes the
staged CSR reader too. SSR loses 4,477 minified bytes. Neither the
strict JSON envelope checks nor the observer and host assumptions
have moved into the formal scope.

| Artifact | SHA-256 |
| --- | --- |
| Staged 1000 | `21f6e01184bcc0eb1c4a1e49edf32f143e90c1ae1d6c1c63f1ddbd93a8373aa2` |
| Staged 1800 | `b7fddc5a390ade5bf8280a7b0d895b915370c9dd3a34d088d0b5443dfe206829` |
| Staged 17e0 | `020cb728fabf7ec42500ab02c64306fc12a3b31c772fc8d26778556ddeda4eed` |
| Staged 1fe0 | `83080e3c217b29aec08d9a52f1974af4b8bd52da3d754f43443571089d1288f8` |
| Candidate WASI, 352,070 bytes, 127,370 gzip | `8dbe73b2e2e70cb6bd575aa50bcd0ff577169c047292dbd5a7889d3b3e67ad55` |
| Candidate import-free | `5b16226a3dc2a52da54e367a5073ecb81d3ae354bb104facf0d422aa1a19f501` |
| Default WASI rebuilt for compatibility | `71de6836d8064a906e04aad66746675dbbf51180fb585472968dca2f0d564935` |

The 19 independent host wire tests include actor-bound grant lookup,
different declared and approved positions, missing approval, stale
identity, invalid payload, skipped and repeated delivery, and a bad
second store row followed by the same valid first row. The browser
fixture confirms the two-row replay only after delivery. A duplicate
row never reaches confirmation. Source inventory coverage is now 432
files. Results are local C1 evidence.

### Replay checks and smaller staged export surface

At `4d08e76`, 21 packaging tests, 83 default freeze, serve, target
and parity tests, nine staged compatibility cases and eight focused
Chromium cases passed. The 31-case enforced run passed 24 cases in
500.71 seconds. The application wrapper timed out twice at
`about:blank` after CRM and Plan Review missed mount p95. A separate
complete seven-app run missed CRM Board and Plan Review mount p95
(+12.80% and +10.26%) and Canvas Board cold gzip (+5.12%,
403,050 to 423,698 bytes). Neither run passed.

The six other failures in the 31-case run were timing gates.

| Workload | Observed misses |
| --- | --- |
| List | 100 rows p95 +8.76%, p99 +30.09%. 500 and 2,000 rows p99 +13.83% and +16.53% |
| Two actors, fresh | p95 100 to 110 µs, p99 175 to 220 µs |
| Fresh scale | 1, 8, 32 and 64 actors all exceeded p95 and p99 limits |
| 100,000 sustained | p95 20 to 25 µs, p99 40 to 45 µs |
| First paint | p99 684 to 920 µs |
| Site navigation | Mount p95 107.4 to 133.5 ms |

Counter startup and compiler memory passed. Cold gzip grew 4.74%
for CSR, 3.78% for SSR and 2.43% for the site. Paired performance
runs use the frozen 313,752-byte WASI broker
`577f25691c8145cf871467e20c64f99715073d01f7d7a94b5380f577967d1a9f`.
The rebuilt immediate broker above is a separate compatibility check.

After that run, removing the two immediate replay exports exposed a
stale list in the browser validator. Seven of eight focused cases
rejected the new broker before mount. The compiler now emits required
staged function names from the packaging tables. The corrected loader
passed all eight cases, the module globals check and the exhaustive
8,192-mask cache comparison. All twelve reference digests still match.
The inventory now pins 435 inputs. See the [source guide](../src/backends/wasm/dom_shell/ASSETS.md).

| Mask | Raw JS bytes | Minified | Gzip | Handwritten nonblank lines |
| --- | ---: | ---: | ---: | ---: |
| 1000 | 173,183 | 90,363 | 30,738 | 4,034 |
| 1800 | 258,457 | 132,428 | 42,411 | 6,084 |
| 17e0 | 346,510 | 171,611 | 53,379 | 8,164 |
| 1fe0 | 431,804 | 213,727 | 65,566 | 10,214 |

The union has 6,089 nonblank lines plus 73 generated writer and
codec lines. The count includes the declaration containing the Rust
export list. Its change from 18 lines to one explains 17 lines of
the decrease. The actual decision removed is which ordinary broker
functions must exist at startup. JavaScript still checks the instance
and ABI results. The staged WASI broker saves 2,915 raw and 1,261
compressed bytes relative to `4d08e76`.

| Artifact | SHA-256 |
| --- | --- |
| Staged 1000 | `070d48580c8ef18edbfb88b6e8bfd17b8a1687a27b356b3fc6750e5ae5269d7c` |
| Staged 1800 | `e729413b4b49e8ef02fce31f8f8091a9f9852fc848c7f0ad0af65d3ed18639fe` |
| Staged 17e0 | `62ea7774a8c3e90151d077bec6e1e4466aeae69a73235f77ab1501d15f69821f` |
| Staged 1fe0 | `f206ca79f0974be4f8317ac2c31a1b2d861ef46047c0460a92ab89cfd1a6cfc1` |
| Staged WASI, 349,155 bytes, 126,109 gzip | `d5a910d72e51fa45407432ef75cfb4055ce950370ecac958f936912bfd8bf0da` |
| Staged import-free, 330,358 bytes | `43d414bd6a62467f26ab6244232b87d52483463a902414e6dac1955624c2198e` |

The corrected pair passed the seven-application group with enforcement
enabled (136.01 s). The UI Controls wrapper needed one retry after
opening at `about:blank`. Both profiles ran before comparison. All peak
WASM checks passed. The nine staged Chromium compatibility cases also
passed on this pair. These are local results. Variation between runs
and the open interaction, paint and site gates still preclude promotion.
The full 31-case result above predates the export change.

| Application | Cold gzip bytes, immediate to staged | Change | Mount p95 ms, immediate to staged |
| --- | ---: | ---: | ---: |
| CRM | 499,848 to 519,096 | +3.85% | 87.5 to 85.5 |
| CRM Board | 415,480 to 434,862 | +4.66% | 43.1 to 43.8 |
| Interactive Map | 416,870 to 436,250 | +4.65% | 49.8 to 48.3 |
| Plan Review | 418,481 to 435,543 | +4.08% | 37.6 to 38.5 |
| UI Controls | 391,873 to 409,141 | +4.41% | 39.4 to 37.8 |
| Canvas Board | 403,050 to 422,429 | +4.81% | 46.5 to 42.3 |
| Force Graph | 422,019 to 441,400 | +4.59% | 46.9 to 47.0 |

### Actor publication after `812c7e0`

The owner retired the 4,000-line target. Use [the language and browser
decision criteria](pre-stage-6c-dom-shell-spec.md#31-which-decisions-belong-in-rust)
and the [remaining decision review](../src/backends/wasm/dom_shell/ASSETS.md#where-to-look-for-remaining-decisions)
to evaluate progress. A deterministic counter example now has one owner.
The staged shell has no per-actor telemetry map. Rust computes counter
resets, hook deltas, commit and reconciliation flags, and updates the
four totals in constant time on the matching successful Finish. See the
[wire change](pre-stage-6c-dom-shell-spec.md#published-counters).
It adds 41 reply bytes per live frame and no extra broker call.

The native counts were 17 library, 24 DOM and 20 wire tests passed,
with one ignored native benchmark. Independent expected bytes cover
two actors, a total above u32, decreases and unchanged counters,
and stale and duplicate acknowledgements. Each partial write prefix
failed without contributing a counter to the sibling's next snapshot.
An effect without patches caused reconciliation without a DOM commit.

The first browser comparison caught a retained-reference difference.
The immediate live stats object exposes an array updated in place.
Replacing that array changed earlier observations despite identical
hook rows. The corrected staged executor preserves the live array.
The readable and minified comparisons both matched across two actors,
six hook calls, values copied at each read, retained references and
the disposed snapshot. The 44 compiler cases passed. All twelve
immediate and legacy raw and minified reference hashes still match.
The source inventory covers 439 files. Both diagnostic emitter runs
passed, including the 8,192-mask comparison. All nine focused browser
cases passed in 114.70 s. The unserved store and stream fixtures each
needed one fresh browser after a navigation timeout.

| Mask | Raw JS bytes | Minified | Gzip | Handwritten nonblank lines |
| --- | ---: | ---: | ---: | ---: |
| 1000 | 172,682 | 90,352 | 30,704 | 4,023 |
| 1800 | 257,992 | 132,404 | 42,362 | 6,074 |
| 17e0 | 346,009 | 171,597 | 53,328 | 8,153 |
| 1fe0 | 431,339 | 213,700 | 65,518 | 10,204 |

The minimal handwritten union has 6,079 lines and the generated
writers and codec add 73. The WASI broker grew by 935 bytes,
256 gzip. The seven-application timing run above used the older
pair. The performance gates remain open.

| Artifact | SHA-256 |
| --- | --- |
| Staged 1000 | `97b2cf108a34d4af8cbea27a3a7ddbe2216e38d0f46b020e3786a0b2339dc27c` |
| Staged 1800 | `639a36e3948037034db6548479a46590f3b2723bbbb02642acdef0ab5c00d9bd` |
| Staged 17e0 | `fb0cfd5f582668f681fc6c71e0b9a7cb4f6a7e0e96084e922647b97471d2b08c` |
| Staged 1fe0 | `162367b110ac5920c693e3b2d4100548d9852a845181819c2c9d1f1427b48c7e` |
| Staged WASI, 350,090 bytes, 126,365 gzip | `c262b0d40d3189f18990cb16b6b3ad8b3cefd4b3f6b143e1ab003a2b9b4a0671` |
| Staged import-free, 331,293 bytes | `c5421f6b62f4c6223dff005aabeb8cf0798bd99cc3b4ba9ac0a1ccd28813373d` |

The focused enforced run finished in 13.74 s with one pass and one
failure. Other local compiler jobs were active around this run. Treat
it as diagnostic and retain the failures. The two-actor mount p95
grew from 29.595 to 34.390 ms (+16.20%). Fresh interaction p95 rose
from 155 to 170 µs (+9.68%), while p99 fell from 275 to 255 µs.
Across 100,000 sustained clicks p95 stayed at 35 µs and p99 went
from 120 to 115 µs. Both peaked at 655,360 bytes of WASM memory.
No isolated timing result attributes the difference to the new fields.

## Staged host operation registration after `f561898`

The [registration contract](pre-stage-6c-dom-shell-spec.md#441-host-operation-registration)
moves the name-to-ID assignment, grant indexing and replay classification
into the broker. JavaScript sends each scoped grant once. Both live calls
and replay use the installed table. The new staged pair rejects missing
actor rows, duplicate grants and unknown adapters at startup. The immediate
and legacy profiles retain their original behavior. The browser remains
responsible for using the captured manifest and executing the selected
adapter faithfully.

| Mask | Raw JS bytes | Minified | Gzip | Handwritten nonblank lines |
| --- | ---: | ---: | ---: | ---: |
| 1000 | 171,944 | 90,183 | 30,650 | 4,001 |
| 1800 | 257,124 | 132,175 | 42,309 | 6,049 |
| 17e0 | 345,271 | 171,435 | 53,257 | 8,131 |
| 1fe0 | 430,471 | 213,471 | 65,445 | 10,179 |

The minimal union is 6,054 handwritten lines and 73 generated lines.
The WASI binary shrank by 986 bytes and grew by 336 bytes after gzip.
The 12 raw and minified reference digests were unchanged. Both emitter
diagnostics passed, including all 8,192 masks. The 45 focused compiler
checks include agreement with the compiler's complete adapter list and
the refreshed 449-file source inventory.

| Artifact | SHA-256 |
| --- | --- |
| Staged 1000 | `6b28968b0031eaf4470f4c5b299a100b71be79c20e07861acc41f42a0afb7fbb` |
| Staged 1800 | `12651282cf918f0f5e25098d6809b54d4ce9ed6ce10ff8b419519a4d8beb89d1` |
| Staged 17e0 | `f2893e394ff37541d52632219f8ca2ddabf3554d3f77f25cd6e77d67ad9b9f74` |
| Staged 1fe0 | `e6e61f0aee7e5c810ae7d6d4478cfbaf92cec1e2ff7b1fcd1bd467a97b0870e2` |
| Staged WASI, 349,104 bytes, 126,701 gzip | `8f38824006c1e0ed624dc28456b7aba74d30eb829ba96729945b77985790ea58` |
| Staged import-free, 330,313 bytes | `cfcd81852bcda175901da2796b73091bd563e4eac5fc52c3364d5086fcd1d179` |

The native candidate run passed 17 library, 35 broker, 24 DOM, 23 wire
and 11 other cases with one ignored benchmark. The new tests exercise
canonical IDs, per-actor membership, immutable installation, DOM actor
count mismatch, all truncated prefixes and rejection without partial
state. Each actor, grant, operation, name and byte limit has exact
and over-limit cases.

In the staged CDP run eight of ten cases passed initially. The click and
registration fixtures timed out before mounting. Both passed with fresh
browsers. For both readable and minified builds six malformed manifests
failed before any frame or DOM node became visible. Mutating the caller's
tables during startup still gave the two expected commits. Five of seven
staged parity cases passed initially. The plan review and standalone
editor cases hit CDP navigation timeouts. Both passed separately, as did
both staged WASM target browser cases.

The enforced seven-application comparison passed in 137.83 s. Each row
uses 100 alternating pairs. Four blank wrappers required a fresh browser
before measurement. Both profiles agreed on rendered counts, attempts,
frames, patches and loaded adapters. There were no actor faults, retained
terminal mappings or leftover mounted children. Peak WASM memory grew by
one 65,536-byte page on CRM and stayed equal elsewhere.

| Application | Cold gzip bytes, immediate → staged | Change | Mount p95 ms, immediate → staged | Change |
| --- | ---: | ---: | ---: | ---: |
| CRM | 499,848 → 519,524 | +3.94% | 90.8 → 94.1 | +3.63% |
| CRM Board | 415,480 → 435,282 | +4.77% | 42.9 → 40.5 | -5.59% |
| Interactive map | 416,870 → 436,670 | +4.75% | 47.6 → 48.3 | +1.47% |
| Plan review | 418,481 → 436,012 | +4.19% | 45.9 → 46.8 | +1.96% |
| UI controls | 391,873 → 409,608 | +4.53% | 37.7 → 39.4 | +4.51% |
| Canvas Board | 403,050 → 422,895 | +4.92% | 41.9 → 38.9 | -7.16% |
| Force graph | 422,019 → 441,822 | +4.69% | 38.5 → 39.0 | +1.30% |

The earlier interaction and site timing failures remain open. This
comparison measures startup and loaded resources.

## Strict transaction preflight and shared slot admission after `f4c1734`

The staged broker now [checks complete replay plans](pre-stage-6c-dom-shell-spec.md#81-staged-replay-observations)
in slot order before accepting the first strict actor frame. Its
contiguity check covers both lists, intervening effects, unnumbered
updates, repeated batches and changes in transaction ID or presence.
Non-strict recovery still groups adjacent rows locally to each list.
The existing browser JSON reader checks that optional numbers are
representable before writing them. JavaScript no longer maintains
a parallel transaction cursor or set of closed batches.

The [named slot table](pre-stage-6c-dom-shell-spec.md#442-slot-registration)
reaches the same Rust surface admission from early loading and final
binding. One browser serializer now handles early, held and final
subtrees. Early loading declines malformed surface declarations. The
staged pair dropped two unused broker exports and the redundant
unnamed slot transfer. The intermediate WASI build after adding strict
plans was 349,978 bytes, 127,097 gzip. After the registration changes it
was 348,615 bytes, 126,696 gzip, five gzip bytes below the prior pair.

| Mask | Raw JS bytes | Minified | Gzip | Handwritten nonblank lines |
| --- | ---: | ---: | ---: | ---: |
| 1000 | 169,942 | 89,236 | 30,365 | 3,962 |
| 1800 | 249,470 | 128,744 | 41,398 | 5,878 |
| 17e0 | 343,269 | 170,472 | 53,024 | 8,092 |
| 1fe0 | 422,817 | 210,033 | 64,587 | 10,008 |

The minimal union has 5,883 handwritten lines, down 171. Generated
writers and the codec contribute another 73 lines. All twelve immediate
and legacy reference digests matched.

| Artifact | SHA-256 |
| --- | --- |
| Staged 1000 | `fdd6eb9b98f2f5f9d368b590a9173f8288f4c386c26fc1272d8b464e88fedde3` |
| Staged 1800 | `95264acc2ce7d18bc99b53ac8126bf8196d9193d90461a2d5b8ef9f1f3b41639` |
| Staged 17e0 | `b59d8a829cbd489df3af9362f08a99acad2b61b8218c74359427f1050cd6f29b` |
| Staged 1fe0 | `ab79342850653c35c0a35520e69f80ffa96d6c4762363ff080f23afa629e1376` |
| Staged WASI | `7046e51eeaeede299f43734f873010b6d754eb0367bd3675113d1222fa22e0e6` |
| Staged import-free, 329,846 bytes | `bbf43bed06ae6d5b6bf7740db4094d7d31fe544bf165c4c2c52858717008111b` |

Both broker release targets used the relocation compression flags above.
The native broker passed 112 tests with one benchmark ignored. The
new cases include the exact shared 1,024-record limit, one over,
all proper prefixes of a two-row plan, invalid final actors, inspection
before prepare and duplicate prepare. The real browser store fixture
checks that transaction mismatches and batch splits on the second actor
produce zero frame callbacks and zero confirmations. Duplicate store
rows are separately rejected at delivery. All 17 targeted Chromium
cases passed in 81.68 s, including the streaming handshake, recovery,
typing during preload, long input, nested events and transport.

The compiler passed 45 focused tests and the inventory covers 461
sources. The 8,192-mask comparison passed. The first size diagnostic
still expected the immediate DOM helper and failed. The corrected
attribution covers the staged helper and slot writer separately.
Windows refused to relink the running mask test executable. Once it
exited the focused tests and corrected size diagnostic passed.

The enforced comparison selected `paired_applications`, `paired_startup`,
`paired_site`, `paired_compilation`, `cdp_staged_measure_mounted` and
`cdp_staged_sustained`. Wodget builds finished before sampling. Unrelated
compilation was observed on this machine during setup. The timings
cannot isolate a cause. All misses remain recorded against the original
thresholds. Figures run from the immediate profile to the staged profile.

| Application | Cold gzip, bytes | Mount median, ms | Mount p95, ms | p95 change | Peak WASM, KiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| crm | 499848 → 519298 | 46.6 → 47.6 | 71.1 → 76.2 | +7.17% | 5696 → 5760 |
| crm-board | 415480 → 435053 | 21.1 → 22.9 | 32.0 → 41.4 | **+29.37%** | 576 → 576 |
| interactive-map | 416870 → 436442 | 24.2 → 24.6 | 38.7 → 43.2 | **+11.63%** | 768 → 768 |
| plan-review | 418481 → 435769 | 21.0 → 21.3 | 40.7 → 40.1 | -1.47% | 768 → 768 |
| ui-controls | 391873 → 409337 | 18.6 → 18.6 | 39.7 → 40.4 | +1.76% | 448 → 448 |
| canvas-board | 403050 → 422627 | 21.6 → 20.5 | 39.3 → 33.3 | -15.27% | 576 → 576 |
| viz-force-graph | 422019 → 441592 | 21.8 → 21.4 | 37.5 → 39.2 | +4.53% | 1024 → 1024 |

The seven applications matched on DOM counts, text length, request
attempts, frames, patch counts and adapter loads across 100 alternating
pairs each. No actor faults, stale terminal mappings or mounted children
remained. Cold transfer and peak memory passed across the corpus.
CRM Board and interactive map exceeded the mount p95 allowance.

| Paired measurement | Immediate | Staged | Gate |
| --- | ---: | ---: | --- |
| CSR compile and attach median / p95, µs | 23,916 / 27,990 | 24,038 / 28,622 | Pass |
| SSR compile and attach median / p95, µs | 29,319 / 33,772 | 29,183 / 33,269 | Pass |
| CSR cold gzip, bytes | 390,794 | 408,257 | Pass |
| CSR mount p95, ms | 34.7 | 36.5 | Pass |
| Strict SSR cold gzip, bytes | 427,232 | 441,742 | Pass |
| Strict SSR mount p95, ms | 32.6 | 33.3 | Pass |
| Two-actor mount p95, ms | 29.26 | 27.88 | Pass |
| Two-actor clicks p95 / p99, µs | 105 / 175 | 115 / 180 | **Miss p95** |
| Sustained clicks p95 / p99, µs | 25 / 70 | 30 / 95 | **Miss both** |

Across 100,000 sustained clicks each profile published 100,002 frames,
finished at 100,000, retained zero live mappings and peaked at 655,360
WASM bytes. Both startup cases also peaked at 655,360 bytes. The two
actor sample recorded first-click p95 of 150 → 170 µs and subsequent
click p95 of 75 → 80 µs.

The prerendered site passed. Navigation to observed host readiness p95
went from 117.7 to 124.6 ms (+5.86%), cold gzip from 651,589 to 665,824
bytes (+2.18%) and peak WASM memory stayed at 2,031,616 bytes. Both
profiles hydrated without fallback. The six enforced tests finished
in 155.22 s with three passes and three failures. Promotion stays
blocked on the failed workloads and remaining review items.

### Click cost and the WASM boundary

On the same pair, `WODGET_PROFILE_FRESH=1` ran a second, independent
two-actor comparison before the diagnostic wrappers. Its mount p95 was
36.68 → 32.63 ms, click p95 was 115 → 130 µs (**miss**, +13.04%) and
click p99 was 245 → 265 µs (+8.16%). The measured click path still
needs work. The follow-up diagnostic wraps actor dispatch and each
broker frame call in a separate page. These are component **means in
µs**, not a decomposition of the p95 or p99.

| Click sample | Actor | Validate or prepare | Finish | Remaining work | Total |
| --- | ---: | ---: | ---: | ---: | ---: |
| First, immediate | 74.00 | 4.25 | 0 | 52.05 | 130.30 |
| First, staged | 56.80 | 4.95 | 4.35 | 54.85 | 120.95 |
| Later, immediate | 25.49 | 2.73 | 0 | 14.53 | 42.76 |
| Later, staged | 26.62 | 3.49 | 3.01 | 19.08 | 52.20 |

Each profile contributed 100 first clicks and 900 later clicks. The
later mean difference of 9.44 µs includes 3.77 µs in the two broker
calls relative to the single immediate call. The 4.55 µs difference
in remaining work includes browser dispatch, other exports, copying,
decoding, DOM work and instrumentation. These samples do not separate
those costs. Actor dispatch differed by 1.13 µs. Rounding accounts for
the 0.01 µs difference. First-click means are sensitive to warm-up
and outliers. The browser clock quantizes individual readings.

The separate `cdp_staged_boundary_cost` case runs on a mounted local
counter. It rotates three operations over five warm-up batches and
31 timed batches of 50,000 operations each. It checks results, then
checks the next counter click. Times include loop and checksum costs.

| Operation | Median ns per operation | p95 of batch averages, ns |
| --- | ---: | ---: |
| Constant ABI version export | 5.0 | 8.3 |
| Read broker output length | 6.5 | 9.6 |
| WHST effect count including a 13-byte request and checked 16-byte reply | 110.9 | 125.0 |

These controls measure hot repeated calls. They cannot price a cold
crossing or predict a real frame latency. A full acknowledgement checks
the pending ticket, commits staged state and produces publication data.
The controls suggest measuring that work and the surrounding browser
path separately before changing the number of crossings. They do not
explain differences in application load or compilation time.

### Direct actor dispatch experiment after `6fc0159`

The trial replaced dynamic actor export selection with direct calls,
copied the reply before returning to a listener and only sampled the
broker steps used by the probe. These changes added a separate staged
call helper. The following independent pairs use the same immediate
reference, first in each cell. Timing is in µs except mount in ms.

| Pair | Mount p95 | Fresh click p95 / p99 | Sustained p95 / p99 |
| --- | ---: | ---: | ---: |
| 1 | 29.26 → 29.72 | 90 / 165 → 105 / 185 | 20 / 45 → 20 / 40 |
| 2 | 26.42 → 29.18 | 90 / 160 → 105 / 165 | 15 / 35 → 15 / 40 |
| 3 | 30.60 → 30.32 | 85 / 125 → 95 / 145 | 20 / 50 → 20 / 55 |

All three fresh p95 comparisons missed. Pair 2 also missed mount p95
and sustained p99. Fresh p99 missed in pairs 1 and 3. In the separate
diagnostic for pair 3 the 900 later clicks averaged 39.60 → 48.83 µs.
Actor dispatch averaged 23.27 → 24.66 µs, validation or preparation
2.43 → 3.23 µs, finish 0 → 2.64 µs and the remainder 13.89 → 18.31 µs.
There was no repeatable reason to keep a second dispatch implementation.
The trial was removed before changing nested observation admission.

## Nested input admission after `6fc0159`

The first measurements in this section precede the follow-up
[stats read inside the setter](#stats-read-inside-the-setter).

The [nested input protocol](pre-stage-6c-dom-shell-spec.md#nested-input-during-a-required-write)
moves focus admission and the overflow decision into the session.
Rust can discard an interrupted turn before the browser attempts to
acknowledge it. The browser still owns the event sample, the number
of captured entries and the identity of the listener. A capture
exception now stops publication even if the browser consumes that
exception inside event dispatch. The immediate default is unchanged.

The native candidate suite passed 114 checks with one ignored. The
wire cases cover truncation, stale writer and target fields, a live
sibling focus target, all five eligible names, listener zero, the
queue boundary, cancelability, an unknown name and a late successful
acknowledgement attempt after rejection. Chromium passed all 17 selected
compatibility cases and all nine selected adapter and target cases.
The live setter fixture checked the sequence of 258 frame publications
after 256 focus observations. With 257, a cancelable focus, a sampling
exception or a nested click, only the initial mount published. The
fixture also checked disposal and remount.

The compiler passed 45 focused tests and both artifact checks, including
all 8,192 isolated masks. All 12 immediate reference digests matched.
The handwritten union is 5,912 lines. The extra 29 lines include the
conditional observation exchange and failure handling. Keeping the
decision in one Rust implementation takes precedence over line count.

| Local artifact | Bytes | Gzip | SHA-256 |
| --- | ---: | ---: | --- |
| Candidate WASI broker | 349594 | 127062 | `21a5da6e0ed713e785a9aa362060d1e6ad8b8cb096aad4ca5d3547ab8c9622c9` |
| Candidate import-free broker | 330825 | — | `92a535205c32b41fe3c45026af77d825741c5f0c0640772d88fe6cac9ec92dd8` |
| Minified 1000 | 89544 | 30528 | `d2a8c3d66fa94fa285ad7730ac359abf3962eb53191c8a048388148dc0263b5e` |
| Minified 1800 | 129049 | 41557 | `9ffd402895b827e32825bca833901088f5870e47cf2c90d4e119aa35c2791e32` |
| Minified 17e0 | 170780 | 53172 | `46051586a0067272e52a7b7ab688ffdddb08ee094950fdbdf99099560b2767ab` |
| Minified 1fe0 | 210340 | 64739 | `b7d76b30570f9c25ad0fee4f68ccd13ee398a12eea415fcb05530a8630e4fce7` |

### Fresh-click intervals

The [dedicated diagnostic](../crates/wodget-ssr/tests/pre_stage6_browser/fresh_clicks.mjs)
uses an independent pair after the gate samples. It checks the
sequence and number of actor dispatches, broker input allocations,
steps and output length reads. A normal click still makes one actor
dispatch. The immediate profile calls the broker once and the staged
profile twice. Each profile has 100 first and 900 later clicks.
The clock readings and wrapper calls add overhead. The numbers are
means, sensitive to outliers and rounded to 0.01 µs.

| Interval, mean µs | First immediate | First staged | Later immediate | Later staged | Later change |
| --- | ---: | ---: | ---: | ---: | ---: |
| Before dispatch | 29.70 | 23.80 | 5.12 | 6.04 | 0.92 |
| Actor dispatch | 75.25 | 58.80 | 25.69 | 28.32 | 2.63 |
| Actor reply to broker input | 3.05 | 3.15 | 1.68 | 2.55 | 0.87 |
| First request and result metadata | 3.25 | 3.10 | 3.63 | 2.07 | -1.56 |
| Validate or prepare | 4.65 | 4.75 | 2.67 | 3.61 | 0.94 |
| Finish request and result metadata | 0.00 | 1.45 | 0.00 | 1.60 | 1.60 |
| Finish | 0.00 | 4.75 | 0.00 | 2.97 | 2.97 |
| Copy replies, apply, publish and return | 18.15 | 23.85 | 7.94 | 9.95 | 2.01 |
| Whole click | 134.05 | 123.65 | 46.74 | 57.11 | 10.37 |

The two broker steps together add 3.91 µs on later clicks in this
sample. The two request intervals together differ by 0.04 µs. They
include the calls that reserve input space and return output pointers
and lengths, plus writing the input. The immediate first request had
a median of zero and p95 of 5 µs at the available clock resolution.
Its 3.63 µs mean makes the 0.04 µs difference particularly sensitive
to rare slow samples. This gives no stable estimate of a crossing toll.

Both profiles call the same actor program. The change in actor time
alone illustrates why one run cannot identify a cause for every
difference. The staged path spent 5.72 µs between reading the first
reply length and starting the acknowledgement, then 4.23 µs after
reading the second reply length. The immediate path performs DOM
writes and publication together, so the table compares their sum.
On the separate uninstrumented page fresh click p95 was 100 → 105 µs
and p99 was 160 → 165 µs. Those passed in this run. The sustained
p99 change from 35 to 45 µs missed.

### Application corpus with nested admission

| Application | Cold gzip, bytes | Mount median, ms | Mount p95, ms | p95 change | Peak WASM, KiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| crm | 499848 → 519782 | 36.7 → 37.6 | 61.2 → 69.1 | **+12.91%** | 5696 → 5760 |
| crm-board | 415480 → 435553 | 22.7 → 26.1 | 44.3 → 40.6 | -8.35% | 576 → 576 |
| interactive-map | 416870 → 436944 | 22.2 → 22.0 | 41.4 → 40.5 | -2.17% | 768 → 768 |
| plan-review | 418481 → 436257 | 19.7 → 19.7 | 35.0 → 38.0 | +8.57% | 768 → 768 |
| ui-controls | 391873 → 409845 | 17.1 → 18.0 | 33.4 → 36.6 | +9.58% | 448 → 448 |
| canvas-board | 403050 → 423147 | 20.7 → 20.7 | 41.0 → 39.3 | -4.15% | 576 → 576 |
| viz-force-graph | 422019 → 442094 | 21.3 → 21.8 | 39.0 → 41.0 | +5.13% | 1024 → 1024 |

All seven compressed transfers and peak memory checks passed. Canvas
Board had only 55 whole bytes of headroom. CRM missed mount p95.
The UI Controls page needed a second attempt to open its local
wrapper before the first sample.

The compiler median and p95 checks passed for CSR and SSR. Startup p95
was 36.5 → 35.5 ms for CSR and 36.4 → 35.6 ms for strict SSR. Site
navigation to observed host readiness was 100.4 → 110.2 ms at p95.
That passed at +9.76%. Four of the six enforced cases passed.

### Stats read inside the setter

An additional assertion in `cdp_staged_reentrant_write` reproduced a
failure when a DOM setter called `getStats()` immediately after a
rejected nested click. Rust had already discarded the pending session.
The still-attached channel received `STALE` when requesting effect
counts. The setter threw before recording the frame count. Detach
the interrupted channel at the end of capture so the setter can
observe the last published frame. Keep the outer quarantine path
responsible for clearing the DOM after the setter unwinds.

With the fix the setter recorded frame 1 immediately before and
after nested input in all eight modes. The outer frame and drain
then completed or stopped as expected. All 17 selected compatibility
cases passed. The broker bytes are unchanged. All 12 reference
digests matched and the staged handwritten union is 5,915 lines.

| Mask | Raw bytes | Minified bytes | Gzip | Handwritten lines | Minified SHA-256 |
| --- | ---: | ---: | ---: | ---: | --- |
| 1000 | 170959 | 89552 | 30532 | 3994 | `4a375af5fdc3166a55350b8a6d4073b1539f2bca8f67b4e7ea4d3ebdbd8824a6` |
| 1800 | 250487 | 129058 | 41563 | 5910 | `76e0d94b4797a292a96bfca6d18e593a033c03cfa76f636e5c1b59f9cfe3a992` |
| 17e0 | 344286 | 170789 | 53181 | 8124 | `ee20b42b5d8ffac3ec74aa769f17c68f47fc4fbd7f1acd7f772407a60546c156` |
| 1fe0 | 423834 | 210349 | 64745 | 10040 | `a7c2d29fcd80ab4fa642704351e013f75c4500a4fbaa4f746f23968660f4a489` |

A ninth [setter case](../crates/wodget-ssr/tests/pre_stage6_browser/reentrant_write.mjs)
raised a nested click while the listener sampled cancelability. It
also passed with only the initial publication visible. The amended
shell passed all nine adapter and target checks, 45 focused compiler
cases, both artifact checks including all masks, formatting, strict
Clippy and the C1 registry check.

### Performance after detaching the interrupted channel

The same six enforced cases ran on the amended release pair. The seven
applications matched their trace checks and passed compressed transfer,
peak memory and mount p95. Canvas Board now has 48 whole bytes of
headroom. The prior CRM mount miss and this run's site navigation miss
are both relevant to the rollout decision.

| Application | Cold gzip, bytes | Mount median, ms | Mount p95, ms | p95 change | Peak WASM, KiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| crm | 499848 → 519782 | 37.7 → 39.0 | 56.0 → 59.2 | +5.71% | 5696 → 5760 |
| crm-board | 415480 → 435560 | 18.6 → 20.0 | 41.6 → 37.4 | -10.10% | 576 → 576 |
| interactive-map | 416870 → 436950 | 20.3 → 20.1 | 40.7 → 37.4 | -8.11% | 768 → 768 |
| plan-review | 418481 → 436265 | 20.0 → 18.8 | 37.3 → 33.5 | -10.19% | 768 → 768 |
| ui-controls | 391873 → 409852 | 17.1 → 16.5 | 34.6 → 30.7 | -11.27% | 448 → 448 |
| canvas-board | 403050 → 423154 | 20.0 → 19.9 | 40.7 → 40.3 | -0.98% | 576 → 576 |
| viz-force-graph | 422019 → 442099 | 21.5 → 20.7 | 39.7 → 40.0 | +0.76% | 1024 → 1024 |

| Other measures | Immediate | Staged | Result |
| --- | ---: | ---: | --- |
| CSR compile and attach median / p95, µs | 18260 / 20168 | 18313 / 19957 | Pass |
| SSR compile and attach median / p95, µs | 18354 / 20504 | 18442 / 20989 | Pass |
| CSR cold gzip bytes / startup p95 ms | 390794 / 36.9 | 408771 / 37.6 | Pass |
| SSR cold gzip bytes / startup p95 ms | 427232 / 37.5 | 442245 / 33.1 | Pass |
| Site cold gzip bytes / navigation p95 ms | 651589 / 102.9 | 666326 / 114.5 | Navigation **+11.27%** |
| Two actors mount p95 ms | 31.515 | 30.500 | Pass |
| Fresh click p95 / p99, µs | 105 / 210 | 115 / 210 | p95 **+9.52%** |
| Sustained click p95 / p99, µs | 15 / 35 | 15 / 40 | p99 **+14.29%** |

The separate diagnostic used the same export boundaries as before.

| Interval, mean µs | First immediate | First staged | Later immediate | Later staged | Later change |
| --- | ---: | ---: | ---: | ---: | ---: |
| Before dispatch | 23.60 | 23.70 | 4.51 | 5.29 | 0.78 |
| Actor dispatch | 66.65 | 53.10 | 25.42 | 25.51 | 0.09 |
| Actor reply to broker input | 3.00 | 3.35 | 1.69 | 2.01 | 0.32 |
| First request and result metadata | 2.45 | 2.85 | 1.63 | 1.71 | 0.08 |
| Validate or prepare | 5.20 | 4.75 | 2.46 | 3.12 | 0.66 |
| Finish request and result metadata | 0.00 | 1.40 | 0.00 | 1.41 | 1.41 |
| Finish | 0.00 | 3.45 | 0.00 | 2.64 | 2.64 |
| Copy replies, apply, publish and return | 16.50 | 23.85 | 10.03 | 9.39 | -0.64 |
| Whole click | 117.40 | 116.45 | 45.74 | 51.08 | 5.34 |

On the 900 later clicks per profile, the changes in broker steps
and request handling add up to 4.79 µs, compared with 3.95 µs before
the setter fix. Most of that interval is the additional acknowledgement
and its request. The acknowledgement alone executes for 2.64 and
2.97 µs respectively, including dispatch through the broker, checking
the ticket, committing the delta and writing the reply. This work is
distinct from the hot [constant export control](#click-cost-and-the-wasm-boundary).
The change in whole click means varies from 5.34 to 10.37 µs. The
measurements cannot assign a fraction of the p95 or p99 to any one
step or explain navigation time. Three of six enforced cases failed.
Keep the immediate default.

## Trusted provider results after `c5b7f9e`

The [trusted response contract](pre-stage-6c-dom-shell-spec.md#trusted-capability-failure-after-a-neutral-response)
separates refusal of an HTTP attempt from confirmation of the
provider's completion. The new wire regression initially failed
on a 403 response with no provider confirmation. The failure reply
reported a definitive outcome. Browser logic had compensated for
some missing and mismatched completions. Rust now requires a
matching provider result on a trusted neutral mutation, even when
the attempt itself was refused. An invalid completion also prevents
a new attempt or a late response from replacing the mismatch before
terminal failure. The message layout is unchanged.

The [staged trusted driver](../src/backends/wasm/dom_shell/assets/staged/trusted.mjs)
keeps deadline management, provider invocation, data snapshots, lazy
UTF-8 conversion and diagnostics. It reports attempt-specific facts
and no longer tracks mutation kind or infers uncertainty from a
pair of dispatch and refusal flags. A saved diagnostic survives a
provider catching a rejected fetch. The driver shares the data
check with the immediate and legacy versions. The immediate and
legacy drivers remain available for compatibility. Direct fetch
and confined WASM still have local error classification to review.

### Native, emitted and browser evidence

The candidate broker passed 116 native checks including 28 wire
cases, with one unrelated ignored case. The new tests distinguish
absent, correct, wrong-code and wrong-tag results, reject a repeated
match, and prevent a late response from clearing an earlier mismatch.
The existing two-attempt test still requires an unresolved mutation
when the approved refusal belongs to a different attempt.

The compiler passed 45 focused cases and both artifact checks
including all 8,192 isolated masks. The source inventory has 463
entries. All 12 reference digests matched. Formatting, strict
Clippy and the C1 registry check passed. No proof status changes.

| Mask | Raw bytes | Minified bytes | Gzip | Handwritten lines | Minified SHA-256 |
| --- | ---: | ---: | ---: | ---: | --- |
| 1000 | 170959 | 89552 | 30532 | 3994 | `4a375af5fdc3166a55350b8a6d4073b1539f2bca8f67b4e7ea4d3ebdbd8824a6` |
| 1800 | 250487 | 129058 | 41563 | 5910 | `76e0d94b4797a292a96bfca6d18e593a033c03cfa76f636e5c1b59f9cfe3a992` |
| 17e0 | 335832 | 168909 | 53046 | 7851 | `dc58c4302825ad2560eea9b0dd389014afb24e3a65e004e80bbf2bd77c857580` |
| 1fe0 | 415380 | 208459 | 64594 | 9767 | `3e6a388e5c3715efa490766ffc1e17f0f489cbdef36c423bfde46cff06639ee7` |

The minimal pair still has 5,915 distinct handwritten lines across
CSR and SSR. Both rich masks lose 273 handwritten lines. The staged
WASI broker is 349,660 bytes, 127,087 gzip, SHA-256
`28ca7220372d3038b1e2183b7513fea7de18f0723633839faae5d77819256b48`.
The import-free build is 330,887 bytes, SHA-256
`5d2364685daf6a4f3082f7376458d801ede20323fbfeb252b6b10744b018532c`.
The broker adds 25 gzip bytes. The rich CSR and SSR scripts save
135 and 151 gzip bytes respectively.

All 17 selected Chromium cases and nine selected adapter and target
cases passed. The [transport fixture](../crates/wodget-ssr/tests/pre_stage6_browser/transport.mjs)
covers 20 synthetic configurations and checks deadlines, dispatch
counts, actor outcomes, isolation faults and retained handles.
The new scenarios have the following observed results.

| Trusted provider behavior | Physical saves | Reported error |
| --- | ---: | --- |
| Catches a local denial and returns success | 0 | `denied` |
| Throws the matching code after a refusal | 1 | `denied` |
| Throws without a code after a refusal | 1 | `unknown_completion` |
| Returns a different code after a refusal | 1 | `unknown_completion` |
| Reports success after a refusal | 1 | `unknown_completion` |
| Catches a second denied request after the first mutation | 1 | `unknown_completion` |

### Trusted driver performance and setup recovery

The six enforced cases ran with the same local actor as before.
Compilation and site navigation passed. The application case
stopped before Canvas Board could start. Fresh and sustained
interaction and CSR startup exceeded their limits. A Rust compiler
process was also active during part of the run. The times cannot
establish how much that affected either profile.

| Measurement | Immediate | Staged | Result |
| --- | ---: | ---: | --- |
| CSR compile and attach median / p95, µs | 28229 / 39339 | 28985 / 36538 | Pass |
| SSR compile and attach median / p95, µs | 33054 / 47423 | 32912 / 43245 | Pass |
| CSR cold gzip bytes / startup p95 ms | 390794 / 42.5 | 408800 / 66.8 | Startup **+57.18%** |
| SSR cold gzip bytes / startup p95 ms | 427232 / 36.8 | 442107 / 38.5 | Pass |
| Site cold gzip bytes / navigation p95 ms | 651589 / 145.5 | 666407 / 155.8 | Pass |
| Two actors mount p95 ms | 29.42 | 31.10 | Pass |
| Fresh click p95 / p99, µs | 100 / 205 | 120 / 190 | p95 **+20.00%** |
| Sustained click p95 / p99, µs | 30 / 80 | 35 / 95 | **+16.67% / +18.75%** |

On the incomplete application run the first four application mount
checks passed. UI Controls missed with p95 30.7 → 33.9 ms (+10.42%).
Both attempts to open the next blank setup document stayed on
`about:blank`. No Canvas Board or force graph samples were collected
in that run. The harness now permits a second attempt only on a
completed `about:blank` with no main element. It drops that browser,
opens a clean profile and explicitly navigates to the exact expected
local wrapper. No application code runs in the wrapper before the
driver starts the samples. This path never retries a timing sample.

Only the incomplete application case was repeated. Each row below
covers 100 alternating pairs from that full run. All trace, memory,
transfer and mount checks passed. Canvas Board has just 19 whole
bytes left at the 5% cold transfer gate.

| Application | Cold gzip, bytes | Mount median, ms | Mount p95, ms | p95 change | Peak WASM, KiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| crm | 499848 → 519689 | 37.1 → 36.0 | 68.3 → 59.4 | -13.03% | 5696 → 5760 |
| crm-board | 415480 → 435431 | 19.1 → 20.5 | 38.5 → 40.4 | +4.94% | 576 → 576 |
| interactive-map | 416870 → 436820 | 24.0 → 23.1 | 46.8 → 43.4 | -7.26% | 768 → 768 |
| plan-review | 418481 → 436167 | 19.3 → 19.2 | 40.3 → 38.7 | -3.97% | 768 → 768 |
| ui-controls | 391873 → 409879 | 20.9 → 20.3 | 32.8 → 34.7 | +5.79% | 448 → 448 |
| canvas-board | 403050 → 423183 | 21.8 → 21.2 | 40.7 → 38.4 | -5.65% | 576 → 576 |
| viz-force-graph | 422019 → 441970 | 23.4 → 21.0 | 41.6 → 42.2 | +1.44% | 1024 → 1024 |

The final harness also passed a separate forced blank recovery test
and a normal wrapper check using `cdp_staged_boundary_cost`. The hot
control medians were 3.7 ns for a constant export, 4.7 ns for the
output length and 78.2 ns for a count observation. The strengthened
transport assertions check the exact number and code of errors for
every mode. Both the transport and stream cases passed again.
Keep the earlier timing misses open and retain the immediate default.

## Direct and confined transport after `700f384`

The staged [direct driver](../src/backends/wasm/dom_shell/assets/staged/direct.mjs)
and [confined driver](../src/backends/wasm/dom_shell/assets/staged/confined.mjs)
now share the [dispatch and return path](../src/backends/wasm/dom_shell/assets/staged/one_shot.mjs).
The Rust broker tracks outstanding attempts and decides when a
diagnostic on failure must become `unknown_completion`. The compiler
projects the plain HTTP refusal map from the same Rust function used
in the broker. The JS drivers no longer keep shadow mutation, sent or
refusal flags. The module audit checks this separation, including the
absence of the immediate failure classifier on the staged path.

Buffered responses and confined streams share a browser packet
reader. It checks liveness after each read, cancels any unread
reader on early exit and releases its lock. The confined driver
still counts and slices physical chunks and resumes the synchronous
ABI. It checks for unread data after capability EOF and requires
exactly one item for a single-result chunk interface. Direct actor
streams use the existing Rust incremental decoder. These distinct
host obligations remain in the [asset map](../src/backends/wasm/dom_shell/ASSETS.md).

### Ordering regression and coverage

Before the refactor, 35 modes in the extended transport fixture
passed on the previous drivers. The first shared dispatch version
passed those cases and the paired stream fixture, but failed the CRM
application comparison. Both profiles issued the same two POSTs.
At mount resolution the immediate profile had published 27 frames,
849 patches and 1,092 text characters. The candidate had published
25 frames, 847 patches and 1,065 characters. An async wrapper around
the already resolved transport promise deferred both HTTP 503
deliveries. The corrected helpers return the original promises and
handle plain HTTP failure in the dispatch continuation. The comparison
still samples at mount resolution, with no extra wait.

In that discarded run, the compiler, site and startup gates passed.
Fresh p95 / p99 went from 80 / 140 to 90 / 160 µs and sustained
p95 / p99 from 15 / 45 to 20 / 55 µs. All four interaction gates
missed. The application comparison stopped on the first CRM pair.
The first legacy cache check also caught two missing immediate
helpers after extraction. Restoring those imports required no change
to a pinned reference or expected hash.

The corrected [transport fixture](../crates/wodget-ssr/tests/pre_stage6_browser/transport.mjs)
checks 39 modes. An immediately available 503 must already report
`unavailable` at mount, without polling or an active deadline. On
wire routes, a nonempty payload for an empty-body rule yielded
`protocol` for a declared negative and `unknown_completion` for an
applied write. An unmatched wire status also remained uncertain.
For confined WASM the actual 403 result was `forbidden` on a matching
rule. An incompatible failure code or a header limit failure before
neutral evaluation left the write uncertain. The
[stream fixture](../crates/wodget-ssr/tests/pre_stage6_browser/transport_stream.mjs)
checks seven cases twice, once through direct NDJSON and once through
a real gateway WASM instance. It covers split UTF-8, malformed data,
cancellation after one item, neutral success and rejected headers,
chunk exhaustion and item exhaustion. Both fixtures check for retained
effect mappings and actor faults.

### Corrected artifacts

| Mask | Raw bytes | Minified bytes | Gzip | Handwritten lines | Minified SHA-256 |
| --- | ---: | ---: | ---: | ---: | --- |
| 1000 | 170959 | 89552 | 30532 | 3994 | `4a375af5fdc3166a55350b8a6d4073b1539f2bca8f67b4e7ea4d3ebdbd8824a6` |
| 1800 | 250487 | 129058 | 41563 | 5910 | `76e0d94b4797a292a96bfca6d18e593a033c03cfa76f636e5c1b59f9cfe3a992` |
| 17e0 | 304297 | 156824 | 51022 | 7052 | `6e1f34e0b3c33c87e5a0ecf7b911fe992cf1b01413d1b096758adc3dc0ae4f02` |
| 1fe0 | 383845 | 196370 | 62490 | 8968 | `9e44282755935f11144f6cba0de8b8b650d1f5ddc377234147c481e1031d8df1` |

The minimum CSR and SSR masks do not include the drivers. Their union
remains 5,915 handwritten lines. Each network-enabled mask above
loses 799 lines after the ordering fix, saving 2,024 and 2,104
gzip bytes respectively. This count includes the projected status
table line. The legacy and immediate code remains available until
promotion. All 12 reference digests match.

The WASI broker is 349,660 bytes, 127,089 gzip, SHA-256
`0837c6d88865eff9b0bdd3c660e9226fe3fd7067faa9b8006d18d4e3e10225b6`.
The import-free build is 330,891 bytes, SHA-256
`b8abd150f11aaf8271709a9e21a322e1f2dbe018f25b9d9e993cc67219ab0cee`.

The broker's native tests and strict lint passed. The shell passed
45 focused tests, the mask and cache audit across 8,192 combinations,
17 selected Chromium tests and nine target and adapter compatibility
tests. The source inventory contains 477 pins. Formatting, strict
workspace and SSR harness lint and the C1 registry passed.

### Enforced performance after the ordering fix

Four of six test groups passed. Each application completed 100
alternating pairs with matching node counts, text lengths, requests,
frame and patch counts and loaded adapters. CRM returned to 27 frames,
849 patches and 1,092 text characters in the first pair. All cold
transfer and WASM memory checks passed. The remaining Canvas Board
transfer margin is 19 whole bytes.

| Application | Cold gzip, bytes | Mount median, ms | Mount p95, ms | p95 change | Peak WASM, KiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| crm | 499848 → 517690 | 34.5 → 35.3 | 53.2 → 55.7 | +4.70% | 5696 → 5760 |
| crm-board | 415480 → 433476 | 18.1 → 17.8 | 37.8 → 34.9 | -7.67% | 576 → 576 |
| interactive-map | 416870 → 434865 | 19.3 → 18.5 | 37.6 → 39.5 | +5.05% | 768 → 768 |
| plan-review | 418481 → 434203 | 16.8 → 18.3 | 32.9 → 33.5 | +1.82% | 768 → 768 |
| ui-controls | 391873 → 409879 | 15.8 → 15.6 | 31.3 → 31.2 | -0.32% | 448 → 448 |
| canvas-board | 403050 → 423183 | 19.3 → 18.9 | 41.7 → 40.8 | -2.16% | 576 → 576 |
| viz-force-graph | 422019 → 440015 | 19.8 → 20.1 | 34.2 → 39.8 | **+16.37%** | 1024 → 1024 |

| Measurement | Immediate | Staged | Gate |
| --- | ---: | ---: | --- |
| CSR compile and attach median / p95, µs | 14251 / 16767 | 14192 / 16275 | Pass |
| SSR compile and attach median / p95, µs | 16802 / 18020 | 16896 / 18011 | Pass |
| CSR cold gzip bytes / startup p95 ms | 390794 / 37.9 | 408799 / 38.2 | Pass |
| SSR cold gzip bytes / startup p95 ms | 427232 / 37.2 | 440080 / 38.5 | Pass |
| Site cold gzip bytes / navigation p95 ms | 651858 / 79.6 | 665815 / 82.9 | Pass |
| Two actors mount p95 ms | 31.61 | 29.23 | Pass |
| Fresh click p95 / p99, µs | 110 / 210 | 125 / 215 | p95 **+13.64%** |
| Sustained click p95 / p99, µs | 15 / 30 | 15 / 30 | Pass |

Force graph mount p95 and fresh click p95 still block promotion.
The click fixture does not include these network drivers. A sustained
pass on this run does not resolve the earlier tail misses. Keep the
immediate default.

## Ticket and reply decoding after `27b8443`

The staged broker bounds the binding and ticket before decoding their
fields. A frame ends in exactly seven little-endian counters. Native
tests mutate each ticket byte and check every length around the counter
trailer. The browser consumes the response tag on the same checked
snapshot as the payload. The
[fixture](../crates/wodget-ssr/tests/pre_stage6_browser/frame_fixture.mjs)
checks changes of tag at equal length, output relocation, memory growth,
nested observations and stale responses. The browser still snapshots a
complete reply and acknowledges each batch once.

### Controls and diagnostic measurements

Using the same paired browser fixture with `WODGET_PROFILE_FRESH=1`,
the uninstrumented page gave the following results in µs. Each row is
a separate run. The columns compare the frozen immediate build to the
candidate of that row.

| Staged change | Fresh p95 | Fresh p99 | Sustained p95 | Sustained p99 |
| --- | ---: | ---: | ---: | ---: |
| Starting revision | 95 → 105 | 180 → 200 | 15 → 20 | 40 → 40 |
| Bounded ticket decoding | 95 → 105 | 215 → 220 | 15 → 15 | 30 → 30 |
| Plus counter decoding and grouped output | 85 → 105 | 150 → 180 | 15 → 20 | 35 → 35 |
| Plus tagged browser snapshot | 100 → 115 | 185 → 230 | 15 → 15 | 30 → 30 |

All four missed the fresh p95 threshold. On the separate instrumented
page for the last row, later clicks averaged 34.16 → 43.87 µs. The
staged acknowledgement request averaged 1.27 µs, the step 1.85 µs and
the remaining publication interval 3.46 µs. The immediate path also
does publication work, grouped differently. These are mean intervals,
so they cannot establish which component caused an individual tail
sample. The [constant export control](#click-cost-and-the-wasm-boundary)
isolates a much smaller cost. Retain the explicit checks and snapshot
lifetime without assuming a performance win.

### Artifacts and compatibility

| Mask | Raw bytes | Minified bytes | Gzip | Handwritten lines | Minified SHA-256 |
| --- | ---: | ---: | ---: | ---: | --- |
| 1000 | 171087 | 89595 | 30513 | 3998 | `1e9a705267d8e8024085863cb8778562c242d4fef98a1e7d2719b34777d0495b` |
| 1800 | 250585 | 129118 | 41534 | 5914 | `8bc018a8d823f2bbff9fa236bde527e8438185c5ba36d4f77d6360bfb5e71c1a` |
| 17e0 | 304413 | 156868 | 50988 | 7056 | `ed42190a23e8d48a76e9665589549d4b13265fbbae7fdbf21fcbfcf1e4e81dca` |
| 1fe0 | 383931 | 196427 | 62466 | 8972 | `966bdfba0641cf99739e4b94eb8d4bf67e943faaa6cb50a0c8a9011817bb4237` |

The minimal CSR and SSR union is 5,919 handwritten lines. The compiler
adds 3,074 generated bytes per mask. All 12 reference digests match.
The staged WASI build is 349,472 bytes, 127,005 gzip, SHA-256
`7927c106339a888789b1ec48f34fe3ac9f8767ee0839bedfe8cfd141ee1e7671`.
The import-free build is 330,703 bytes, SHA-256
`b4d7719bef8cf7aa89a9438fb65b7353f0a0156e745629f3843e6911856ed85f`.

Each of three builds passed seven adapter and two target Chromium cases.
The first was staged. The other two were immediate rebuilds with
compressed relocations (278,412 bytes, 97,400 gzip,
`25af5e015db77428c505fb154e514ebb3feee45ddf43ad28dbe64e853b008671`)
and ordinary linking (304,354 bytes, 99,325 gzip,
`54251f48a284bd6e9aeb52aff547c00a3ec253a25caa62f6b78576960d726512`).
The paired timing reference remains the frozen 313,752-byte broker
`577f25691c8145cf871467e20c64f99715073d01f7d7a94b5380f577967d1a9f`.

The native broker suite passed 117 tests. The emitter passed 45 focused
tests and two mask and cache audits. Chromium passed 18 selected host
cases. The default suite initially exposed two stale test fixtures.
The staged rollback stub now includes the required registration export.
The source check covers the four shared staged settlement sites and the
immediate driver paths separately. The rerun of `pre_stage6_dom_freeze`,
`wasm_parity`, `wasm_serve` and `wasm_target` passed 72 non-ignored
tests. Formatting, strict lint in all three crates and registry checks
passed. Twelve of the 477 scoped source pins changed.

### Enforced paired checks

Using `WODGET_ENFORCE_6C_GATES=1`, run the SSR harness with
`--features candidate-host --test pre_stage6_browser -- --ignored`,
the nine filters `paired_applications`, `paired_startup`, `paired_site`,
`paired_compilation`, `cdp_staged_measure_mounted`, `cdp_staged_sustained`,
`cdp_staged_large_updates`, `cdp_staged_scale` and `paired_click_paint`,
and `--test-threads=1 --nocapture`. Columns show immediate → staged.

| Application | Cold gzip, bytes | Mount median, ms | Mount p95, ms | p95 change | Peak WASM, KiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| crm | 499848 → 517621 | 33.4 → 33.7 | 48.4 → 51.0 | +5.37% | 5696 → 5760 |
| crm-board | 415480 → 433405 | 17.7 → 19.3 | 39.0 → 42.5 | +8.97% | 576 → 576 |
| interactive-map | 416870 → 434797 | 20.3 → 19.1 | 41.7 → 30.6 | -26.62% | 768 → 768 |
| plan-review | 418481 → 434130 | 16.8 → 17.7 | 32.5 → 31.0 | -4.62% | 768 → 768 |
| ui-controls | 391873 → 409809 | 16.5 → 15.6 | 32.0 → 29.9 | -6.56% | 448 → 448 |
| canvas-board | 403050 → 423097 | 19.3 → 18.8 | 33.4 → 41.8 | **+25.15%** | 576 → 576 |
| viz-force-graph | 422019 → 439946 | 20.2 → 20.3 | 42.1 → 40.6 | -3.56% | 1024 → 1024 |

Each application completed 100 pairs. Canvas Board had 105 whole
bytes left under the cold transfer threshold. Its median mount time
fell while p95 rose by 8.4 ms. Force graph, which missed in the
preceding run, passed here.

| Update | Median, ms | p95, ms | p99, ms | Peak WASM, KiB |
| --- | ---: | ---: | ---: | ---: |
| Grid 1,000 | 3.010 → 2.960 | 4.245 → 3.780 | 5.595 → 4.250 | 2624 → 2752 |
| List 100 | 1.205 → 1.270 | **1.745 → 2.580** | **2.370 → 4.040** | 640 → 640 |
| List 500 | 5.495 → 5.645 | **7.090 → 7.755** | **8.675 → 9.935** | 1600 → 1664 |
| List 2,000 | 22.690 → 22.990 | 26.545 → 26.640 | 31.055 → 29.365 | 5312 → 5568 |

Each list sample times three clicks together, inserting, reversing and
removing. The grid times one click. At 2,000 rows both interaction
thresholds passed. The misses on the two smaller lists do not scale
in proportion to list length.

| Actors | Mount p95, ms | Click median, µs | Click p95, µs | Click p99, µs |
| --- | ---: | ---: | ---: | ---: |
| 1 | 31.940 → 31.405 | 30 → 35 | **85 → 95** | 170 → 145 |
| 2 | 30.300 → 30.525 | 30 → 35 | **90 → 100** | 165 → 180 |
| 8 | 31.305 → 29.625 | 25 → 35 | **80 → 95** | **115 → 145** |
| 32 | 55.570 → 55.735 | 25 → 30 | **90 → 95** | 140 → 125 |
| 64 | 102.015 → 102.820 | 25 → 30 | **95 → 110** | **115 → 140** |
| 32 with dense relay | 58.985 → 62.605 | 695 → 490 | 1060 → 845 | 1565 → 1150 |

The two-actor fixture dispatches to one actor and checks both buttons.
The other sparse rows leave siblings unchanged. All five missed p95,
by 5–15 µs, without a monotone increase with actor count. With a
delivery to every actor in the dense configuration, the p95 savings
were 215 µs. The staged path can recover the per-turn cost on work
with many deliveries.

| Measurement | Immediate | Staged | Gate |
| --- | ---: | ---: | --- |
| 100,000 clicks, p95 / p99 µs | 15 / 35 | 20 / 35 | p95 **+33.33%** |
| Click to first Paint end, p95 / p99 µs | 948 / 1050 | 1030 / 1156 | **+8.65% / +10.10%** |
| CSR compile and attach median / p95, µs | 14252 / 16198 | 14344 / 15712 | Pass |
| SSR compile and attach median / p95, µs | 16858 / 18212 | 16900 / 18714 | Pass |
| CSR cold gzip bytes / startup p95 ms | 390794 / 38.2 | 408729 / 37.8 | Pass |
| SSR cold gzip bytes / startup p95 ms | 427232 / 37.9 | 439999 / 36.7 | Pass |
| Site cold gzip bytes / navigation p95 ms | 651589 / 78.4 | 665727 / 86.1 | Pass |

Across 100,000 clicks the mean rose from 12.01 to 12.60 µs and the
median remained 10 µs. The p95 miss is one 5 µs clock increment. The
separate 1,000-click renderer trace also missed both thresholds. It
includes work between the event and the first main-thread paint ending
in that frame. It does not measure display presentation.

Three groups passed and six failed. All measured cold byte and peak
memory checks passed. The application, list, fresh, actor scaling,
sustained and renderer failures keep the candidate off by default.

### Where time went in slow clicks

Run `cdp_staged_boundary_cost` and `cdp_staged_click_phases` separately
from the gates. The former measured hot median calls of 3.70 ns for
version, 4.60 ns for output length and 82.10 ns for a complete count
observation. The latter uses a
[diagnostic page](../crates/wodget-ssr/tests/pre_stage6_browser/fresh_clicks.mjs)
to time existing calls. It checks that every click invokes the actor
once and the broker once for immediate and twice for staged. Both
diagnostics passed. The performance fixtures were moved to standalone
files after the enforced run.

Each profile ranks its own 1,000 complete samples by duration, then
averages the intervals in each band in µs. First counts the samples
that immediately follow mount or list seeding. Input includes handoff
to the broker. Prepare includes validation and request handling.
Apply includes reading replies, DOM execution and publication. Finish
includes submitting the acknowledgement, broker commit and fetching
reply metadata. For lists each sample sums three measured clicks and
excludes the diagnostic work in between.

| Fixture | Profile | Ranks | First | Input | Actor | Prepare | Apply | Finish | Total |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| counter | Immediate | 1-900 | 59 | 5.72 | 20.74 | 3.46 | 5.70 | 0.00 | 35.62 |
| counter | Immediate | 901-950 | 18 | 17.70 | 53.60 | 7.30 | 15.50 | 0.00 | 94.10 |
| counter | Immediate | 951-990 | 16 | 28.88 | 77.87 | 11.00 | 28.25 | 0.00 | 146.00 |
| counter | Immediate | 991-1000 | 7 | 83.50 | 224.50 | 15.50 | 61.50 | 0.00 | 385.00 |
| counter | Staged | 1-900 | 63 | 6.24 | 21.71 | 4.09 | 7.22 | 2.96 | 42.22 |
| counter | Staged | 901-950 | 11 | 16.90 | 48.40 | 9.10 | 20.50 | 7.80 | 102.70 |
| counter | Staged | 951-990 | 21 | 30.13 | 74.37 | 11.50 | 27.12 | 7.50 | 150.63 |
| counter | Staged | 991-1000 | 5 | 68.00 | 95.50 | 24.50 | 43.00 | 11.50 | 242.50 |
| list100 | Immediate | 1-900 | 83 | 25.79 | 972.17 | 105.96 | 140.86 | 0.00 | 1244.77 |
| list100 | Immediate | 901-950 | 7 | 57.30 | 1580.70 | 180.30 | 256.60 | 0.00 | 2074.90 |
| list100 | Immediate | 951-990 | 4 | 65.88 | 2483.12 | 276.50 | 354.87 | 0.00 | 3180.37 |
| list100 | Immediate | 991-1000 | 6 | 111.50 | 3103.50 | 399.50 | 469.00 | 0.00 | 4083.50 |
| list100 | Staged | 1-900 | 81 | 27.84 | 970.77 | 87.02 | 182.91 | 28.95 | 1297.48 |
| list100 | Staged | 901-950 | 10 | 81.10 | 1449.80 | 134.80 | 300.30 | 47.70 | 2013.70 |
| list100 | Staged | 951-990 | 8 | 63.63 | 2048.13 | 205.12 | 409.87 | 68.88 | 2795.62 |
| list100 | Staged | 991-1000 | 1 | 73.50 | 2848.50 | 284.00 | 484.00 | 90.00 | 3780.00 |

In the first 900 counter samples by rank the staged mean increased by
6.60 µs, including 2.96 µs for Finish. Around the p95 boundary, ranks
901–950, Finish took 7.80 µs. The actor dominated elapsed time in both
profiles. On the list, the first 900 samples averaged an additional
52.71 µs, with Apply up 42.05 µs and Finish adding 28.95 µs, partially
offset by 18.94 µs saved preparing. In the slower list bands the
instrumented staged runs were faster. Those bands include different
clicks, and the diagnostic adds wrappers. They cannot identify the
cause of the independent list gate misses or clear them.

The next performance experiments should separate reply consumption
from live DOM mutations and measure the cost of a smaller success
reply. Preserve the pending ticket, failed-prefix handling and the
requirement that publication follows acknowledgement.

## Confined stream credits and a single CSR protocol after `90cd4f6`

The direct and confined live streams now use the same browser reader.
Rust charges staging, aggregate body bytes, individual slices and
decoded items for both. A confined packet reports a four-byte length,
so its payload travels directly to the capability. A decoded item
requires a credit before delivery and consumes that credit once.
Browser EOF and decoder completion may arrive in either order. A
remaining slice, subsequent nonempty packet or outstanding credit
prevents successful completion. The browser still measures headers,
runs the synchronous decoder, cancels and releases the reader and
reports actual lengths and outcomes. Buffered reads, including trusted
provider requests, retain browser-side packet checks.

The wire test for stream headers initially expected an immediate
confined delivery after an approved response. Its updated negative
case requires denial at that point and again after packet admission.
Only the subsequent item report permits the delivery. Additional native
cases check both EOF orders, oversize and malformed observations,
duplicate and missing credits, early completion, terminal errors and
storage release. All 120 non-ignored broker tests and strict lint
passed.

The timer recording fixture now binds the same profile 2 as isolated
CSR and reads the full success response. It sees handle 1 for local
timer 42. The broker rejects retired profile 1 before binding. The
independent golden checks all seven counters, the two hook deltas,
flags, totals and the issued timer handle. Unregistered work still
fails before a DOM write. The supported live profiles 2–4 retain their
layouts. Use a matched shell and broker for the new confined phases.

### Build sizes

Adding the credits brought the WASI broker to 349,738 bytes and
127,152 gzip. Removing the duplicate fixture protocol brought it to
349,260 bytes and 126,946 gzip. An initial compatibility invocation
selected the staged shell with the frozen immediate binary. Packaging
rejected the missing host ABI export. With the staged binary explicitly
selected, Pass 5 #2c detected that an early decoder end followed by an
empty packet and trailing bytes produced a generic protocol error.
Rust now returns a distinct unread-input stop code for a trailing slice
or later nonempty packet. The browser maps this to the established
error message. The integration check still requires that message.

The corrected WASI broker is 349,280 bytes and 126,945 gzip, 60
compressed bytes below the previous revision. SHA-256 is
`1cd9105f788bc408dbb13c8562fb66b4e2783198bd5962cbc7570c06aa288b9c`.
The import-free build is 330,515 bytes and 119,233 gzip, SHA-256
`688754bb84430b4f68f75b173ddcad99aad91c8e78cff7a70664e3f664879355`.

| Mask | Raw bytes | Minified bytes | Gzip | Handwritten lines | Minified SHA-256 |
| --- | ---: | ---: | ---: | ---: | --- |
| 1000 | 171085 | 89589 | 30511 | 3998 | `3cfd4fb9ffeae77639b15b420a7534cd7698324fc600e9a853aa4f39840f1615` |
| 1800 | 250583 | 129112 | 41532 | 5914 | `fd32235ad36d690f6ea12b4cff3af44a4eb5423cfe28d095540969b979c78813` |
| 17e0 | 303866 | 156408 | 50959 | 7046 | `cde5dbc19e4ea0b3f589e95ce4e70a4d8232e5b312dcf5516a25c36d89170b0b` |
| 1fe0 | 383384 | 195966 | 62420 | 8962 | `86f727c93fc6e1981fd3a560d112ad2e6547b57222a1aa136d9e6c2012444011` |

The minimal union remains 5,919 handwritten lines plus 3,074 generated
bytes per mask. Each network-enabled mask above loses 10 handwritten
lines. All 12 reference digests match. The source inventory changed
15 of 477 pins. Raw and compressed sizes are artifact measurements.
They do not establish an application startup or interaction result.

### Browser evidence

With `WODGET_TEST_STAGED_HOST=1` and `WODGET_BROKER_WASM` pointing
at the corrected WASI build, all seven adapter cases and both
`wasm_target` Chromium cases passed. The SSR harness separately passed
18 selected browser tests, including all 39 transport modes and
22 stream modes. The stream harness applies the same eleven cases to
direct and confined execution. The four new cases cover an empty
packet exhausting the chunk allowance, a native staging violation, a
partially admitted two-slice packet and the same packet with sufficient
credit. The partial case publishes exactly one item. Both it and the
staging violation cancel an open reader once. All cases finish with
zero active or terminal effect mappings and zero isolated actor faults.

The compiler passed 45 focused tests and both mask and cache audits.
This change keeps immediate packaging and the reference catalog intact.
The earlier latency misses remain open.

### Click controls with the unified CSR protocol

On the corrected build, formatting, strict workspace, broker and SSR
harness lint and the registry passed. Run the two click filters
`cdp_staged_measure_mounted` and `cdp_staged_sustained` with
`WODGET_ENFORCE_6C_GATES=1` and `WODGET_CALIBRATE_6C=1`. The controls
use separate module aliases for identical code after the main sample.

| Comparison | Mount p95, ms | Click median, µs | Click p95, µs | Click p99, µs |
| --- | ---: | ---: | ---: | ---: |
| Immediate → staged | 31.185 → 31.855 | 30 → 35 | **95 → 115** | **175 → 225** |
| Immediate → immediate | 32.770 → 34.620 | 25 → 25 | 75 → 70 | 140 → 115 |
| Staged → staged | 33.975 → 32.895 | 25 → 25 | 80 → 80 | 125 → 170 |

In the main sample the first click per mount had p95 of 175 → 210 µs.
Later clicks had p95 of 75 → 100 µs. The p99 variation between two
copies of the same staged code was 45 µs, close to the 50 µs main
difference. The p95 gap was larger than either control gap. These
controls provide scale for the variation, without correcting or
overriding any gate.

For 100,000 sustained clicks the median, p95 and p99 tied at 10, 15
and 30 µs. Mean time rose from 10.48 to 11.16 µs. Each profile reached
100,002 frames, 640 KiB peak WASM and zero live mappings. The sustained
group passed and the fresh group missed both tails. Keep the immediate
default and the prior application and rendering misses open.

## Read aggregate counters on demand after `8be7133`

### Publication and cancellation

Rust still computes all four aggregate totals at Finish. Transfer them
on the existing effect-count read and on final teardown. For a live
turn with no relay cursor or resource commands the Finish reply shrank
from 93 to 61 bytes including its header. The read reply grew from 16
to 48 bytes. Neither operation adds a broker call. The change trades
32 bytes per frame for 32 bytes per stats query and one final snapshot.
A client polling after every frame should expect no transfer saving.

The first browser run exposed five failures in the strict release path.
Confirmation still expected a four-byte count body. All callers now use
the same exact-length reader. Another test read stats synchronously
from an abort listener. It saw frame 2 during cancellation and frame 3
when the handler returned. This was a real ordering difference. The
shell now publishes the frame and unlinks every cancelled handle before
calling abort. Hook arguments are captured before reentry. Both direct
and confined cancellation checks passed after the change.

### Diagnostic before the cancellation fix

For the faster 900 of 1,000 counter samples by rank, the mean rose from
33.64 to 42.90 µs, including 3.14 µs for Finish. The remaining 6.12 µs
spans input (+1.01), actor (+1.94), Prepare (+1.24) and browser execution
and publication (+1.93). These are instrumented bands over independent
samples. They include warmup and code outside WASM. The paired fresh
counter p95/p99 rose from 80/120 to 90/160 µs. An immediate vs immediate
control recorded 85/160 and 85/170 µs. Sustained p95/p99 went from
15/35 to 20/35 µs. These runs provide no evidence that reducing the
reply by 32 bytes closed the latency gap.

### Artifacts after the cancellation fix

The candidate WASI broker is 349,088 bytes (126,849 gzip),
SHA-256 `346f583af03f977afe8a6f842683b7427973a038ce7d55793b669d9f1264977c`.
The import-free build is 330,315 bytes (119,121 gzip),
SHA-256 `d12079bdc0f85c9eed061d43a61fe1d030324f19ef63e1e11adccdf0f54fee48`.
All 12 immediate reference digests matched. Nine of 477 inventory pins
changed. The minimal union contains 5,928 handwritten lines.

| Mask | Raw bytes | Minified bytes | Gzip | Handwritten lines | Minified SHA-256 |
| --- | ---: | ---: | ---: | ---: | --- |
| 1000 | 171581 | 89869 | 30619 | 4010 | `e06304ac1baae517a7af3741f11f6b16877a97b5413376612ea33c40e2cd2138` |
| 1800 | 251024 | 129368 | 41606 | 5923 | `ed86a4dc9a7f795e935a72d83b81beb443f37b4c4d9c10cfa4d8c80e975ae370` |
| 17e0 | 304362 | 156687 | 51080 | 7058 | `ae1990545ee764eb821e46b3a71b74929c49cac9b6c211ebe1c9105e79c39cd4` |
| 1fe0 | 383825 | 196222 | 62508 | 8971 | `99cd2f0de2f27899506ee50d0943906790d673021f9b78452e81dc6aa6040f2c` |

The hot controls on this build took 3.80 ns for the version export,
6.30 ns for output length and 85.40 ns for a full count observation
(medians). Each measures a tight loop with the same initialized
instance. The extra acknowledgement also validates the pending ticket,
publishes state and hands the result back to browser code. The control
costs cannot be substituted for its cost on a real click.

### What the boundary contributes

The same diagnostic can select by turn instead of ranking by duration.
These means cover all 900 clicks after the first click on each of 100
fresh mounts. The acknowledgement adds 3.60 µs of the observed 10.73 µs
difference. Only 2.24 µs lies inside the Finish export interval. The
1.36 µs includes input buffer acquisition, encoding, export wrappers and
reading output metadata. Apply and publication include the reply copy,
decoding and JS work. Clock reads and instrumentation add overhead.

| Interval in µs | Immediate | Staged |
| --- | ---: | ---: |
| Input and handoff | 5.43 | 6.56 |
| Actor | 21.26 | 23.77 |
| Prepare IO | 1.16 | 1.67 |
| Prepare export | 2.33 | 3.24 |
| Apply and publication | 5.92 | 7.98 |
| Finish IO | 0 | 1.36 |
| Finish export | 0 | 2.24 |
| Whole click | 36.10 | 46.83 |

The actor binary is identical. The 2.51 µs difference there is a reason
to avoid attributing every change to the new broker. Dropping Finish
would also drop the point where a failed DOM write prevents publication.
Keep the acknowledgement when comparing implementations.

### Compatibility checks

All 120 selected native broker tests, 45 compiler tests and two
artifact audits passed, including parity across 8,192 masks. The 19
selected Chromium cases passed. With the matched WASI broker, all
seven adapter and two target browser tests also passed. The snapshot
fixtures exercise a pending write, an issued delivery, reset and wide
counters, a stale read, synchronous abort, interrupted input and
disposal without an earlier stats query.

### Enforced paired gates after the publication fix

Ran the same nine groups with `WODGET_ENFORCE_6C_GATES=1`, the local
6B reference, the candidate broker above and one test thread. All
seven applications passed in this sample. Canvas Board remained about
185 bytes below its cold transfer limit. Retain the earlier misses in
the record because these timings vary across runs.

| Application | Cold gzip, bytes | Mount median, ms | Mount p95, ms | p95 change | Peak WASM, KiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| crm | 499848 → 517484 | 33.6 → 35.4 | 55.7 → 54.4 | -2.33% | 5696 → 5760 |
| crm-board | 415480 → 433265 | 18.9 → 19.5 | 35.8 → 35.1 | -1.96% | 576 → 576 |
| interactive-map | 416870 → 434657 | 19.3 → 19.6 | 39.7 → 39.3 | -1.01% | 768 → 768 |
| plan-review | 418481 → 433990 | 18.1 → 18.4 | 35.2 → 38.2 | +8.52% | 768 → 768 |
| ui-controls | 391873 → 409725 | 15.8 → 16.2 | 31.0 → 33.4 | +7.74% | 448 → 448 |
| canvas-board | 403050 → 423018 | 18.8 → 19.0 | 35.6 → 37.9 | +6.46% | 576 → 576 |
| viz-force-graph | 422019 → 439805 | 19.7 → 19.7 | 39.8 → 36.3 | -8.79% | 1024 → 1024 |

| Interaction | Mount p95, ms | Interaction p95, µs | Interaction p99, µs |
| --- | ---: | ---: | ---: |
| Two actors | 32.365 → 31.075 | **85 → 90** | 125 → 135 |
| One actor | 32.755 → 30.735 | **90 → 100** | **160 → 210** |
| Eight actors | **31.125 → 35.655** | **75 → 80** | 145 → 115 |
| 32 actors | 55.080 → 57.755 | **85 → 100** | **115 → 130** |
| 64 actors | 129.675 → 129.500 | **105 → 115** | 215 → 155 |
| 32 actors, dense | 59.855 → 61.990 | 1095 → 870 | 1350 → 1180 |
| 100,000 sustained clicks | — | 15 → 15 | 35 → 30 |

Bold entries missed the thresholds. The sustained mean rose from
10.76 to 11.25 µs (+4.6%). Both profiles ended at 100,002 frames,
640 KiB peak WASM memory and zero active mappings. For two actors the
first click p95 rose from 125 to 135 µs and later clicks measured
65 and 60 µs. Those distributions overlap. Their percentiles cannot
be added to predict the whole sample.

| Fixture | Median, ms | p95, ms | p99, ms | Peak WASM, KiB |
| --- | ---: | ---: | ---: | ---: |
| Grid 1,000 | 2.935 → 2.910 | 4.055 → 3.800 | 6.275 → 4.310 | 2624 → 2752 |
| List 100 | 1.205 → 1.225 | 1.760 → 1.745 | 3.200 → 2.565 | 640 → 640 |
| List 500 | 5.405 → 5.505 | 6.715 → 6.740 | 7.800 → 7.850 | 1600 → 1664 |
| List 2,000 | 22.795 → 23.070 | 27.215 → 25.980 | 32.435 → 30.195 | 5312 → 5568 |

The renderer trace measured click to first Paint end at 404/760/901
and 418/787/968 µs for median/p95/p99. Compile and attach median/p95
in ms went from 14.027/15.802 to 14.087/15.979 for CSR and from
16.702/17.758 to 16.856/18.502 for SSR. All three comparisons passed.

| Startup | Median, ms | p95, ms | Cold gzip, bytes | Peak WASM, KiB |
| --- | ---: | ---: | ---: | ---: |
| CSR | 15.7 → 16.1 | 38.3 → 34.0 | 390794 → 408647 | 640 → 640 |
| SSR | 15.9 → 16.6 | 34.2 → 36.1 | 427232 → 439862 | 640 → 640 |
| Site | 56.6 → 56.9 | 80.0 → 82.6 | 651858 → 665478 | 1984 → 1984 |

Seven groups passed and two failed (fresh clicks and actor scaling).
The suite returned status 101. Keep the immediate bundle as default.
The most repeatable remaining interaction cost is on the short,
sparse traces. Profile the Prepare and Finish transactions there
without adding a warmup loop to the acceptance fixture.

## Credential decisions after `72938a2`

The staged direct, confined WASM and trusted JS paths share
[one acquisition path](../src/backends/wasm/dom_shell/assets/staged/credentials.mjs).
The browser inspects URL facts, JS object descriptors, byte lengths
and the liveness of the pending call. It passes normalized names in
order, including duplicates, and value-oblivious masks to the
[existing Rust checker](../crates/fetch-broker-wasm/src/unified.rs).
A successful credentialed request previously ran preflight twice
before the supplied-value check. It now runs preflight once. The
validation count falls from three to two. This change also rejects
a declared header limit above u32 before the encoder can narrow it.
Issue and final send admission still precede fetch.

An initial synthetic test on the previous implementation observed a
deadline still armed on return from synchronous origin and digest
denials. The direct and confined paths awaited an already terminal
null result. Both now run their finally block before returning from
a synchronous preparation refusal. An asynchronous request still
checks liveness when the host responds.

The broker, actor, minimal CSR and minimal SSR hashes match
`72938a2`. All 12 immediate reference digests matched. Both network
masks lost 205 handwritten lines. The minimal union is unchanged.
The inventory covers 483 sources. The six additions separate the
credential-specific assets and keep the immediate bytes intact.

| Mask | Raw bytes | Minified bytes | Gzip | Handwritten lines | Minified SHA-256 |
| --- | ---: | ---: | ---: | ---: | --- |
| 17e0 | 298878 | 154359 | 50703 | 6853 | `8f8c6d2819b00b8370a38fe8a616ea47655f15e432b7635fc9be0554a9e91a3e` |
| 1fe0 | 378341 | 193899 | 62122 | 8766 | `e46a91ba6561276b8f6fc6b9b9713c273529e54d18a7361c281315a3a88ed06d` |

### Host checks for credential acquisition

The Rust-driven Chromium suite passed 19 selected cases with 55
transport and 22 stream modes. Sixteen of the transport modes exercise
host credentials. The three successes cover direct, confined and
trusted requests. Each acquires once, checks twice and attaches once.
Five preflight refusals cover origin, digest, provider override,
declaration syntax and size narrowing. The remaining eight cover
missing, duplicate, malformed, oversized, accessor and undeclared
values, late acquisition after unmount and a rejected host promise.
No refusal or late completion sends the mutation. There were no
retained timers or terminal mappings. The synthetic marker did not
appear in the inspected stats or errors.

All 45 focused compiler tests and both shell audits passed. The
8,192-mask comparison still uses the same immediate reference pins.
This is C1 integration evidence. The browser supplies URL and byte
observations and performs the actual injection. No new formal result
follows from reusing the existing checker.

### Paired runs for the network bundles

The matched browser runs passed seven adapter and two target cases.
Two serving tests covered standalone bundles and isolated rollback.
Three target tests covered credential policy, source pins and the DOM
shell audit. Formatting, strict lint and the 58-obligation registry
passed.

With `WODGET_ENFORCE_6C_GATES=1` and one test thread,
`paired_applications`, `paired_compilation`, `paired_startup` and
`paired_site` passed. The fresh and sparse click misses on the
unchanged counter bundle above remain open.

| Application | Cold gzip, bytes | Mount median, ms | Mount p95, ms | p95 change | Peak WASM, KiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| crm | 499848 → 517096 | 33.6 → 35.6 | 48.1 → 52.9 | +9.98% | 5696 → 5760 |
| crm-board | 415480 → 432885 | 18.6 → 18.6 | 38.5 → 37.5 | -2.60% | 576 → 576 |
| interactive-map | 416870 → 434276 | 19.5 → 20.5 | 38.5 → 36.8 | -4.42% | 768 → 768 |
| plan-review | 418481 → 433610 | 17.3 → 18.5 | 36.4 → 36.2 | -0.55% | 768 → 768 |
| ui-controls | 391873 → 409725 | 16.7 → 16.2 | 33.3 → 33.5 | +0.60% | 448 → 448 |
| canvas-board | 403050 → 423018 | 18.5 → 18.5 | 33.9 → 33.6 | -0.88% | 576 → 576 |
| viz-force-graph | 422019 → 439424 | 19.5 → 18.8 | 39.0 → 37.4 | -4.10% | 1024 → 1024 |

| Check | Median, ms | p95, ms | Cold gzip, bytes |
| --- | ---: | ---: | ---: |
| Compile and attach CSR | 14.520 → 14.527 | 15.859 → 15.891 | — |
| Compile and attach SSR | 16.918 → 17.064 | 19.719 → 19.562 | — |
| CSR mount | 15.5 → 15.5 | 36.8 → 38.2 | 390794 → 408647 |
| SSR mount | 16.2 → 16.1 | 38.6 → 37.8 | 427232 → 439480 |
| Site ready | 54.9 → 56.1 | 80.9 → 85.3 | 651589 → 665110 |

The CRM mount p95 was close to the limit. No application exceeded
the peak memory threshold. Both counter profiles peaked at 640 KiB
and both site profiles at 1,984 KiB.

## Buffered reads and optional listeners after `24876ce`

### Reader accounting

The existing host body observation now has a buffered packet form.
The browser reports the dispatch serial, header-adjusted allowance and
native length. Rust checks the live handle, serial, mode, unchanged
allowance, total bytes, staging and cumulative chunk count. The shell
copies a packet only after admission. A packet observation costs one
42-byte request and one 17-byte reply, independent of native length.
No buffered response content is sent for this check. Empty native reads
cost a chunk. A zero-byte arrayBuffer fallback skips the observation.

A confirmed direct wire refusal can arrive before the first read.
Keep the reader until delivery or failure, with no second refusal.
A packet budget failure discards that attempt, prevents a further
send or successful delivery and preserves the previous mutation
disposition. Buffered and live modes cannot share one attempt. The
browser still supplies header facts and packet lengths, holds chunks,
calls the capability and counts single-result decoder outputs.

The candidate broker passed 123 native tests with the existing ignored
fixture excluded. The wire cases cover interleaved serials, a repeated
ordinal, malformed metadata, a changed allowance, byte and chunk
overflow, zero-length reads, settlement and stale reads. Both release
builds used the compressed relocation commands above. Strict broker
lint passed.

| Broker | Raw bytes | Gzip | SHA-256 |
| --- | ---: | ---: | --- |
| WASI | 350370 | 127438 | `c0ef678b4a78808e3fc86129a2067b5272677422275d04de79da2661fa30c053` |
| Import-free | 331597 | 119768 | `a5ac8e6664baf67c79d4feb051ac2c110b77777189de0cfd1d2365707742b80b` |

### Browser evidence

The [transport fixture](../crates/wodget-ssr/tests/pre_stage6_browser/transport.wodget)
gives two synthetic actors their own authorized save actions. An
initial experiment tried two sends on one mutation invocation.
Issue rejected the second before fetch. Retain that case as a denial
with only one outbound save and an uncertain first outcome. Repeating
the same pending action also produced only one outbound save. To
exercise independent authorized reads, the first actor's reader now
waits until the second actor finishes. Each uses its full three-chunk
allowance. Observed provider completion order was 2, 1. Both actors
received their own result and all timers and effect mappings cleared.
The separate native test exercises two serials on the same handle.
It establishes no additional dispatch permission.

All 69 transport and 22 stream modes passed in Chromium. Twelve
buffered cases cover exact fit, header-adjusted overflow, physical
staging and an exhausted chunk allowance for direct, confined and
trusted requests. The nine failures cancel the unread input exactly
once. The broader 19-case suite passed before adding the two overlap
fixtures. Both affected tests passed again with the final fixture.
All seven adapter and two target browser cases passed with the
paired candidate broker.

### Optional bridge functions and listener staging

The shared channel now emits [hydration requests](../src/backends/wasm/dom_shell/assets/host/hydration.mjs)
only for hydration masks and [network observations](../src/backends/wasm/dom_shell/assets/host/network.mjs)
only for network masks. Client-only mounts reject replay before
setup and bind composition listeners immediately. Hydration-capable
mounts retain listener staging, cancellation and release. All 12
immediate reference digests matched. The 45 focused compiler tests,
both audits including all 8,192 isolated masks, formatting and strict
lint passed. The inventory covers 488 sources.

| Mask | Raw bytes | Minified bytes | Gzip | Handwritten lines | Minified SHA-256 |
| --- | ---: | ---: | ---: | ---: | --- |
| 1000 | 168644 | 88372 | 30125 | 3937 | `d58057a18021af19f35f343f55a65d2fb35a4364b2792daa215725bc523220fe` |
| 1800 | 250909 | 129164 | 41541 | 5912 | `c7f8124e7016e73abd7b4125e5c06f24ba2068b0c02d114f310c1bcb36342013` |
| 17e0 | 296084 | 152874 | 50275 | 6798 | `82e7455675875a516937f25a6c3dd8e630be9aa6c37994f8178e21548204155e` |
| 1fe0 | 378369 | 193703 | 62112 | 8773 | `a08dc64846cb4a9dc1255818dbac97d1a159555866fff8ff3b39f811a3ad1622` |

The minimal union contains 5,924 handwritten lines including 12
CSR-only lines. The compiler generates 3,097 bytes per mask.
The minimal CSR shell saved 494 gzip bytes while the WASI broker
grew by 589 gzip bytes. That pair grew by 95 bytes before accounting
for the actor, manifest and any loaded adapters.

### Paired gates with buffered packet accounting

The buffered path is absent from the minimal click fixture. Variation
on those traces cannot be attributed to a per-click packet check.
Each pair below compares the immediate reference to the staged build.
Bold entries missed the gate.

| Application | Cold gzip, bytes | Mount median, ms | Mount p95, ms | p95 change | Peak WASM, KiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| crm | 499848 → 517307 | 33.4 → 33.9 | 47.4 → 57.8 | **+21.94%** | 5696 → 5760 |
| crm-board | 415480 → 433081 | 17.9 → 18.2 | 36.3 → 32.1 | -11.57% | 576 → 576 |
| interactive-map | 416870 → 434469 | 19.0 → 19.0 | 40.8 → 39.1 | -4.17% | 768 → 768 |
| plan-review | 418481 → 433783 | 18.0 → 17.7 | 35.4 → 35.1 | -0.85% | 768 → 768 |
| ui-controls | 391873 → 409882 | 15.9 → 15.8 | 32.6 → 30.0 | -7.98% | 448 → 448 |
| canvas-board | 403050 → 423188 | 19.3 → 17.7 | 38.2 → 39.3 | +2.88% | 576 → 576 |
| viz-force-graph | 422019 → 439619 | 19.3 → 19.7 | 39.3 → 38.7 | -1.53% | 1024 → 1024 |

Canvas Board used 20,138 extra gzip bytes against a 20,152.5 byte
allowance. All seven applications passed transfer and peak memory.

| Interaction | Mount p95, ms | Interaction p95, µs | Interaction p99, µs |
| --- | ---: | ---: | ---: |
| Two actors | 31.180 → 31.575 | **85 → 105** | **160 → 195** |
| One actor | 31.410 → 30.155 | **100 → 115** | **200 → 225** |
| Eight actors | 31.095 → 33.630 | **80 → 95** | 140 → 120 |
| 32 actors | 56.695 → 53.690 | **85 → 95** | **115 → 140** |
| 64 actors | 100.010 → 96.300 | **95 → 110** | **130 → 145** |
| 32 actors, dense | 60.250 → 60.895 | 1050 → 810 | 1470 → 1180 |
| 100,000 sustained clicks | — | 20 → 20 | 50 → 50 |
| Click to first Paint end | — | **941 → 1004** | 1086 → 1184 |

Two-actor first click p95 rose from 170 to 175 µs and later clicks
from 70 to 90 µs on short traces. Sustained means were 13.246 and
13.257 µs, with 100,002 frames, 640 KiB peak memory and zero live
mappings in each profile. Paint median fell from 546 to 537 µs.

| Fixture | Median, ms | p95, ms | p99, ms | Peak WASM, KiB |
| --- | ---: | ---: | ---: | ---: |
| Grid 1,000 | 2.985 → 2.940 | 4.050 → 3.800 | 5.585 → 4.535 | 2624 → 2752 |
| List 100 | 1.245 → 1.285 | 2.085 → 2.010 | 3.705 → 2.760 | 640 → 640 |
| List 500 | 5.440 → 5.510 | 6.765 → 6.675 | 10.155 → 7.655 | 1600 → 1664 |
| List 2,000 | 22.840 → 23.010 | 26.460 → 26.165 | 35.070 → 32.350 | 5312 → 5568 |

Compile and attach median/p95 in ms changed from 14.448/17.409 to
14.490/17.610 for CSR and 16.970/19.190 to 17.076/18.593 for SSR.
Both passed.

| Startup | Median, ms | p95, ms | Cold gzip, bytes | Peak WASM, KiB |
| --- | ---: | ---: | ---: | ---: |
| CSR | 15.9 → 16.0 | 38.4 → 37.1 | 390794 → 408804 | 640 → 640 |
| SSR | 17.7 → 17.2 | 37.9 → 36.9 | 427232 → 440101 | 640 → 640 |
| Site | 56.0 → 57.6 | 79.0 → 84.4 | 651589 → 665692 | 1984 → 1984 |

The first site sample took 145.4 ms versus 1,343.9 ms. The outlier
remains in the run. Five groups passed and four failed (applications,
fresh clicks, scaling and paint). The suite returned status 101.
The immediate bundle stays the default.

## Stream admission and callback lifetime after `4f32d0c`

The staged shell no longer uses the immediate frame buffer, slot
initializer, subtree adoption or actor DOM reset exports. The immediate
profile still requires all four. The [channel](../crates/fetch-broker-wasm/src/host_wire.rs)
now owns a provisional named slot table. It resolves the early slot
from the fragment header and runs the same scratch admission as a
mounted observation. An invalid subtree cannot consume an actor turn
or publish nodes. The table survives the first successful broker
initialization because capability preload may yield before DOM binding.
A second initialization drops it. Binding discards it even on failure.

A second asynchronous window occurs after binding, while the host checks
context. An old callback would now reject valid fragments. Clearing the
callback would also clear the stream's recorded rejection. Instead,
the [mounted handler](../src/backends/wasm/dom_shell/assets/staged_hydration/swap_registration.mjs)
replaces the prebind handler before the context wait. Strict replay
keeps registration behind the context check.

The [browser fixture](../crates/wodget-ssr/tests/pre_stage6_browser/hydration.mjs)
calls both callbacks against real document fragments. A valid first
fragment, unknown slot, script element and valid sibling produced
accept, reject, reject, accept. During context validation the mounted
callback accepted a span and rejected a script. After mount the saved
prebind callback rejected a valid fragment. The recovered actor
remained interactive and the first actor retained its element.
The strict case observed no premature registration. These are browser
observations. The fixture supplies the registration hook directly.

The native broker passed 124 tests with one ignored. The standalone
parser initially caught a retirement section ending midway through a
function. The compiler now assembles and checks both complete functions.
The two audits covered all 8,192 masks and matched all 12 immediate
reference digests. There are 494 scoped source entries.

| Broker | Raw bytes | Gzip | SHA-256 |
| --- | ---: | ---: | --- |
| WASI | 350098 | 127491 | `51374cb038e8279230474ef8864ed686348f0211e74c429c3f8ed8ba5bfde154` |
| Import-free | 331375 | 119781 | `0a79f8967166021996f20cd0e9f05bf1fbb6c099912305e2f2bb66911b010baf` |

| Mask | Raw bytes | Minified bytes | Gzip | Handwritten lines | Minified SHA-256 |
| --- | ---: | ---: | ---: | ---: | --- |
| 1000 | 168300 | 88184 | 30042 | 3931 | `649381e6aff50180d25f86bdf37230f6b973a1616fcd95dd5b7bce7d29c0a7d0` |
| 1800 | 250351 | 128590 | 41415 | 5900 | `2889b89d68aca9efc2b11e7a1c0251117827b5b06c152a9dbed1c54e0a108200` |
| 17e0 | 295740 | 152687 | 50206 | 6792 | `505f6aba2ad2b7c069617e478b7507fdbe88d1226d1e12d26662a1a6bf4aea24` |
| 1fe0 | 377811 | 193128 | 61969 | 8761 | `91d06f5a8a52c75111b67a01e7dadc8de083e314c58ac273c0088d30fc9b8746` |

The minimal union contains 5,912 handwritten lines, including 12
CSR-only lines. The compiler generates 3,124 bytes per mask.
Relative to `4f32d0c` the minimal CSR shell and WASI broker together
save 30 gzip bytes. The immediate default remains in place.

The final broker passed 19 selected Chromium host and streaming tests,
seven adapter tests and two target tests. Five focused serving and
compatibility cases passed, including rollback and source inventory.
Formatting, strict lint and the C1 registry checks passed.

### Paired gates after stream handoff

The arrow runs from the immediate reference to the staged pair. Bold
entries missed the limit. The gate compares unrounded values. The one
and 64 actor p95 pairs look identical at the printed precision, but
only the first passed. Neither result changes the other misses.

| Application | Cold gzip, bytes | Mount median, ms | Mount p95, ms | p95 change | Peak WASM, KiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| crm | 499848 → 517238 | 35.0 → 34.8 | 56.5 → 51.4 | -9.03% | 5696 → 5760 |
| crm-board | 415480 → 433027 | 19.2 → 19.1 | 42.5 → 33.5 | -21.18% | 576 → 576 |
| interactive-map | 416870 → 434417 | 19.5 → 19.3 | 38.7 → 39.2 | +1.29% | 768 → 768 |
| plan-review | 418481 → 433714 | 18.3 → 17.8 | 36.2 → 33.7 | -6.91% | 768 → 768 |
| ui-controls | 391873 → 409802 | 16.6 → 16.1 | 34.1 → 30.4 | -10.85% | 448 → 448 |
| canvas-board | 403050 → 423125 | 19.1 → 18.8 | 34.4 → 38.0 | **+10.47%** | 576 → 576 |
| viz-force-graph | 422019 → 439565 | 20.0 → 18.8 | 37.5 → 40.7 | +8.53% | 1024 → 1024 |

| Fixture | Mount p95, ms | Click p95, µs | Click p99, µs | Peak WASM, bytes |
| --- | ---: | ---: | ---: | ---: |
| Two actors | 30.45 → 30.26 | **90 → 100** | **150 → 170** | — |
| One actor | 31.035 → 32.32 | 100 → 105 | 170 → 155 | 393216 → 393216 |
| 8 actors | **33.35 → 36.79** | **80 → 90** | **115 → 135** | 2228224 → 2228224 |
| 32 actors | 60.995 → 56.315 | **90 → 100** | 140 → 140 | 8585216 → 8585216 |
| 64 actors | 104.86 → 99.81 | **100 → 105** | **130 → 170** | 16973824 → 16973824 |
| 32 actors, dense | 63.37 → 62.995 | 1170 → 855 | 1815 → 1150 | 8585216 → 8585216 |
| 100,000 sustained | — | 20 → 20 | **40 → 45** | 655360 → 655360 |
| First Paint end | — | **738 → 786** | 866 → 928 | — |

| Fixture | Update p95, ms | Update p99, ms | Peak WASM, bytes |
| --- | ---: | ---: | ---: |
| Grid 1,000 | 4.55 → 4.375 | 6.535 → 6.77 | 2686976 → 2818048 |
| List 100 | 1.705 → 1.775 | 2.16 → 2.25 | 655360 → 655360 |
| List 500 | 6.865 → 6.975 | 8.795 → 8.675 | 1638400 → 1703936 |
| List 2,000 | 28.895 → 29.88 | 34.93 → 34.73 | 5439488 → 5701632 |

| Fixture | Cold gzip, bytes | Mount p95, ms | Compile median, µs | Compile p95, µs | Peak WASM, bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| CSR | 390794 → 408722 | 38.4 → 36.2 | 14074 → 14145 | 16125 → 16229 | 655360 → 655360 |
| SSR | 427232 → 439970 | 37.8 → 36 | 16921 → 16892 | 17895 → 18356 | 655360 → 655360 |
| Site | 651858 → 665831 | 74.9 → 79.4 | — | — | 2031616 → 2031616 |

All cold transfer and memory comparisons passed. The closest was
Canvas Board, 77.5 bytes below its cold limit. CSR and SSR mount
medians in ms were 15.6 → 15.8 and 16.0 → 16.3. Site median was
55.4 → 56.5 ms. The first site sample was again much slower in the
staged run (181.5 → 1,406 ms) and remains included. The cause of
that cold outlier is unresolved. The sustained mean was 12.943 →
13.351 µs (+3.15%), median 10 µs in both cases. Each profile had
100,002 frames and zero live mappings. Four groups passed and five
failed (applications, fresh clicks, scaling, sustained p99 and paint).
The enforced suite returned 101. Keep the immediate default.

### Click intervals after stream handoff

Both diagnostics ran separately after the acceptance suite. Median
hot calls measured 3.30 ns for version, 4.30 ns for output length
and 74.30 ns for a complete count observation. The counter probe
groups the first click on each of 100 new mounts separately from the
900 subsequent clicks. Timers and wrappers perturb these intervals.
The apply interval includes reply copying. Means are rounded.

| Mean time per click, µs | Reference first | Staged first | Reference later | Staged later |
| --- | ---: | ---: | ---: | ---: |
| Input and handoff | 23.50 | 23.85 | 5.24 | 5.81 |
| Actor | 55.60 | 49.65 | 21.54 | 22.73 |
| Prepare I/O | 2.35 | 2.05 | 1.21 | 1.52 |
| Prepare export | 3.15 | 4.70 | 2.20 | 2.95 |
| Apply and publish | 15.05 | 19.00 | 5.61 | 6.96 |
| Finish I/O | 0.00 | 1.80 | 0.00 | 1.19 |
| Finish export | 0.00 | 2.85 | 0.00 | 2.08 |
| Whole click | 99.65 | 103.90 | 35.81 | 43.24 |

On subsequent clicks the staged path spent 3.27 µs on Finish out of a
7.43 µs mean increase. The export interval includes broker commit and
ticket checks. The other 1.19 µs includes buffer access, encoding and
reply metadata. The identical actor binary also took 1.19 µs longer
in this sample, so this comparison cannot isolate every cause. The
additional acknowledgement prevents publication after a failed write.
Retain that guarantee when reducing the cost of short traces.

### Cold site diagnostic after `7cfa70a`

The first candidate navigation in the two preceding full runs took
1,343.9 and 1,406 ms. The standalone `site_cold_intervals` diagnostic
opens two fresh browsers for each row. It varies the browser launch
order and the order of requesting the site, keeping the gzip transfer
observation between visits. Each page must hydrate without fallback.

| First launch | First visit | Reference ready, ms | Candidate ready, ms |
| --- | --- | ---: | ---: |
| Reference | Reference | 176.8 | 160.6 |
| Candidate | Candidate | 167.8 | 180.6 |
| Reference | Candidate | 151.2 | 182.5 |
| Candidate | Reference | 185.5 | 182.1 |

The delay did not recur in these eight navigations. The
[site fixture](../crates/wodget-ssr/tests/pre_stage6_browser/site.rs)
now records [navigation and resource intervals](../crates/wodget-ssr/tests/pre_stage6_browser/site_intervals.mjs)
after observing the first sample and before fetching routes for gzip.
Each slow resource row gives path, start, request, first byte and
response end, in ms from navigation. A resource can finish after the
host signal. These intervals cannot be summed to compute host time.

In a separate check of that instrumentation the first reference visit
took 430.8 ms including 274 ms until the HTML response ended. The first
candidate took 161.7 ms including 3 ms for the document. Navigation p95
was 80.9 → 82.4 ms across the 100 pairs. The site checks passed. This
shows an example of variation before shell execution. It does not
identify the cause of the earlier candidate outliers or replace any
of the nine enforced results.

## Single-result chunk admission after `bd6e1db`

The [attempt table](../crates/fetch-broker-wasm/src/host_transport.rs)
matches the joined length to accepted buffered packets. The confined
driver has one dispatch per handle. Its first decoder observation
blocks successful delivery. Rust issues each slice and each item ordinal.
Only the first item needs storage in the browser. The broker refuses
an end with unread slices, zero or multiple items or a breached item
limit. A successful end unblocks the ordinary delivery and neutral
receipt checks. Browser calls still supply the observed capability
interface, exact slice bytes, EOF and actual decoder outputs.

The final native broker ran 127 passing tests with one existing ignored
fixture. The [wire cases](../crates/fetch-broker-wasm/tests/host_wire.rs)
exercise a joined length exceeding the per-packet staging limit, exact
slice counts, reentry, incomplete input, malformed observations,
ambiguous completions, pending delivery and mutation uncertainty.
The driver holds delivery even for a plain query with no receipt check.

The [browser fixture](../crates/wodget-ssr/tests/pre_stage6_browser/transport.mjs)
checks the export names of an in-memory test copy of the gateway with
the response export renamed. The local fixture pins its own digest.
The original gateway file and decoder implementation are unchanged.
Of 75 transport modes, six use the chunk-only fixture. Every one
observed the original value before EOF. Normal, neutral and final-line
without newline each published once. Empty, two-item and over-budget
cases left the value unchanged and reported unknown mutation completion
with the specific cause. No mappings or timers remained. The 22 live
stream cases still exercise partial deliveries.

The staged loader uses the required relay names from Rust once and
checks isolated actor exports directly using the capability mask
parsed before loading. The [registration test](../crates/wodget-ssr/tests/pre_stage6_browser/host_registration.mjs)
independently omitted two relay exports and six actor exports on
readable and minified shells. All failed before the first frame.
Chromium passed 19 host and streaming, seven adapter and two target
tests. All 12 immediate digests matched.

| Broker | Raw bytes | Gzip | SHA-256 |
| --- | ---: | ---: | --- |
| WASI | 350458 | 127652 | `3b2f1b1a31564877c910ca42d944cebe1fe323158bdf76f2ca78deaa4a15b0f4` |
| Import-free | 331734 | 119959 | `3e67930959ce980f53babadda74efccb70c8a16ff7b67f9569769b33523c507a` |

| Mask | Raw bytes | Minified bytes | Gzip | Handwritten lines | Minified SHA-256 |
| --- | ---: | ---: | ---: | ---: | --- |
| 1000 | 166773 | 87303 | 29842 | 3895 | `2f00f5afdfa24563c63a689c336f6f9f0955f624afb07e6c8976058c3620e29e` |
| 1800 | 248824 | 127715 | 41171 | 5864 | `45b52e9b619f7edf0e0df5a37456edc2932f51466551010cf2213a732bde230e` |
| 17e0 | 293592 | 151498 | 49931 | 6743 | `7a6b77e916baab7033b27b2f2ac35b0a19ae8e9bc1229ff1834fb91dcac1b1d5` |
| 1fe0 | 375663 | 191941 | 61659 | 8712 | `67b86daf1c07dbcf781f552710beb05ae947ecba6c1e29a2943c9979d1422c3a` |

The union contains 5,876 handwritten lines including 12 CSR-only
lines. The compiler generates 3,124 bytes per mask. For mask 1000
the loader accounts for 9,558 minified bytes, runtime helpers 22,274,
DOM execution and browser DOM helpers 20,088, events and writers
6,875 and bridge 6,468. The WASI broker grew by 161 gzip bytes
and the minimal CSR shell saved 200. The net saving is 39 bytes.

### Paired gates after decoder admission

All 45 focused compiler cases, both audits (including 8,192 staged
masks), the 499-entry source inventory and five serving, pin and
rollback tests passed. Formatting, strict Clippy and the C1 registry
passed. Arrows compare the immediate and staged profiles. Bold entries
missed a gate. The harness uses unrounded durations, including the
64-actor p95 result which rounds to the 5% threshold.

| Application | Cold gzip, bytes | Mount median, ms | Mount p95, ms | p95 change | Peak WASM, KiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| crm | 499848 → 517155 | 34.3 → 35.5 | 51.8 → 56.5 | +9.07% | 5696 → 5760 |
| crm-board | 415480 → 432926 | 18.7 → 20.0 | 35.7 → 36.8 | +3.08% | 576 → 576 |
| interactive-map | 416870 → 434315 | 20.0 → 19.9 | 44.0 → 39.0 | -11.36% | 768 → 768 |
| plan-review | 418481 → 433613 | 17.9 → 18.6 | 35.6 → 35.0 | -1.69% | 768 → 768 |
| ui-controls | 391873 → 409785 | 16.7 → 17.2 | 32.1 → 34.9 | +8.72% | 448 → 448 |
| canvas-board | 403050 → 423106 | 18.4 → 19.1 | 40.8 → 40.1 | -1.72% | 576 → 576 |
| viz-force-graph | 422019 → 439464 | 18.4 → 19.2 | 38.3 → 38.0 | -0.78% | 1024 → 1024 |

| Fixture | Mount p95, ms | Click p95, µs | Click p99, µs | Peak WASM, bytes |
| --- | ---: | ---: | ---: | ---: |
| Two actors | 29.66 → 30.465 | **95 → 100** | 150 → 165 | — |
| One actor | 31.615 → 31.97 | **85 → 95** | **130 → 180** | 393216 → 393216 |
| 8 actors | 31.295 → 25.825 | **70 → 90** | **95 → 155** | 2228224 → 2228224 |
| 32 actors | 54.235 → 54.765 | **85 → 95** | 130 → 140 | 8585216 → 8585216 |
| 64 actors | 102.18 → 101.775 | **100 → 105** | **130 → 155** | 16973824 → 16973824 |
| 32 actors, dense | 60.78 → 60.735 | 1150 → 865 | 1605 → 1210 | 8585216 → 8585216 |
| 100,000 sustained | — | 20 → 20 | 40 → 40 | 655360 → 655360 |
| First Paint end | — | **726 → 774** | 845 → 915 | — |

| Fixture | Update p95, ms | Update p99, ms | Peak WASM, bytes |
| --- | ---: | ---: | ---: |
| Grid 1,000 | 4.24 → 3.79 | 5.705 → 4.455 | 2686976 → 2818048 |
| List 100 | 1.895 → 1.775 | 3.43 → 2.365 | 655360 → 655360 |
| List 500 | 6.825 → 7.055 | 7.85 → 8.22 | 1638400 → 1703936 |
| List 2,000 | 28.775 → 28.685 | 32.235 → 33.36 | 5439488 → 5701632 |

| Fixture | Cold gzip, bytes | Mount p95, ms | Compile median, µs | Compile p95, µs | Peak WASM, bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| CSR | 390794 → 408705 | 36.2 → 36.2 | 13788 → 13676 | 16941 → 16183 | 655360 → 655360 |
| SSR | 427232 → 439837 | 36.5 → 36.8 | 16683 → 16703 | 18007 → 17530 | 655360 → 655360 |
| Site | 651589 → 665789 | **79.7 → 91.7** | — | — | 2031616 → 2031616 |

All cold transfer and peak memory checks passed. Canvas Board had
96.5 bytes of headroom. CSR and SSR mount medians in ms were
15.5 → 17.8 and 16.1 → 16.2. Warm gzip bytes were 352230 → 379146
and 355590 → 382507. Site median was 55.7 → 56.0 ms. The first
navigation took 177.0 → 163.7 ms, with document responses at
3 → 2 ms and the last resource at 123 → 127 ms. The earlier
one-second stall did not recur. Site p95 still missed the gate.

The sustained mean rose from 13.237 to 14.181 µs. The median moved
from 10 to 15 µs, one clock increment. Both profiles had 100,002
frames, zero live mappings and identical rounded p95 and p99.
The enforced suite returned 101 with five groups passing and four
failing (two-actor clicks, scaling, paint and site navigation).
Keep the immediate default.

### Isolating the cost of a counter frame

Run `cdp_staged_broker_replay_cost` and `cdp_staged_boundary_cost`
as ignored tests in the same Chromium harness with one test thread.
The [replay control](../crates/wodget-ssr/tests/pre_stage6_browser/broker_replay_cost.mjs)
captures the first click on each mounted counter and checks that the
50-byte actor frames match byte for byte. Each measured operation
reserves input, copies the request, calls the original WASM export
and snapshots the reply. The staged control checks one set-text
command, advances the turn, echoes the new ticket and models a
successful write. It checks publication and zero resource commands.
It excludes the actor, DOM, normal shell executor and paint.

With five warm-up pairs and 31 alternating pairs of 10,000 operations,
the measured times in ns per operation were as follows. The paired
difference is computed within each pair before taking percentiles.

| Broker path | Median | p95 of batch means |
| --- | ---: | ---: |
| Immediate validation | 268.0 | 315.5 |
| Staged prepare and finish | 618.5 | 678.5 |
| Paired increase | 347.0 | 417.0 |

The independent hot controls measured 3.6 ns for the ABI version,
4.7 ns for output length and 81.3 ns for an effect-count request.
A second transaction adds measurable work. The full hot protocol
increase of 0.347 µs includes the different validation, projection,
ticket, copying and commit paths. The [short click diagnostic](#click-intervals-after-stream-handoff)
uses clocks and wrappers around individual calls on fresh mounts.
Those intervals include setup and instrumentation costs. They cannot
be used as a constant price per WASM call or subtracted from this
batch control. The relative cost of the remaining JS and engine
work on short traces still needs investigation.

### Reply encoding experiments after `e1966c3`

The same replay control compared four ways to write the WHST
reply on the WASI target. Each preserved the wire format and
the ticket check. Measurements are paired increases over immediate
validation. The first run of each variant was exploratory.

| Candidate | Broker gzip bytes | Median increase, ns | p95 increase, ns |
| --- | ---: | ---: | ---: |
| Existing encoder | 127652 | 347 | 417 |
| Finalize header and pack eleven words together | 127850 | 312 | 463.5 |
| Finalize header and write into fixed offsets | 127973 | 336 | 411.5 |
| Finalize header only | 127728 | 341 | 428 |
| Append individual little-endian slices | 127669 | 317.5 | 403 |

Both packed versions exceeded the available cold-transfer headroom.
The slice version warranted a repeat. Using the same compiled browser
driver, the order was original, slice, slice, original, then repeated.
Median paired increases in ns were 349, 331, 326 and 326.5 for the
original and 338, 331.5, 328.5 and 358 for slices. The change saved
time in one of four adjacent comparisons. Retain the existing encoder.
A few tens of nanoseconds in the hot loop would leave the larger
short-click differences unresolved.

### How prior activity affects fresh mounts

The [click batch control](../crates/wodget-ssr/tests/pre_stage6_browser/click_batches.mjs)
uses ordinary counter clicks with one clock pair per interval and no
export wrappers. Run the ignored `cdp_staged_click_batches` case.
The three series use one page and the same module URLs. Each series
alternates the profile order across 100 pairs of new mounts. Every
mount checks both counters, frame count, faults, terminal mappings and
cleanup. The ten-click series runs once before and once after the
1,000-click series. All values are medians of interval means in µs
per click. The paired column takes the median after subtraction.

| Series | Clicks | Immediate | Staged | Paired increase | Staged slower in 100 pairs |
| --- | --- | ---: | ---: | ---: | ---: |
| Before | 1 | 75.000 | 80.000 | 5.000 | 68 |
| Before | 2–10 | 27.222 | 32.778 | 5.000 | 81 |
| Long | 1 | 50.000 | 50.000 | 5.000 | 54 |
| Long | 2–10 | 13.889 | 14.167 | 0.556 | 56 |
| Long | 11–100 | 10.500 | 10.417 | 0.222 | 57 |
| Long | 101–1,000 | 9.369 | 9.944 | 0.553 | 70 |
| After | 1 | 45.000 | 50.000 | 5.000 | 67 |
| After | 2–10 | 13.889 | 15.000 | 1.111 | 60 |

The gap on clicks 2–10 fell from 5.000 to 1.111 µs on new mounts
after the longer series. Prior page activity matters even when the
app instance is fresh. Compilation, cache effects and scheduling
remain confounded. The first-click difference was one browser clock
increment throughout. A separate long-only run gave a 0.397 µs
paired increase for clicks 101–1,000. The broker-only replay after
restoring both original binary digests gave 0.340 and 0.335 µs
across two runs.

In the unmodified two-actor acceptance run the first-click medians
were 90 → 95 µs and the later medians 35 → 40 µs. Since one in ten
events is a first click, the pooled p95 samples the overlap of those
distributions. The short-run gate remains important for newly loaded
pages. The diagnostic series has no effect on that decision.

## Direct Wire v2 receipts after `4b15128`

The [status vocabulary](../crates/wodget-dom-vocab/src/host.rs) is shared
by [compiler admission](../src/providers/wire.rs) and the
[staged response evaluator](../crates/fetch-broker-wasm/src/host_transport/response.rs).
The direct browser driver reports HTTP status before packet reads and
trimmed emptiness after strict UTF-8 decoding. Rust decides whether
the mutation was refused and which variant and body to deliver. Only
the variant ordinal crosses back. The browser still supplies the
correct pinned name and raw response text. This is C1 evidence only.

The native broker passed 130 tests with one ignored. Independent
registration bytes cover all 110 possible statuses, every truncated
prefix, duplicate rows, conflicting effects and invalid flags. The
channel tests cover wrong attempt, early or repeated header and body
observations, blocked delivery and uncertainty after failure.
A separate registered host index stores one slot per scoped actor
and operation pair. Live and replay admission both require target
zero. The Rust `HostOpReplayContext.grant_index` field now borrows
`HostGrantIndex`. The immediate path uses its dual-slot variant.
The index reduced the first Wire build by 535 gzip bytes on WASI.
The final increase from `4b15128` is 48 bytes.

| Broker | Raw bytes | Gzip | SHA-256 |
| --- | ---: | ---: | --- |
| WASI | 348990 | 127700 | `78821ecd5563c1282afab1416f6f24f9d670256185bd3adc0f39a6662f7b0d88` |
| Import-free | 330260 | 120010 | `4cb0edb76a11bb26565646cc6fbdab8f47bbce2750801069f42b00775b032c57` |

| Mask | Raw bytes | Minified bytes | Gzip | Handwritten lines | Minified SHA-256 |
| --- | ---: | ---: | ---: | ---: | --- |
| 1000 | 166773 | 87303 | 29842 | 3895 | `2f00f5afdfa24563c63a689c336f6f9f0955f624afb07e6c8976058c3620e29e` |
| 1800 | 248824 | 127715 | 41171 | 5864 | `45b52e9b619f7edf0e0df5a37456edc2932f51466551010cf2213a732bde230e` |
| 17e0 | 294658 | 152063 | 50121 | 6767 | `b11e628d93487452d29c1ac3f70ae934ccd05c5ee4ba6a469055c227c9ca41a6` |
| 1fe0 | 376729 | 192505 | 61853 | 8736 | `05b321975acfebf5b1bfaa751958a18bd6f596b2515fbdf769ba6324b0ef95cb` |

The minimal CSR/SSR union remains 5,876 handwritten lines. The
audit counts 3,124 bytes of generated event and command glue per
staged mask. It includes the formatted HTTP constants and refusal
table in the handwritten category (362 raw bytes on network masks).
All 12 immediate digests matched. The 45 focused compiler cases and
both audits passed, including all 8,192 staged masks.

The [paired Wire test](../crates/wodget-ssr/tests/pre_stage6_browser/wire_receipts.mjs)
exercised one real PATCH operation on a synthetic route with a local
fetch adapter. Both readable and minified mounts returned exactly
`9007199254740993` for JSON and a typed refusal for whitespace.
Unexpected content on an empty refusal produced failure. An unlisted
403 and invalid UTF-8 after a positive receipt produced unknown
completion. Invalid UTF-8 after a declared refusal produced failure.
Each case made one dispatch and released the mount. The older
transport fixture now uses a valid 409 refusal in place of a synthetic
200 refusal that the language prohibits.

### Paired gates after Wire receipts

The staged WASI run passed 20 host and streaming, seven adapter and
two target cases. The import-free run passed registration, direct
Wire receipts, transport and stream tests. Eleven serving, rollback,
Wire and inventory cases passed. All 499 source pins were checked,
along with formatting, strict Clippy and the C1 registry. Arrows
compare immediate to staged. Bold marks gate misses.

| Application | Cold gzip, bytes | Mount median, ms | Mount p95, ms | p95 change | Peak WASM, KiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| crm | 499848 → 517461 | 33.7 → 34.7 | 50.6 → 50.1 | -0.99% | 5696 → 5760 |
| crm-board | 415480 → 433234 | 18.3 → 18.3 | 39.0 → 34.0 | -12.82% | 576 → 576 |
| interactive-map | 416870 → 434623 | 18.7 → 19.0 | 38.2 → 36.1 | -5.50% | 768 → 768 |
| plan-review | 418481 → 433925 | 17.6 → 18.8 | 34.6 → 39.0 | **+12.72%** | 768 → 768 |
| ui-controls | 391873 → 409901 | 15.8 → 16.1 | 31.9 → 31.5 | -1.25% | 448 → 448 |
| canvas-board | **403050 → 423223** | 18.1 → 16.8 | 37.7 → 38.3 | +1.59% | 576 → 576 |
| viz-force-graph | 422019 → 439773 | 18.1 → 19.4 | 40.7 → 40.3 | -0.98% | 1024 → 1024 |

| Fixture | Mount p95, ms | Click p95, µs | Click p99, µs | Peak WASM, bytes |
| --- | ---: | ---: | ---: | ---: |
| Two actors | 31.815 → 29.94 | **85 → 100** | 180 → 165 | — |
| One actor | 29.755 → 25.77 | **90 → 95** | 175 → 155 | 393216 → 393216 |
| 8 actors | 39.155 → 33.305 | **80 → 90** | 125 → 115 | 2228224 → 2228224 |
| 32 actors | 55.16 → 55.08 | **80 → 100** | **100 → 130** | 8585216 → 8585216 |
| 64 actors | 107.12 → 106.06 | **100 → 115** | **130 → 175** | 16973824 → 16973824 |
| 32 actors, dense | 61.885 → 62.33 | 1165 → 895 | 1720 → 1580 | 8585216 → 8585216 |
| 100,000 sustained | — | 20 → 20 | **35 → 40** | 655360 → 655360 |
| First Paint end | — | 829 → 869 | 971 → 1001 | — |

| Fixture | Update p95, ms | Update p99, ms | Peak WASM, bytes |
| --- | ---: | ---: | ---: |
| Grid 1,000 | 3.945 → 3.88 | 5.315 → 4.915 | 2686976 → 2818048 |
| List 100 | **1.88 → 2.15** | 3.6 → 3.7 | 655360 → 655360 |
| List 500 | 6.81 → 6.825 | 8.87 → 7.755 | 1638400 → 1703936 |
| List 2,000 | 25.615 → 26.005 | **28.385 → 32.72** | 5439488 → 5701632 |

| Fixture | Cold gzip, bytes | Mount p95, ms | Compile median, µs | Compile p95, µs | Peak WASM, bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| CSR | 390794 → 408822 | 37.1 → 33.8 | 13907 → 14216 | 16393 → 16387 | 655360 → 655360 |
| SSR | 427232 → 440151 | 37.8 → 37.5 | 16715 → 16688 | 17582 → 17693 | 655360 → 655360 |
| Site | 651858 → 665838 | 75.9 → 78.7 | — | — | 2031616 → 2031616 |

The cold Canvas Board transfer exceeded 105% of 403050 bytes by
20.5 bytes. The Chromium gzip increase from the previous run for
this application was 117 bytes. Gzip deltas from the standalone
broker audit cannot predict that exact change. The interactive
profiles include any loaded adapters. All memory limits passed.

CSR and SSR mount medians in ms were 16.2 → 16.8 and 15.8 → 15.8.
Warm gzip bytes were 352230 → 379263 and 355590 → 382630.
The site median was 54.4 → 55.9 ms. The first reference navigation
took 1,765.2 ms with 1,603 ms to receive the document. The staged
sample took 155.7 ms with a 2 ms document response. This locates
the delay for this particular outlier before shell execution.
The cause of earlier uninstrumented stalls remains unknown.

Sustained mean was 12.246 → 13.258 µs with a 10 µs median, 100,002
frames and zero retained child nodes on each side. The enforced
suite returned 101 with four groups passing and five failing
(applications, lists, two-actor clicks, scaling and sustained p99).
Keep the immediate default.

## Local binary helpers after `513dfe4`

The Wire build put Canvas Board just over its cold-transfer limit.
That application does not use a network driver. The
[core selector](../src/backends/wasm/dom_shell/core.rs) now chooses
whole request-writer and response-reader methods for the two binary
helper classes. Local staged mounts still encode events and grants
and read broker observations. All 12 reference digests matched and
the network variants below are byte-identical to `513dfe4`.
Both brokers and the actor are unchanged.

| Mask | Raw bytes | Minified bytes | Gzip | Handwritten lines | Minified SHA-256 |
| --- | ---: | ---: | ---: | ---: | --- |
| 1000 | 166140 | 86835 | 29708 | 3879 | `e2cf6a57455344e265576ae80205adc4c57f5a7b3164dd54b4cab4d6e9193260` |
| 1800 | 248191 | 127247 | 41035 | 5848 | `99e0478230f0451533e2e59a979630690a8377e51d5f62be05b1929168aed7af` |
| 17e0 | 294658 | 152063 | 50121 | 6767 | `b11e628d93487452d29c1ac3f70ae934ccd05c5ee4ba6a469055c227c9ca41a6` |
| 1fe0 | 376729 | 192505 | 61853 | 8736 | `05b321975acfebf5b1bfaa751958a18bd6f596b2515fbdf769ba6324b0ef95cb` |

The minimal union now contains 5,860 handwritten lines with 12
CSR-only lines. Each mask has 3,124 generated event and command
bytes. All 468 minified bytes saved on 1000 are in runtime helpers,
now 21,806 bytes. Local CSR and SSR saved 134 and 136 gzip bytes
respectively under the standalone audit compressor.

### Paired gates with local binary helpers

The 45 compiler cases, both source audits (8,192 staged masks and
503 inventoried sources), 11 serving and compatibility cases,
formatting, strict Clippy and the registry passed. Chromium passed
20 host and streaming cases, seven adapter cases and two broader
browser cases. Arrows compare immediate with staged. Bold marks a
gate miss.

| Application | Cold gzip, bytes | Mount median, ms | Mount p95, ms | p95 change | Peak WASM, KiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| crm | 499848 → 517461 | 34.8 → 35.6 | 51.2 → 60.2 | **+17.58%** | 5696 → 5760 |
| crm-board | 415480 → 433234 | 18.0 → 18.4 | 34.2 → 31.9 | -6.73% | 576 → 576 |
| interactive-map | 416870 → 434623 | 20.2 → 19.2 | 38.3 → 38.5 | +0.52% | 768 → 768 |
| plan-review | 418481 → 433925 | 16.8 → 17.4 | 39.1 → 37.2 | -4.86% | 768 → 768 |
| ui-controls | 391873 → 409774 | 17.2 → 16.3 | 32.0 → 31.4 | -1.88% | 448 → 448 |
| canvas-board | 403050 → 423098 | 17.8 → 18.0 | 35.4 → 36.8 | +3.95% | 576 → 576 |
| viz-force-graph | 422019 → 439773 | 19.7 → 18.2 | 43.3 → 33.9 | -21.71% | 1024 → 1024 |

| Fixture | Mount p95, ms | Click p95, µs | Click p99, µs | Peak WASM, bytes |
| --- | ---: | ---: | ---: | ---: |
| Two actors | 30.57 → 32.81 | **90 → 95** | **125 → 160** | — |
| One actor | 30.49 → 30.885 | **95 → 110** | **165 → 195** | 393216 → 393216 |
| 8 actors | 34.05 → 30.995 | **80 → 90** | **115 → 135** | 2228224 → 2228224 |
| 32 actors | 59.145 → 61.955 | **85 → 95** | **115 → 150** | 8585216 → 8585216 |
| 64 actors | 100.135 → 105.53 | 100 → 105 | **120 → 140** | 16973824 → 16973824 |
| 32 actors, dense | 61.565 → 58.775 | 970 → 805 | 1270 → 980 | 8585216 → 8585216 |
| 100,000 sustained | — | 20 → 20 | 40 → 40 | 655360 → 655360 |
| First Paint end | — | **702 → 755** | 845 → 905 | — |

| Fixture | Update p95, ms | Update p99, ms | Peak WASM, bytes |
| --- | ---: | ---: | ---: |
| Grid 1,000 | 4.195 → 3.89 | 6.255 → 4.79 | 2686976 → 2818048 |
| List 100 | 1.88 → 1.855 | 3.215 → 2.78 | 655360 → 655360 |
| List 500 | 6.83 → 6.775 | 9.145 → 9.185 | 1638400 → 1703936 |
| List 2,000 | 29.89 → 29.92 | 32.645 → 33.77 | 5439488 → 5701632 |

| Fixture | Cold gzip, bytes | Mount p95, ms | Compile median, µs | Compile p95, µs | Peak WASM, bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| CSR | 390794 → 408696 | 36.5 → 33.8 | 13886 → 13879 | 15879 → 15754 | 655360 → 655360 |
| SSR | 427232 → 440151 | 38.2 → 38.8 | 17073 → 17045 | 18400 → 18630 | 655360 → 655360 |
| Site | 651589 → 665838 | 84.8 → 85.4 | — | — | 2031616 → 2031616 |

All cold-transfer checks passed. Canvas Board has 104 whole bytes
of headroom at +5%. The first site documents finished at 778 and
2 ms, with readiness at 916.4 and 158.2 ms. Both hydrated 208
patches without fallback or faults. The first document accounted
for much of the difference before the shell started.

Two-actor first clicks had medians of 80 and 85 µs and p95 of
165 and 155 µs. Later clicks had medians of 30 and 35 µs and p95
of 70 and 75 µs. Sustained means were 13.14 and 13.74 µs with
100,002 frames and zero live mappings on each side. Five groups
passed and four failed (CRM mount, two actors, sparse scale and
first Paint). The enforced run returned 101. Keep the immediate
default.

### Fresh broker replay after `3f0ea99`

The [broker control](../crates/wodget-ssr/tests/pre_stage6_browser/broker_replay_cost.mjs)
now also measures short traces with `cdp_staged_broker_batches`.
Each mount captures one real click, then replays the same 50-byte
actor frame with fresh tickets and successful acknowledgements. The
Rust harness checks frame equality across the 100 alternating pairs
in each series. This times input reservation, request copies, broker
execution, snapshots and reply checks. Capture, mount, actor, DOM
and paint are outside the interval.

The [ordinary counter](../crates/wodget-ssr/tests/pre_stage6_browser/click_batches.mjs)
uses the same interval boundaries in a separate Chromium session.
The paired columns give the median of within-pair differences in µs
per turn. Before and after use new mounts on either side of the long
series in each session.

| Series | Turns | Broker medians | Paired increase | Full click medians | Paired increase |
| --- | --- | ---: | ---: | ---: | ---: |
| Before | 2–10 | 2.778 → 3.889 | 1.111 | 26.667 → 31.944 | 4.444 |
| Long | 2–10 | 1.667 → 2.778 | 0.556 | 13.333 → 13.889 | 0.556 |
| Long | 11–100 | 0.722 → 1.389 | 0.667 | 10.639 → 11.250 | 0.500 |
| Long | 101–1,000 | 0.436 → 0.822 | 0.394 | 9.892 → 10.361 | 0.456 |
| After | 2–10 | 2.222 → 2.778 | 0.556 | 15.000 → 16.111 | 1.667 |

The initial short replay was slower in 88 of 100 pairs and the
ordinary short trace in 82. After warm-up the corresponding counts
were 59 and 66. In the separate hot control the paired median rose
by 342 ns and the p95 of batch differences by 409 ns relative to
immediate validation. The signed paired deltas describe these local
runs only. Differences between the replay and real click cannot be
assigned to a single component by subtraction. In particular, the
replay has its own JS encoder and never issues a DOM operation.
The extra transaction is visible even when warm. It leaves the
larger early gap in the full shell only partly explained.

## Credential request accounting after `b93c94e`

The [staged adapter](../src/backends/wasm/dom_shell/assets/staged/request_budget.mjs)
reports canonical sizes before asking for credentials. The [broker](../crates/fetch-broker-wasm/src/transport.rs)
returns the base charge and complete-neutral exemption for that attempt.
The browser supplies these fields to the existing masked injection
check. This removes a JS budget formula and another broker call after
Issue. The host still measures header and payload bytes and must
faithfully carry the receipt to the injection check. The browser
checks the limit and measurements before narrowing them to u32.

| Mask | Raw bytes | Minified bytes | Gzip | Handwritten lines | Minified SHA-256 |
| --- | ---: | ---: | ---: | ---: | --- |
| 1000 | 165713 | 86408 | 29596 | 3875 | `0cdd686537911e510d6c67f5da60e70e4ca8e8c6db4ac9de3587610953589789` |
| 1800 | 247764 | 126820 | 40925 | 5844 | `fe3878967ef9c4d10caefa6adcd961cffd25be1587503ca56437d24c6661c055` |
| 17e0 | 293469 | 151516 | 49931 | 6750 | `82d930f0bc91669fa27986baef65bdea2af3a473106f7fd1f0ac366318807dcb` |
| 1fe0 | 375540 | 191961 | 61678 | 8719 | `791ff039047912f7ec06012f0ad7ce6e7b206ad0d1e568a159326d6e53a7495b` |

The local reader consumes the broker observation tag and Enter slot.
It excludes network invocation decoding. The minimal union has 5,856
handwritten lines with 12 CSR-only lines. Each profile above includes
3,124 generated event and command bytes. The actor is unchanged.

| Candidate broker | Raw bytes | Gzip | SHA-256 |
| --- | ---: | ---: | --- |
| WASI | 349287 | 127819 | `96b73ab80bbb4e035a2963a0fbaaeef96fad22fb8282215b6a20857d5602cec8` |
| Import-free | 330557 | 120130 | `abe1706523f4158aff9bfc1f300a3f6dca7388fe393741c8d2e500de6dcd5492` |

The 12 ordinary transport checks passed, including rejection of
the extended tag. The candidate passed 131 native cases with one
ignored. The tests cover exact HTTP and field limits, overflow,
truncation, Wire relative paths and complete-neutral zero budgets.
The 45 compiler checks, both audits, 506 source pins, 11 serving
and compatibility cases, formatting, strict Clippy and registry passed.
The 20 Chromium host cases include 12 new synthetic requests spanning
direct, confined WASM and trusted JS. Each measures a successful
outbound request, checks exact admission, withholds a dispatch one
byte short and excludes credential acquisition on base refusal and an
oversized limit. Seven adapter and two broader Chromium cases also passed.

### Current comparison with credential receipts

Compare the immediate profile with the candidate from `87d3aef` on
matched inputs. The subsequent validation and retirement source
reorganization left all 20 captured artifacts byte-identical.
The compiler passed 46 focused cases including separate parsing of
11 source assets. The 507-source inventory, full staged mask audit,
11 serving and compatibility checks, formatting, lint and registry
passed. The [preceding section](#credential-request-accounting-after-b93c94e)
records the broker digests and browser checks.

| Mask | Handwritten JS lines | Minified JS bytes | Standalone gzip bytes |
| --- | ---: | ---: | ---: |
| Minimal CSR | 5833 → 3875 (−33.6%) | 126483 → 86408 (−31.7%) | 38890 → 29596 (−23.9%) |
| Minimal SSR | 8382 → 5844 (−30.3%) | 183437 → 126820 (−30.9%) | 52988 → 40925 (−22.8%) |
| Rich CSR | 10239 → 6750 (−34.1%) | 211904 → 151516 (−28.5%) | 61815 → 49931 (−19.2%) |
| Rich SSR | 12789 → 8719 (−31.8%) | 268700 → 191961 (−28.6%) | 76324 → 61678 (−19.2%) |

Line counts exclude blank lines and generated event and command
code. The minimal CSR and SSR variants share most of their source.
Together the candidate contains 5,856 handwritten lines. The long
functions flagged by the audit are the enclosing mount scope
(2,933 to 7,222 lines including nested declarations) and the
420-line early edit journal for SSR. The [source guide](../src/backends/wasm/dom_shell/ASSETS.md)
maps those scopes to the constituent handlers.

The local WASI broker grew from 313,752 to 349,287 raw bytes and
100,014 to 127,819 gzip bytes. The actor remained at 682,948 raw
and 252,287 gzip bytes. Standalone gzip uses the local audit
compressor. The tables below measure whole workload transfer in
Chromium, including required modules. Bold identifies gate misses.

| Application | Cold gzip, bytes | Mount median, ms | Mount p95, ms | p95 change | Peak WASM, KiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| crm | 499848 → 517419 | 34.4 → 34.4 | 49.9 → 49.0 | -1.80% | 5696 → 5760 |
| crm-board | 415480 → 433174 | 17.3 → 18.1 | 36.2 → 33.2 | -8.29% | 576 → 576 |
| interactive-map | 416870 → 434566 | 19.2 → 19.5 | 38.9 → 37.7 | -3.08% | 768 → 768 |
| plan-review | 418481 → 433895 | 17.1 → 18.4 | 35.8 → 33.9 | -5.31% | 768 → 768 |
| ui-controls | 391873 → 409802 | 16.1 → 15.7 | 33.6 → 31.5 | -6.25% | 448 → 448 |
| canvas-board | 403050 → 423126 | 18.1 → 18.4 | 35.2 → 33.4 | -5.11% | 576 → 576 |
| viz-force-graph | 422019 → 439717 | 19.4 → 18.8 | 37.8 → 32.5 | -14.02% | 1024 → 1024 |

| Fixture | Mount p95, ms | Click p95, µs | Click p99, µs | Peak WASM, bytes |
| --- | ---: | ---: | ---: | ---: |
| Two actors | 33.18 → 32.525 | **90 → 100** | **150 → 215** | — |
| One actor | 31.225 → 31.9 | **85 → 95** | 135 → 145 | 393216 → 393216 |
| 8 actors | 35.065 → 32.355 | **80 → 85** | 155 → 140 | 2228224 → 2228224 |
| 32 actors | 56.565 → 56.13 | **85 → 100** | **110 → 130** | 8585216 → 8585216 |
| 64 actors | 102.285 → 108.69 | **95 → 110** | **115 → 145** | 16973824 → 16973824 |
| 32 actors, dense | 66.95 → 67.235 | 985 → 790 | 1535 → 1070 | 8585216 → 8585216 |
| 100,000 sustained | — | **15 → 20** | 35 → 35 | 655360 → 655360 |
| First Paint end | — | **937 → 1005** | **1045 → 1171** | — |

| Fixture | Update p95, ms | Update p99, ms | Peak WASM, bytes |
| --- | ---: | ---: | ---: |
| Grid 1,000 | **3.94 → 4.145** | 5.235 → 5.49 | 2686976 → 2818048 |
| List 100 | **1.725 → 1.92** | **2.5 → 2.825** | 655360 → 655360 |
| List 500 | 6.9 → 7.02 | **8.455 → 10.035** | 1638400 → 1703936 |
| List 2,000 | 29.035 → 29.82 | **32.205 → 35.715** | 5439488 → 5701632 |

| Fixture | Cold gzip, bytes | Mount p95, ms | Compile median, µs | Compile p95, µs | Peak WASM, bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| CSR | 390794 → 408723 | 37.3 → 37.1 | 15022 → 15012 | 16701 → 17267 | 655360 → 655360 |
| SSR | 427232 → 440109 | 36.3 → 37.5 | 17039 → 17097 | 18487 → 18727 | 655360 → 655360 |
| Site | 651589 → 665814 | **76 → 83.9** | — | — | 2031616 → 2031616 |

The seven application mount p95s improved by 1.8–14.0% in this
run. Their cold bundles grew by 3.52–4.98%. Canvas Board had 76
whole compressed bytes of headroom. Timings vary across runs. The
previous comparison missed the CRM mount limit.

The first two-actor click had median 80 → 85 µs and p95 150 → 195 µs.
Later clicks had median 30 → 35 µs and p95 65 → 80 µs. The dense
32-actor case improved at both percentiles while sparse cases missed
at least one interaction limit. Across 100,000 clicks the mean rose
from 12.39 to 13.11 µs. Both profiles had median 10 µs, p99 35 µs,
100,002 frames and zero live mappings. The sustained p95 moved by a
single 5 µs clock increment. The gate applies to that measurement.

The first site pages hydrated 208 patches with no fallback or faults.
First readiness was 181.5 → 167.8 ms. Site p95 was 76.0 → 83.9 ms,
0.3 ms above the allowed 83.6 ms. Three groups passed (applications,
startup and compilation). Six failed (large updates, two actors,
scale, sustained clicks, first Paint and site). The enforced command
returned 101. Retain the immediate default.

### After the decision conversion

The [conversion review](pre-stage-6c-conversion.md) maps each decision
to the staged implementation and identifies remaining host assumptions.
This comparison keeps three distinct points in order. The first is the
immediate rollback profile, the second is the staged profile at the
[audit baseline](#current-comparison-with-credential-receipts) and the
third is the converted staged profile. The compiler reports nonblank
handwritten lines excluding generated event and command codecs.

| Main shell | Handwritten JS lines | Minified JS bytes | Standalone gzip bytes |
| --- | ---: | ---: | ---: |
| Minimal CSR, 1000 | 5833 → 3875 → 3682 | 126483 → 86408 → 80906 | 38890 → 29596 → 28206 |
| Minimal SSR, 1800 | 8382 → 5844 → 5262 | 183437 → 126820 → 111990 | 52988 → 40925 → 37775 |
| Rich CSR, 17e0 | 10239 → 6750 → 6307 | 211904 → 151516 → 137655 | 61815 → 49931 → 46344 |
| Rich SSR, 1fe0 | 12789 → 8719 → 7887 | 268700 → 191961 → 168778 | 76324 → 61678 → 56213 |

The union of the two minimal staged shells is 5,274 handwritten lines
including 12 unique to CSR, down 582 (9.9%) from 5,856. The minimal
CSR reduction alone is 193 lines (5.0%). The union excludes optional
modules. These figures measure code volume. They cannot establish
a formal guarantee or quantify the remaining decision complexity.

The document editor loads separately. Its complete JS module including
the wrapper measures 55,984 → 33,307 raw bytes and 1,375 → 803 nonblank
lines (−41.6%). These counts concatenate the 21 source fragments for each
profile in compiler order. They are outside the four main-shell counts.

| Release broker | Raw bytes | Standalone gzip bytes | SHA-256 |
| --- | ---: | ---: | --- |
| Immediate, WASI | 313752 | 100014 | `577f25691c8145cf871467e20c64f99715073d01f7d7a94b5380f577967d1a9f` |
| Core, WASI | 526093 | 201218 | `57fbb38fbd0967cdb49909e5863bd5cad4c6726c3ee6eeecc2fec33e0e8a563e` |
| With editor, WASI | 572927 | 216575 | `70c456a90fbd3a39a14d447e454e7b7259f5be38b35076d3498da0a006808389` |
| Core, import-free | 510117 | 194466 | `02ab9edfd3a063f7029138aafb034193865aeee10fecdd786f4e75218e75c5d0` |
| With editor, import-free | 556940 | 209842 | `053ec31382a9ad79f9a729a2a7f844252cdc519352fb7c043152089490cc4d5a` |

The core WASI broker added 73,399 standalone gzip bytes relative to
the previous staged broker (127,819). Including editor semantics adds
another 15,357 bytes. The browser measures transfer for the actual
workload. Standalone gzip sizes use .NET GZipStream at Optimal and
are useful for attributing growth across files.

#### Reproducing the conversion measurements

Build from `crates/fetch-broker-wasm` with
`cargo rustc --lib --locked --features candidate-core --release --target wasm32-wasip1 --target-dir target/core -- -C link-arg=--compress-relocations`.
Use `candidate-host` and `target/candidate` for the editor-enabled
build. Substitute `wasm32-unknown-unknown` for the import-free sizes.
Keep the immediate broker and actor fixed in their original target
directories. From the repository root in PowerShell run

```powershell
$env:WODGET_TEST_CORE_HOST='1'
$env:WODGET_ENFORCE_6C_GATES='1'
$env:CARGO_BUILD_JOBS='2'
cargo test --locked --manifest-path crates/wodget-ssr/Cargo.toml --features candidate-host --test pre_stage6_browser -- --ignored cdp_staged_large_updates cdp_staged_scale paired_click_paint paired_applications paired_startup paired_site paired_compilation cdp_staged_measure_mounted cdp_staged_sustained --test-threads=1 --nocapture
```

Use the dedicated editor-enabled parity fixtures for editor behavior.
The measurements use the core WASI broker for pages without a document
editor. They do not estimate editor latency. The paired suite enforces
+5% for transfer, compilation median and interaction p95, and +10% for
compilation p95, mount p95, peak memory and interaction p99. Each gate
compares a staged result to the immediate measurement in this run.
Historical timings come from separate runs. Other local build activity
and timing variability limit comparison of absolute times between runs.

#### Matched results

**49 of 74 passed, 25 missed. Promotion remains blocked.** The
previous staged run passed 57. No transfer comparison met the 5%
limit. All seven application mount p95 gates passed. CRM Board, UI Controls
and Canvas Board each grew by one 64 KiB memory page, exceeding
the memory limit for their small baselines.

| Gate | Pass | Miss |
| --- | ---: | ---: |
| interaction p95 | 7 | 5 |
| interaction p99 | 8 | 4 |
| peak WASM bytes | 17 | 3 |
| mount p95 ms | 15 | 1 |
| compiler median us | 1 | 1 |
| compiler p95 us | 1 | 1 |
| cold gzip bytes | 0 | 10 |

Each arrow runs from immediate to converted. Bold values missed their
limits. A dash means that fixture does not report that metric.

| Application | Cold gzip, bytes | Mount median, ms | Mount p95, ms | p95 change | Peak WASM, KiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| crm | **499848 → 586762** | 37.8 → 42.7 | 62.3 → 58.4 | -6.26% | 5696 → 5824 |
| crm-board | **415480 → 503316** | 19.4 → 20.8 | 38.6 → 36.6 | -5.18% | **576 → 640** |
| interactive-map | **416870 → 504593** | 22.4 → 22.7 | 41.5 → 40.0 | -3.61% | 768 → 832 |
| plan-review | **418481 → 503717** | 20.9 → 22.6 | 40.8 → 42.9 | +5.15% | 768 → 832 |
| ui-controls | **391873 → 481158** | 29.0 → 28.5 | 54.3 → 55.4 | +2.03% | **448 → 512** |
| canvas-board | **403050 → 494287** | 31.0 → 33.0 | 48.3 → 52.0 | +7.66% | **576 → 640** |
| viz-force-graph | **422019 → 509787** | 39.7 → 38.8 | 66.2 → 61.0 | -7.85% | 1024 → 1088 |

| Fixture | Mount p95, ms | Click p95, µs | Click p99, µs | Peak WASM, bytes |
| --- | ---: | ---: | ---: | ---: |
| Two actors | 31.075 → 32.755 | **90 → 95** | **150 → 170** | — |
| One actor | 32.4 → 32.42 | **95 → 100** | **190 → 215** | 393216 → 393216 |
| 8 actors | 32.72 → 34.87 | **100 → 130** | 290 → 280 | 2228224 → 2293760 |
| 32 actors | 75.545 → 75.91 | **100 → 115** | **170 → 200** | 8585216 → 8585216 |
| 64 actors | 133.265 → 133.155 | 115 → 120 | 210 → 215 | 16973824 → 17039360 |
| 32 actors, dense | 65.785 → 65.17 | 1210 → 910 | 2010 → 1360 | 8585216 → 8585216 |
| 100,000 sustained | — | 20 → 20 | **50 → 65** | 655360 → 655360 |
| First Paint end | — | 1356 → 1312 | 1651 → 1656 | — |

| Fixture | Update p95, ms | Update p99, ms | Peak WASM, bytes |
| --- | ---: | ---: | ---: |
| Grid 1,000 | 4.615 → 4.53 | 6.13 → 6.175 | 2686976 → 2818048 |
| List 100 | **2.075 → 2.29** | 2.94 → 2.995 | 655360 → 655360 |
| List 500 | 10.445 → 10.675 | 12.025 → 12.155 | 1638400 → 1769472 |
| List 2,000 | 65.315 → 65.015 | 70.04 → 68.92 | 5439488 → 5701632 |

| Fixture | Cold gzip, bytes | Mount p95, ms | Compile median, µs | Compile p95, µs | Peak WASM, bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| CSR | **390794 → 480079** | 50.3 → 52.8 | 38279 → 40102 | 80263 → 82969 | 655360 → 655360 |
| SSR | **427232 → 508267** | **38.5 → 44** | **33978 → 52798** | **52876 → 97582** | 655360 → 655360 |
| Site | **651589 → 733841** | 562.4 → 353.7 | — | — | 2031616 → 2097152 |

#### Review and interpretation

The [review record](pre-stage-6c-conversion.md#review-findings-and-fixes)
lists the fixes. Native broker tests passed 159 cases with one ignored.
One earlier 500-step scaling run measured a 3.34 late/early ratio against
a limit below 3.0. Subsequent runs passed with the same threshold.
The compiler ran 46 focused checks, including the 664-source inventory,
and an independent emitted-size audit. The staged mask comparison
covered 8,192 combinations. The 11 serving and compatibility checks,
20 staged browser checks, nine parity checks and two lazy adapter
checks passed. Two initial local Chromium fixture connections timed
out during concurrent compilation. Both passed in the sequential rerun.
Formatting, strict lint and the C1 registry passed.

The initial application comparison stopped before sampling because it
expected changed modules to have the same hash. The corrected fixture
checks each profile's actual bytes, digests, features and paths. A separate
browser check caught a change in the HTTP 503 error string. The reported
application measurements come from the rerun after restoring the message.
One attempt timed out opening the fourth application's local page.
All seven application pairs were then collected together in a fresh run.
The other eight workloads use the unchanged shell without lazy adapters.
Each pair used the same fixture and actor. The compiler measurement
includes attachment. The samples reflect this Windows host and local
Chromium. Site navigation was especially variable. Its median rose from
201.9 to 217.3 ms while its p95 fell.

The dense case improved at both tails. Small event dispatch and sustained
p99 remain concerns. This run changes decoding, work distribution, binary
size and host calls together. It cannot identify the cost of a boundary
crossing in isolation. The next useful comparison is the same staged
protocol with matched feature-specific broker builds, tracking transfer
and working memory alongside p95 and p99. Keep the immediate profile as
the default. These checks are C1 evidence only.

## Promotion ledger

| Increment | Evidence and remaining decision |
|---|---|
| 6C.0 | Pinned local 6B artifacts. Preserve the distinction between the local broker and the published catalog. Matched immediate and staged comparisons above. |
| 6C.1 | Native frame validation, staging, failure and handoff cases passed. |
| 6C.2 | Selected bounded ranges for long text. One acknowledgement per batch. The timer recording fixture now exercises the live CSR protocol. |
| 6C.3 | Integrated isolated CSR, generated native event writers, named startup and DOM functions, Rust counter publication and ticket-bound nested input. A nested event requiring a new synchronous turn still stops the mount. Retain that compatibility decision for rollout review. The click gate remains open. |
| 6C.4 | Rust owns live handles, observation ordering, relay drain, direct and confined live stream credits, attempts, actor reply admission and mutation uncertainty. Direct and confined drivers share dispatch, packet reads and the broker's failure disposition. Rust checks credential declarations and supplied masks. Rust charges each buffered packet to the live attempt. Rust authorizes single-result chunk decoding after EOF. The broker also selects direct Wire v2 status effects and body directives. The candidate returns the base charge for credential injection after checking the browser byte measurements. |
| 6C.5 | Staged replay, adoption, rejection and recovery cases passed. Prebind fragment admission now uses the staged channel. The callback fixture covers replacement before asynchronous context validation. Continue checking activation and host adapter behavior. |
| Decision conversion | [49 of 74 gates passed](#after-the-decision-conversion). All ten transfers, three memory peaks, nine interaction tails, SSR mount p95 and both SSR compiler metrics missed. See the [decision map and review](pre-stage-6c-conversion.md). |
| 6C.6 | **Do not promote.** Retain the immediate default and its caches, pins and rollback path. The 40,000-byte CSR and 4,000-line targets have been retired. The performance gates and decision review still apply. |

The following checks remain before replacing the immediate profile.

1. Move remaining deterministic decisions into Rust and review
   the browser facts each transition still relies on. Keep measuring compressed transfer
   including the broker and loaded adapters on the application corpus.
2. Close the repeated small-click tail regressions. Separate cold
   function setup from steady-state work. Retain the independent
   renderer trace to distinguish paint timing from handler cost.
3. Review budget checks, nested input
   and actor failure behavior. Repeat the local corpus and site
   measurements after changing the projection or registration.
4. Reconcile release build provenance, freeze the version and review
   trace differences, activation and recovery together. Only then
   replace the isolated profile and remove superseded interpreter code.

These measurements cover local synthetic fixtures. C1 evidence retains
the host, browser, engine, CSP and server assumptions in
[the contracts](contracts.md), including W-A1 through W-A5 and applicable
F-A1 through F-A6. No proof status or production acceptance changes.
