# Wodget language release and security workstreams

The next release should let authors build useful apps against a stable language.
Keep the web/SES and shared-VM backends supported. Use 6C for isolated
authoring builds and run browser qualification in parallel. After the
language freeze, concentrate formal work on the decisions
that protect app data and authority. Full language correctness is a longer-term goal.

This is the working backlog. The release sequence and backend hold reflect the
owner's direction. Feature cut lines and example syntax below are proposals for
review. An unchecked task needs evidence on the integrated revision, even when
part of it already exists on a branch. Close a task with a change reference,
the cases run and any scope exclusions. Use local synthetic examples.

## What can ship independently

| Decision | Required evidence | Can proceed while |
| --- | --- | --- |
| Stabilize the language | Agreed features, conformance cases, A1 provider interchange, A12 working Wodget split-screen viewer, compatibility report, tooling and release rehearsal | 6C performance recovery and new proofs are pending |
| Qualify 6C on a supported configuration | Integrated behavior, measured performance, compatibility and rollback evidence for that configuration | Both older backends remain available |
| Consider retiring either backend | Real Safari, Firefox and Opera 6C coverage plus a replacement for that backend's supported use cases, migration and an explicit decision | The language stays frozen |
| Extend security proofs | Frozen rules for the property, registered scope, authorization and executable correspondence | Unrelated language semantics remain outside the proof |

**Next on integration** — Review the [D1–D4 Chromium evidence](d3-viewer-prototype.md)
and select the shipping host profile at R1.
C4 joined `main` at `cec550c`. Continue the [human accessibility review](accessibility-evidence.md#human-review-still-open)
in parallel. Use the [workflows and L4 conformance cases](language-conformance.md)
for ongoing browser and security review on the same source tree. Exercise changes
against the staged isolated path, immediate rollback and both older backends.
Keep browser infrastructure work moving during integration. A missing browser
blocks retirement. Existing supported configurations can still ship.
An actual regression on a shipping configuration is still a release issue.

## Integration map

| Starting point | What is there | Integration task |
| --- | --- | --- |
| `main` at `0a28ef7` | LSP/MCP, existing language and proposed extensions | Use as the authoring baseline. Preserve editor behavior in every feature change. |
| `feat/static-css-wcag-tooling` at `1425ec9` | Scoped styles, tokens, static and browser checks, UI primitives and hydration changes | Reconcile with main and review remediation cases. Inventory the remaining gaps in the combined CSS/i18n spec. |
| `codex/pre-stage-6c-dom-shell` at `20e9771` | Includes 6B at `d0a3b10`, staged broker, opt-in shell and Chromium evidence | Integrate main into the staged line. Keep the previous isolated profile as the release fallback. Avoid applying 6B twice. |

The table records the original branch inputs. CSS/WCAG joined the editor
baseline at `6f97e67`. The 6C merge followed at `6456ac6`. The owner selected 6C for isolated CLI, editor and
MCP development builds to reduce the JavaScript audit surface. Keep measured
regressions visible in B4. The [runtime guide](wasm-target.md#selecting-the-isolated-runtime)
documents the matching broker, shared VM and immediate rollback. The Rust
emitter retains its existing compatibility default for direct callers.

## L. Define the stable language surface

- [x] **L1 · Inventory and scope.** [Inventory and recommended scope](language-inventory.md)
  against main `0a28ef7`, CSS `1425ec9` and 6C `20e9771`. The [evidence](language-freeze-evidence.md)
  covers 145 example/library files, 39 compiler probes and eight runtime cases.
  A clean main build reproduced the diagnostics and generated inputs.
  L3 covers the six discrepancies on integrated targets. R1 decides which proposals
  to accept.
- [x] **L2 · Author workflows.** Capture a baseline in the CRM list, an editable
  form with date and money fields, and a report combining grouped records,
  charts and markdown. Record workarounds, missing operations, unclear
  diagnostics and accessibility gaps. Add before/after examples for the
  syntax review and reuse the same programs for release acceptance.
  The [Sales desk baseline](language-conformance.md#l2--sales-desk) uses one
  [runnable app](../fixtures/language/workflows/app.wodget) and exercises
  the workflows together. Keep the field-error and keyboard review open for
  accessibility acceptance. Markdown coverage is limited to generated source.
- [ ] **L3 · Shared conformance cases.** For every accepted feature record
  source, policy, expected type, value or diagnostic, observable effects,
  applicable limits and expected data/control flow. Exercise web, shared VM,
  isolated 6C, immediate rollback and SSR/hydration where relevant.
  Use independent expected results so two backends agreeing on a mistake
  cannot pass. Record unsupported combinations explicitly.
  - [x] Start with the [six L1 cases and eight controls](language-conformance.md#l3--collection-and-text-bounds).
    Run the native and Chrome matrix in the browser CI job. Keep the known
    differences separate from the proposed results.
  - [x] **L3.1 · Rejection and health.** Require a fresh diagnostic, unchanged
    state and a successful readback. Check host errors on mount and after
    each interaction. [Exercise rollback](language-conformance.md#l31--rejection-and-runtime-health)
    across all backends and the WASM history limit.
  - [x] **L3.2 · Independent gates.** [Baseline, strict and release](language-conformance.md#l32--acceptance-modes)
    have separate criteria. Check an exception, a repaired result and a
    stale inventory. Report all six differences across the matrix.
  - [x] **L3.3 · Workflow regressions.** Wait for the four submission
    acknowledgments, check one main landmark and force a group to disappear
    and return in nonalphabetical order in the [same app](language-conformance.md#l33--workflow-checks).
  - [ ] Extend the matrix to each feature accepted at R1. Require the release
    gate to pass with an empty exception inventory for the frozen rules.
- [x] **L4 · Align runtime bounds and failures.** Use the [six differences](language-freeze-evidence.md#where-the-runtimes-disagree)
  reproduced in L3. Pin invalid arguments for `chunk`, `take`, `drop`,
  `item_at` and `substring`. Reject oversized `split` results without truncation.
  Distinguish valid absence from invalid input. Check default, overridden
  and complete profiles separately from wire limits. Compare the full app
  outcomes, error paths and state after rejection on each applicable target.
  [Operation rules and migration notes](language-conformance.md#l4--operation-rules-and-migration)
  cover the changed outcomes. The release gate requires zero exceptions.
- [x] **L5 · Align the guide, compiler and tools.** Replace retired document
  helpers in the [guide](developers/language.md#reusable-collection-and-document-helpers) with current library and
  adapter examples. Check runnable snippets and intentional failures in CI.
  Cross-check builtin names, callback signatures and target availability across
  parser, module resolution, checker, LSP and MCP. Protect existing user names
  and give targeted diagnostics for unsupported callbacks and ambiguous
  subtraction. Resolve aliases before assigning new syntax or WIR tags.
  The existing CI test job exercises the [published fragments](../tests/language_guide.rs)
  and [compiler and editor cases](../tests/language_calls.rs). MCP exposes
  [the same signatures](editor-integration.md#looking-up-language-calls).

**Definition of done for a feature.** Include parser, checker, formatting and
round trips, typed lowering, flow analysis, target implementations, diagnostics,
editor completion/hover and MCP output where relevant. Add positive, rejection,
limit and compatibility cases. Update the guide and [editor integration](editor-integration.md).
Update contracts and the systems registry when a boundary changes. Keep existing
formal and release CI gates active throughout development.

## P. Standard library

Follow the [two-tier library proposal](stdlib-and-datetime-spec.md). Start P1
and P2 after L1. Package work can proceed alongside pure builtin work.

- [x] **P1 · Pure core.** [Semantics and examples](functional-language.md#pure-core). Reconcile existing conversions, named types, date
  parts and zone handling with the proposed Instant, Date, Time, Text, Parse
  and Math APIs. Specify namespace resolution, invalid input, rounding,
  overflow, Unicode indexing and output bounds. Cover leap days, month-end,
  malformed input, exact decimals and multibyte text across targets. Demonstrate
  checked subtraction and integral scaling in a line total, day and month
  arithmetic in a date picker, checked instant offsets and differences, and
  bounded prefix, suffix, trim and literal replacement in a validated form.
- [x] **P2 · Package resolution.** [Offline resolution and evidence](functional-package-decisions.md#p2-offline-standard-packages). Specify `use std/...` names, collisions,
  versions, digests, offline resolution and diagnostics. Keep dependency
  selection explicit in the manifest. Importing a library must not grant
  network, storage, time or credential authority. Reject unresolved or
  incompatible packages before execution. Check zero imports and bounded
  input, work and output for confined packages.
- [x] **P3 · First packages, after P2.** The [offline editor and Sankey
  Studio](standard-package-examples.md) use `std/markdown` and `std/charts`.
  The explicit-binding comparisons cover output, approvals, flow reports,
  deferred hydration, SSR replay and cold bytes. Empty selections and unused
  imports preserve the ordinary shell and WIR. Chromium covered shared, immediate and staged WASM
  embeds. Web/SES and standalone builds reject package manifests with
  `STD_TARGET`. Only Sankey is in the initial chart catalog.
- [ ] **P4 · Remaining catalog.** Trial `std/csv` if the L2 report requires it.
  L1 recommends deferring `std/tz`, `std/encoding` and `std/json_schema`. For selected packages
  pin data versions, test DST ambiguity, malformed records, invalid encodings
  and schema depth respectively. Publish the rest as follow-up package work
  using P2 without changing language syntax.

## F. Functional programming ergonomics

Use the [collections proposal](recursive-types-and-collections-spec.md) and
L2 examples to choose syntax. Start with common transformations that keep
functions pure and authority explicit.

- [x] **F1 · Reconcile existing operations.** [Decisions](functional-package-decisions.md#f1-existing-operations). Test `take`, `drop`, `distinct_by`,
  `zip_with`, `fold`, `map_indexed` and `flatten` before adding equivalents.
  Preserve equal-length `zip_with`. Decide whether shortest-list `zip` is
  useful as a separate operation. Compare `unique_by` with `distinct_by`.
  Pin negative counts, unequal lists, duplicate keys and empty input.
- [x] **F2 · Syntax prototypes, after L2.** [Trial results](functional-package-decisions.md#f2-syntax-trials). Start with [shallow record updates
  and expression-local bindings](language-inventory.md#example-syntax-to-evaluate-in-f2).
  Preserve calls like `let(x)` and distinguish record copies from `patch<T>`.
  Trial named function shorthand, pipelines and match destructuring separately.
  Rewrite two real examples in each candidate style. Document precedence,
  lexical scope, type inference, evaluation order, error spans and formatter
  output. Choose the smallest useful set. Prefer lowering into existing typed
  constructs, with no duplicated evaluation, new captures or hidden effects.
- [x] **F3 · Collections and options, after F1.** [Implemented operations, F2 local expressions and trials](functional-language.md). Start with `map_option`,
  `and_then`, `filter_map`, `flat_map` and `group_by`. Check short-circuiting,
  absence and fallible callbacks. Trial `partition` and `index_by` on L2
  workloads. Defer `scan` and `map_accum` unless a second workload needs them.
  Specify stable ordering and duplicate-key policy, test value and cardinality
  flows, and charge outputs before allocation. Separate normal limits from
  large synthetic scaling tests. No silent truncation.
- [ ] **F4 · Release decision on recursion.** Evaluate a nested filter and a
  tree view. Treat recursive types, bounded tree folds and recursive views
  as a separate proposal unless L2 establishes a release need. If accepted,
  require positivity, codec and depth limits, flow summaries, keyed view
  identity and recovery cases before freeze. Keep unrestricted recursion and
  first-class authority-bearing closures out of the proposed first cut.

## C. CSS, accessibility and author tooling

- [x] **C1 · Integrate the adjacent work.** [Integrated review and exclusions](css-wcag-integration.md)
  on `14d296f` include the authoring round trip and explicit Chromium gates.
  Compare the branch with the
  [CSS, i18n and accessibility proposal](css-i18n-a11y-spec.md). Review the
  actual CLI flags, tokens, scoped styles, overlays, primitive library and
  static rules. Track gaps separately for locale tables, RTL, missing
  primitives and editor fixes. Resolve AST, parser, formatter, CLI and
  LSP/MCP conflicts against main. Keep stricter checks opt-in for old apps.
- [x] **C2 · Preserve behavior across emitters.** [Chromium matrix and limits](accessibility-evidence.md#measured-browser-scope).
  Run scoped style, strict
  CSS, accessible name, keyboard, contrast, zoom and reflow regressions.
  Check multi-actor styles, overlays and SSR adoption. Port live-region
  deferral into staged publication and check no premature or duplicate
  announcement on confirmation, rejection and fallback. Keep shell assets
  auditable as separate files. Record the 6C results under B2.
- [x] **C3 · Make reports actionable.** [Tooling checks](accessibility-evidence.md#static-checks-and-author-feedback)
  and automated keyboard and accessibility-tree checks are covered.
  Verify `--strict-css`,
  `--a11y-report` and `--require-wcag-aa` across supported entry points.
  Reconcile source locations and suggested fixes in CLI, LSP and MCP.
  Keep static diagnostics, measured browser results and scoped human
  review separate.
- [ ] **C3a · Complete [human review](accessibility-evidence.md#human-review-still-open).**
  Check keyboard-only and assistive-technology workflows in the L2 apps,
  including speech during replay and fallback. Record observations and
  remaining gaps in the accessibility ledger.
- [x] **C4 · Resolve locale scope.** [Analysis and build contract](c4-locale-scope.md).
  C4.1 and C4.2 align pinned currency formatting and nominal zone/currency
  conversions. C4.3 selects one document language and direction per build.
  The Chromium workflow checks English and Arabic across Web, WASM and SSR
  with explicit en-US formatting. Keep human review in C3a and browser
  qualification in B3.
- [ ] **Later multilingual release.** Evaluate catalog syntax, typed
  placeholders and interpolation flow, locale-specific plural and number
  tables, and live switching against a concrete translation workflow.

## T. File and binary transfer

Freeze a reusable file capability contract. Require two independent demonstrations
before R2, a provider swap without author changes and a working split-screen
viewer written in Wodget. A reference application can block the freeze without
making its domain types, service or workflow part of the language.
See the [implementation spec](file-binary-transfer-spec.md) and
[design decisions](t1-file-transfer-design.md).

- [x] **T1 design study and T1.1** at `0c5e522` and `48c4cc4`. Qualified types,
  placement, editor diagnostics and a non-emitting attachment trial.
- [x] **T1.1a · Scope correction.** Keep `local::file` as the sole transfer
  type. Remove public upload grants. Check the [two-capability trial](t1-upload.wodget.txt)
  independently of the [attachment example](t1-attachment.wodget.txt).
  [Regression cases](../tests/file_transfer_design.rs) cover removed syntax,
  author names, projections, placement, modules and editor support. Emission
  remains disabled. No provider, runtime or file IO is installed.
- [x] **T1.2 · Ports and mediation.** [Non-emitting review](t1-transfer-review.md)
  checks exact local paths, actor grants,
  provider plans and independent approval. Enumerate each network step,
  destination, credential policy, disclosure and control dependency, including
  hidden adapter steps. Reject unmodeled paths and automatic effects from
  picker delivery. Derive diagnostics and operator reports from the same plan.
  Unmodeled compositions fail closed. The paired profile handles installation and dispatch.
- [x] **T1.3 · Ownership and dispatch.** The [Rust core](../crates/transfer-core/src/lib.rs)
  implements both [state machines](t1-transfer-lifecycle.md), private attempt
  authority, accounting, revocation and bounded cleanup. [Decision traces](../crates/transfer-core/tests/lifecycle.rs)
  exercise commit and callback races. No shipping path can invoke the model.
- [x] **T1.4 · Runtime handshake.** Reopened after review of ee089bf and
  closed after the four gates below, independent review and regression
  fixes. [Evidence and limits](t1-runtime-handshake.md) cover the two
  example programs with synthetic host facts. Shipping emission stays disabled.
  - [x] **T1.4a · Author execution (1, 4).** Derive typed picker delivery,
    state writes, retained roots, invocations, suspended continuations and
    rendered values from the reviewed program. Cover cancellation, failure,
    timeout and empty selection as well as success.
  - [x] **T1.4b · Recovery and cleanup (2, 5, 6, 7).** Preserve settled
    evidence through failed commits and retirement. Drain after closure and
    preparation failure. Exercise stale aliases and immediate reuse after
    oversized input without pinning a picker, action or budget.
  - [x] **T1.4c · Runtime pairing (3).** Bind compiled program, actual IR,
    shell, helper and CSP profile before activation. Enforce shell integrity
    before evaluation and reject mixed deployments before mount.
  - [x] **T1.4d · Conformance (8).** Run both reviewed examples on SES,
    static Web, shared and immediate VM and staged 6C. Check paired SSR,
    adoption, fallback and replay denial. Compare disabled-feature artifacts
    with an independently built pre-handshake baseline.
- [x] **T2 · Accessible selection.** Reopened after review of `8374ae7`
  and closed after independent review and regression testing of the
  [opt-in picker](t2-selection.md) on all five paths in Chromium.
  Human and cross-browser acceptance remain open.
  - [x] **T2.1 · Compiler and execution integrity (1, 2).** Limit a keyed
    removal to one release of the clicked file through settlement. Preserve
    static and dynamic disabled conditions in rendering and execution.
    Reject unsupported control semantics during packaging.
  - [x] **T2.2 · Settlement and reconciliation (3, 4).** Complete release,
    recovery, disposal and UI reconciliation before external observation.
    Derive keyed controls from committed rows and live identities. Exercise
    throwing observers, cancellation, stale aliases and rollback.
  - [x] **T2.3 · Accessibility and browser conformance (5, 6).** Present
    remaining count and byte capacity, including recovery at full capacity.
    Exercise trusted pointer and keyboard input during streaming and delayed
    adoption, then require a fresh gesture after adoption or fallback.
- [ ] **T3 · Binary transport.** [Reviewed network packages](t3-transport.md)
  bind a committed action to one file and either direct POST or bounded
  prepare, PUT and confirm. Keep descriptors private. Check both protocols
  on five Rust projection paths and in WebStatic Chromium over loopback TLS.
  Reject unsupported input types and malformed result shapes, enforce public
  ID and URL limits, and serialize selection during the upload.
- [x] **T4 · Integration evidence.** [A1 transport evidence](t4-provider-interchange.md)
  covers direct HTTP, S3-compatible storage and a second signed PUT service
  with identical author source. Compare bytes, routes, disclosures and public
  outcomes across the five paired paths in Chromium. Keep signing and object semantics provider-owned.
  - [x] **T4.1 · Complete request evidence.** Reject duplicate JSON fields,
    unauthorized headers and mismatched preflight targets. Mutate each
    independently and check that no additional disclosure is accepted.
  - [x] **T4.2 · Selection isolation.** Count every request start from
    selection through the trusted Upload event, including asset fetches
    and delayed starts. Keep only bounded, sanitized evidence.
  - [x] **T4.3 · Public projections and disposal.** Check observer and text
    shapes at delivery, reject unexpected fields and binary values, require
    one physical drop and check post-acknowledgement resource counts.
- [x] **T5 · Effect safety.** [Effect traces](t5-t7-transfer.md#t5--effects-and-recovery)
  check dispatch count, cancellation, timeout,
  uncertainty, rollback, late events, teardown and recovery after a failed
  view. Leave durable resolution and retry decisions to D1.
- [x] **T6 · Conformance and tooling.** [A1–A9](t5-t7-transfer.md#evidence-map)
  distinguish the paired evaluator, browser projections and shipping paths.
  Maintain LSP, MCP, CLI, flow review and migration guidance. Require
  explicit Chromium runs with shutdown and independent request evidence.
  Shipping actors and general streaming SSR remain separate deployment gates.
- [x] **T7 · Independent local operations.** [Reviewed local profiles](t5-t7-transfer.md#t7--independent-local-operations)
  admit bounded UTF-8 reading and
  user-activated export separately. Check provenance through derived text and
  ordinary network calls. An upload-only deployment gains neither permission.

### Transfer remediation after full-family review

The full-family review reopened T1.2–T1.4, T2, T4, T5 and T7, with T6
still open. The following remediation tasks track the resulting 15 findings.
[Regression requirements](t5-t7-transfer.md#full-family-regression-requirements)
define the acceptance checks. The independent follow-up review added
retention and release flow controls, release rollback, stricter projection
checks, keyboard remount, cancellation reuse and combined request counting.

- [x] **T5.1** (1, 3) Preserve live events across URL cleanup. Retire before
  polling and test simultaneous deadlines and owner loss.
- [x] **T5.2** (4, 5) Publish each terminal result once across frameless
  failures, rejected views, recovery and retirement, including save.
- [x] **T7.1** (2) Reconcile expired save acknowledgements with physical
  revocation and URL capacity. Exercise delayed and duplicate replies.
- [x] **T1.5** (6, 7) Check save activation types and require review of
  native displays, announcements and cancellation-dependent protocol steps.
- [x] **T2.4** (8, 9) Restore focused remount and committed status feedback
  for all native profiles. Test rejection and keyboard recovery.
- [x] **T7.2** (10, 15) Preserve surviving identities on release and run
  combined local and network cases with independent request counts.
- [x] **T4.4** (11, 12) Sanitize network evidence, validate correlation
  independently and observe starts through trusted activation.
- [x] **T4.5** (13, 14) Validate frames before delivery, measure physical
  disposal and abort and exercise delayed callbacks and reuse.
- [x] **T6.1** (15) Separate core, paired, browser and shipping evidence,
  bound teardown and add an explicit CI gate for the isolated suites.

**Paired-profile closeout.** The final Windows Chromium runs passed all
eight explicit runtime browser tests, all five projections, the 30
provider success cases and 88 failure cases, including teardown. The
[validation record](t5-t7-transfer.md#evidence-map) separates the local
results from remote CI and release qualification. This closes the nine
remediation tasks for the opt-in profile. Ordinary backend emission,
general SSR, B3 and release qualification remain open.

**Release handoff.** [Transfer evidence](t5-t7-transfer.md) contributes
to L3 and B2 for the paired profile. S1 tracks the B24 inventory and the
nine assurance targets. C2/C3 include the keyboard and editor cases.
Shipping admission, human review and B3 browser coverage remain separate
gates. D1–D4 exercise the paired profile below.

## D. Wodget reference application

The [document review application](document-reference-application.md) runs
on local HTTPS with synthetic data. The [walkthrough and evidence](d3-viewer-prototype.md)
identify the tested configurations and the remaining release decisions.

The second independent review reopened D1, D3 and D4. D2 remained closed.
The five follow-up tasks cover six findings. All 29 document-review tests
passed locally, including the browser journeys on Windows Chrome
159.0.8154.113. See the [local evidence](d3-viewer-prototype.md#local-evidence).

- [x] **D1.3** Retire file selections, pending work and bootstrap on session
  rotation. Exercise actual concurrent tabs on both attachment routes (1).
- [x] **D3.3** Preserve the viewer on connected keyed moves across all
  backends. Exercise page two and a browser without state-preserving moves (2).
- [x] **D3.4** Match rollback by host site, capability and keyed instance.
  Share recovery across named surfaces and single roots and exercise a
  denied duplicate and a cross-surface patch failure (3, 4).
- [x] **D4.2** Hold, reject and release hydration with two initially
  active viewers on shared, immediate and staged WASM (5).
- [x] **D4.3** Compare the pinned Rust build with the embedded preview
  module in CI and check that source-only behavior drift fails the gate (6).

The independent review of these fixes added two regression cases to the
[browser suite](../examples/document-review/journey.rs).

- D1.3 interrupts sign-in after server rotation and before notification.
  The old attachment tab must retire with zero retained files, an idle
  broker and no attempted upload.
- D3.4 removes the owning row before a later patch fails. Restore the same
  frame on both single-root and named-surface layouts. A denied sibling
  must not replay the rejected edit. Check that the owner can still change
  revisions after recovery.

The first review mapped seven completed tasks to 13 findings.

- [x] **D1.1** Rotate sessions and bind expiring, single-use retry and mount
  tickets to the selected predecessor. Test concurrent tabs and reclamation (1, 2, 4).
- [x] **D1.2** Preserve revision evidence through failure and enforce both
  directions of request and upload identity (3).
- [x] **D2.1** Reauthorize mutations and list permitted document actions (5, 6).
- [x] **D2.2** Test representation lengths on the wire for HEAD, ranges and 304 (7).
- [x] **D3.1** Partition viewer reservations by actor. Reconcile flow replay
  and check explicit inter-actor document handoff through to external sends
  (8, 9). The [two-actor review](d3-viewer-prototype.md#two-actor-review)
  adapts the signing prototype. Studio controls the editable fields. Audit
  receives the selected field via a declared store write and owns dispatch.
  Require the flow contract to cover both steps and forbid export of notes.
- [x] **D3.2** Cover rollback, session teardown, missing adapters and delayed
  review results (10, 11).
- [x] **D4.1** Gate visible PDF navigation, distinguish ranges from navigation,
  retain evidence and drive recovery across all phases (12, 13).

| Regression suite | Cases |
| --- | --- |
| [Service](../examples/document-review/service_tests.rs) | D1.1 and D2.1. Race retry links, reuse a ticket, exhaust and reclaim capacity, rotate sessions with pending work, revoke access before a write. |
| [Browser](../examples/document-review/journey.rs) | D1.2 and D2.1. Lose a page cursor, replay stale or conflicting rows in either identity direction and hide denied downloads. |
| [Delivery](../examples/document-review/acceptance.rs) and [HTTP](../crates/transfer-provider-tests/tests/support/tls.rs) | D2.2. Compare metadata with the serialized response for whole, partial and conditional reads. |
| [Broker](../crates/document-preview/lib.rs) and [flow checks](../tests/document_review.rs) | D3.1. Exhaust one actor's quota, exercise two live views, reject an undeclared send and private data substitution, replay accepted and rejected evidence. |
| [Browser](../examples/document-review/journey.rs) | D3.2 and D4.1. Exercise rollback, missing factory, revocation and delayed approval. Check both page banners, navigation count and recovery through all seven phases. |

- [x] **D1 · Attachment workflow.** Wire the Wodget selection and upload
  screen to the signed local providers. Journal exact revisions, serialize
  cancellation and publication, fence replacement and recover from a lost
  confirm reply after remount through paged history.
- [x] **D2 · Delivery.** Reauthorize each request, including bounded ranges,
  and separate PDF preview, external view and original download.
- [x] **D3 · Split-screen review.** Replace the prototype companion with a
  separately admitted, versioned host view. Keep draft, validation, revision
  selection and fallback in Wodget. Check current revision on the server.
- [x] **D4 · Local qualification.** Exercise [A10–A13](document-reference-application.md#d4--document-viewing-qualification)
  on Windows Chromium. Observe both PDF pages and a saved adjacent review on
  Web/SES and fresh and hydrated shared, immediate and staged WASM.
  Check isolation, recovery, keyboard traversal and accessible names.
- [ ] **Release evidence.** At R1 name the shipping profiles. Repeat A12
  on each embedded candidate before R2 and record any fallback-only paths.
  Complete human assistive technology review. B3 remains independent.

## R. Freeze and release

- [ ] **R1 · Agree the cut.** After L1, L2, F1, F2, C1 and the [T1 design review](t1-file-transfer-design.md#version-negotiation-proposed-for-r1), publish the
  selected feature table. Proposed minimum is the pure core, the package
  mechanism with markdown and charts, the accepted functional conveniences,
  practical flat collections, scoped CSS and actionable accessibility
  checks. Include the T1–T7 contract and require the D3–D4 demonstration.
  Identify the minimum shared host support and record the separately
  versioned adapter, service and supported viewer configurations.
  Explicitly disposition every other proposal before calling the
  surface stable. Decide release and compatibility versions separately.
- [ ] **R2 · Freeze the author contract.** After R1, L3–L5, the
  [transfer and reference application exit checks](file-binary-transfer-spec.md#r2-exit-checks) including
  A1 provider interchange and A12 working Wodget split-screen PDF review,
  and implementation of all other selected tasks, publish the grammar,
  resolution, type and evaluation rules,
  standard signatures, error behavior, limits, CSS scope, policy semantics
  and compatibility matrix with L3 examples. Version source, library and
  runtime formats independently. Retain the previous corpus and migration
  notes. Reject unknown required wire features. Do not require old bundles
  to run with a new broker.
- [ ] **R3 · Rehearse.** On a clean candidate, run the existing Rust CI and
  release gates, formatter round trips, editor tests, integrated examples
  and real-browser suites for shipping configurations. Compare old programs,
  approvals and observable outputs to the baseline. Exercise a complete
  pinned bundle rollback. Record known limitations and excluded profiles.
  Rehearse the [stable release workflow](releases/README.md) in dry-run mode.
- [ ] **R4 · Release and maintain.** After review, follow the existing
  owner-authorized release process. Publish a support matrix and rebuild
  guidance for affected deployed apps. Keep the stable line open for
  compatible fixes and security patches. Require a documented decision,
  regression case, compatibility impact and migration path for any unavoidable
  semantic change. Put new syntax in a future edition. Allow package additions
  through the frozen package mechanism.

## B. 6C portability and backend retention

**Hold** — Keep the web/SES target and `--no-per-actor-isolation` operational,
documented and tested. Retain `--immediate-shell` for isolated rollback.
Neither a language release nor a 6C default change authorizes
deletion. The shared runtime and the web target have different consumers.

- [ ] **B1 · Portable harness.** Extract reusable scenarios and expected
  traces from the Rust Chromium drivers in `tests/support/browser_driver.rs`
  and `crates/wodget-ssr/tests/pre_stage6_browser.rs`. Keep Chromium-specific
  performance probes separate. Add Rust-driven browser launch, navigation,
  input, trace and cleanup adapters. Start with a local counter, then an SSR
  edit captured before hydration. Arrange macOS and desktop runners, pin
  browser/driver identities and record unavailable capabilities explicitly.
- [x] **B2a · Merge 6C and CSS.** [Integrated evidence](pre-stage-6c-benchmarks.md#integrated-authoring-decision)
  at `6456ac6` covers CLI and editor selection, runtime identities, three
  example apps, Chrome rendering, hydration and rollback. See B2 for
  remaining integration coverage and B3 for the actual browser matrix.
- [ ] **B2 · Complete integration coverage.** Extend C2 on the merged tree.
  The [C2 matrix](accessibility-evidence.md#measured-browser-scope) covers
  6C scoped overlays, keyboard activation, accessible names, reflow and
  adoption. Both isolated protocols exercise fallback and announcement counts.
  Test manifest, broker, shell, adapter and stream bootstrap as one pinned
  bundle. Refresh the feature-mask audit and compare L3 programs on independent
  mounts. Never replay a real provider mutation to compare implementations.
- [ ] **B3 · Run the browser matrix.** Execute the common suite below on
  each actual named browser against the same integrated revision. Record OS,
  browser build, driver, flags, CSP, artifact digests, trace links, failures
  and reruns. Separate fixture setup failures from application failures.
  Automate repeat runs for release candidates and runtime changes.
- [ ] **B4 · Restore performance.** The 6C branch at `20e9771` recorded 49/74
  passing comparisons, including 0/10 cold-transfer passes. Measure feature
  selection in the broker, one-page memory increases, small-event tails,
  SSR compilation and mount, and dense updates separately. Repeat the
  existing paired gates without changing thresholds. Report results by
  browser where comparable and document any missing instrumentation.
- [ ] **B5 · Qualify supported configurations.** Review B2–B4 evidence for each proposed
  configuration, compatibility, failure containment, ABI version, upgrade
  and rollback. Keep unqualified configurations on supported defaults.
  Preserve previous complete bundles for fresh mounts. No mixed shell/broker
  versions or continuation of an in-flight turn across updates.
- [ ] **B6 · Two separate retirement decisions.** Only after B3 covers all
  required browsers and B5 identifies a supported replacement, inventory
  web/SES provider and deployment dependencies separately from shared-VM
  memory, embedding and API needs. For each backend require migration cases,
  an announced support window, regression evidence, a rollback route and
  explicit owner approval. Retain shared fragments until the last consumer
  has migrated. Keep the backend if any required case lacks a replacement.

### Browser evidence tracker

| Browser | First runner | Current integrated 6C evidence | Next action |
| --- | --- | --- | --- |
| Chromium | Existing Rust driver | Chrome CSS/SSR suite passed on both protocols at `6456ac6` | Rerun complete corpus and paired costs |
| Safari | Safari on macOS | Open | Exercise real focus, input, storage and streaming |
| Firefox | Firefox desktop | Open | Exercise events, lifecycle, fetch cancellation and hydration |
| Opera | Opera desktop | Open | Exercise actual distribution, module loading, CSP and recovery |

The last column suggests first probes. Every row needs the common suite.
WebKit alone does not establish Safari coverage. Chromium alone does not
establish Opera coverage. Define supported OS and version ranges before
qualifying a row. Decide separately whether mobile Safari is in scope.

The common suite includes CSR and streaming SSR, strict confirmation and
recovery, keyboard and IME input, focus and selection, CSS and accessibility,
lazy editor and graphics, digest rejection and retry, permission refusal,
local credential observations without raw secrets, uncertain mutations,
stream cancellation, actor isolation, stale callbacks, teardown and remount.
Compare observable traces and final app state. A missing required case,
an unexplained difference or a skipped browser keeps the row open. Attach
human review where automation cannot observe the behavior.

## S. Focused security assurance

Keep the [formal registry](../verification/README.md) and
[WIR/WASM roadmap](wir-wasm-verification-plan.md) as the sources for
existing scope and technical dependencies. This backlog prioritizes work.
It adds no proof authorization, registered obligation or verification result.

- [ ] **S1 · During feature work, preserve existing guarantees.** Map new
  syntax, packages and CSS to affected flow, fetch and isolation decisions.
  Map the [nine transfer targets](t1-file-transfer-design.md#assurance-targets)
  to the T1–T7 implementation and A1–A9 cases. Include every private
  provider step and subsequent disclosures of text obtained by T7.
  Add deny cases for authority capture, hidden data/control dependencies,
  widening of grants and budget exhaustion. Mark unsupported analysis
  explicitly. Maintain existing gates and patch security defects immediately.
- [ ] **S2 · At freeze, write the security contract.** For each priority below
  record the asset, attacker-controlled inputs, allowed and forbidden trace,
  executable decision, existing theorem if any, missing correspondence,
  host assumptions and one negative test. Pin the release sources and profile.
  Separate runtime mediation from D1 service authorization and D3 viewer
  isolation. Record those dependencies in the A12 evidence package.
  Prefer a small shared checker for each decision. Keep grammar and published
  behavior fixed while changing internals.
- [ ] **S3 · After release, select and register proof work.** Reuse existing
  results only within their stated scope. Resolve prerequisite admission or
  lowering gaps first. Obtain owner authorization for any expansion beyond
  [AGENTS.md](../AGENTS.md) and register new targets prospectively before
  proof work. Distinguish pending, failed and verified results. Bind evidence
  to the executable source, compiler, artifacts, configuration and assumptions.
- [ ] **S4 · Check the host independently.** Compare permitted commands to
  physical browser observations across B3. Cover actual dispatch counts,
  resource cleanup, listener removal, DOM ownership and partial writes.
  Keep host provenance, browser behavior and server authorization explicit.
  Publish what each profile covers, what requires a rebuild and which
  integrations remain outside the claim.
- [ ] **S5 · Account for 6C decisions moved into Rust/WASM.** Map host
  admission, actor binding, frame acknowledgement, effect release, relay
  ordering, replay and cancellation to executable checks. Record which are
  covered by current targets and which need new authorization. Prioritize
  stale handles, partial writes and duplicate external effects. Keep actual
  browser writes and runtime identity checks in the host evidence. Moving
  code to Rust alone establishes no formal result.

| Proposed priority after release | Property to establish | Evidence boundary |
| --- | --- | --- |
| 1. Authority and data flow | An admitted program or package cannot widen grants or silently lose a prohibited value or control dependency during lowering | Extend coverage from typed inputs through WIR admission and actual grant tables. Include new combinators, branches and package bindings. |
| 2. Effects and credentials | Only a live authorized attempt can receive dispatch permission. Limits survive retries. An uncertain mutation cannot be silently retried. | Connect fetch reference rules to production request, response and cancellation decisions. Observe actual IO separately. |
| 3. Isolation and publication | Cross-actor writes and stale completions are rejected. Only a matching acknowledgement publishes a frame. | Connect actor, relay and DOM ownership models to real session transitions. Cover reentrant and partial failures. |
| 4. Hydration and bounds | A rejected replay cannot release held work. Logical limits hold under cancellation, replacement and disposal. | Check ordering, replay budgets and release paths. Audit browser measurements and physical memory separately. |

The full language-to-execution proof remains on the long-term roadmap.
Target independent security properties first and keep feature development
off the stable language line during this work.
