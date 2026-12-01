# Experimental open-source alpha: release specification

Status: proposed milestone, 2026-11-17. No release, proof, new supported platform,
or acceptance result is established by this document. Companion:
implementation plan.

Owner amendment, 2026-11-17: use Apache-2.0 and prepare GitHub CI/CD. Collaborator
guidelines are deferred; no push or publication is authorized. The current
[preparation ledger](releases/README.md) records implemented preparation and
remaining acceptance work; the specification alone grants no release acceptance.

## 1. Objective and release claim

Publish an independently usable, experimental open-source UI language with a
reproducible release process, a documented capability boundary, and two limited
formal results: capability-to-capability graph checking and conditional actor
fetch mediation for the confined profile.

The alpha is for evaluation, contributions, and synthetic/local experimentation.
The release description must say:

> A typed, capability-oriented UI language that compiles to HTML, CSS and
> JavaScript, with experimental information-flow analysis. A small executable
> Rust graph certificate checker is verified with Verus for capability-to-capability
> relations. Actor fetch mediation is proved in an explicit authority/effect model;
> its application to confined JavaScript is conditional on the documented runtime,
> SES and browser assumptions. Neither result establishes complete flow-graph
> construction, unconditional JavaScript isolation, whole-program noninterference,
> or production security.

The final release identifies the exact verified Rust functions, their contracts,
the Verus configuration, and compiler-derived certificates checked by that same
implementation. It also identifies the fetch-model functions, supported profile,
runtime mapping and trusted premises. It must not describe the whole compiler,
graph lowering or JavaScript runtime as verified.

Until the formal gate below passes, replace the theorem sentence with
"Capability-flow and conditional actor-fetch proofs are planned, not established."
A design document,
Rust test, application analysis run, or bounded enumeration is not a formal proof.

This milestone does not require complete sample-app parity, external backend adoption,
Firefox/WebKit acceptance, a package registry, an LSP, or the strict AM/CB profile.
It must not weaken existing checks or hide unsupported features to reach release.

## 2. Existing baseline and scope

The repository already has standalone setup/tutorials, a formatter, modular
language features, Rust browser tooling, and independent provider examples.
See [developer guide](developers/README.md), [provider build](provider-neutral-building.md),
and [provider example](../examples/provider-neutral/README.md).

The following are release gaps, not claims of freshly failing tests:

- No root project license or checked-in public release CI was found in the
  assessment. Third-party/example licenses do not select a project license.
- Package version `0.1.0`, existing `v1.1.x` tags, CLI naming, and the advertised
  Rust minimum need one documented interpretation. Existing tags stay immutable.
- Current onboarding and release evidence are primarily Windows/Chromium.
- Historical milestone records mix old ABI/profile facts with current guidance.
- Flow contracts are optional and accepted by standalone `check`, not compile
  commands or provider-neutral admission. No contract means no flow check.
- The [flow inventory](flow-path-inventory.md) records missing path families.
  Hardening fixes to individual path families do not close the inventory or
  establish graph completeness.

The main thread's hardening work must finish and receive its own reviews before
the release candidate is frozen. This spec does not count its in-progress edits
as accepted evidence.

## 3. Release requirements

### ALPHA-01: ownership, licensing, and safe publication

The owner selects the project license and confirms publication rights before
publishing source. Deliver a root `LICENSE`, Cargo license metadata, and a
third-party notice inventory covering shipped dependencies, SES, fonts, images,
examples, fixtures and binary distributions. Record each item's provenance and
redistribution disposition. Do not casually change vendored SES.

Review the complete history and the actual release archive for credentials,
private endpoints, personal data, proprietary source, screenshots and publication
restrictions. Scans are evidence, not a guarantee; findings need dispositions.
Keep sensitive findings out of public logs. If history cannot be published,
prepare an owner-approved clean public export rather than rewriting the working
repository or assuming a source-only snapshot clears ownership issues.

Acceptance: recorded owner decisions; no unresolved publication blockers;
release-archive contents match the reviewed manifest. Actual repository visibility
and publication happen only after explicit publication authorization.

### ALPHA-02: installation, versions, and supported environments

Use GitHub for the planned public release and CI/CD. Source archives and native compiler
archives are the distribution contract; crates.io publication is deferred and
`publish = false` may remain. Select one prerelease version after auditing
existing tags, without moving or reusing a tag. State compiler release version,
source-language compatibility, checked IR schema, flow-contract schema and
provider ABI separately. A `1.x` historical checkpoint must not imply that the
experimental language or provider ABI is stable.

Add `rust-version` only after testing the stated minimum, pin a tested release
toolchain, and make README/setup/Cargo metadata agree. Toolchain updates require
a new release-gate run. Standardize the executable name and help examples without
silently removing an established invocation.

Required alpha targets: Windows x86-64 and Linux x86-64; Chromium is the only
accepted browser family. Validate a clean source build, command-line smoke tests,
Hello World and an explicit Chromium subset on both operating systems. Record
OS/browser/toolchain versions and the Linux runtime/libc baseline. macOS and
other browsers may work, but remain untested/unaccepted unless added through a
recorded gate. No Node, TypeScript, Python, Docker, external backend, or Verus/SMT
installation is required to build/run the compiler and basic examples.
Pinned Rust macro/library dependencies used to erase proof annotations are
permitted; normal Cargo builds must not launch the verifier or solver.

Each native archive contains the compiler, required runtime/license material,
version/build identity, setup instructions and a manifest with SHA-256 digests.
Test the unpacked archive in a clean directory. Use a platform-appropriate archive
format and document any unsigned-binary behavior; checksums alone do not
authenticate a download. Publish via the authenticated project release channel,
with a separately approved signing/attestation policy recorded in the release.

### ALPHA-03: a reproducible maintenance and security contract

Add `CONTRIBUTING.md`, `SECURITY.md`, a changelog, and an architecture index.
Document private vulnerability reporting, supported alpha revisions, migration
policy, required checks, test filters, optional integrations and how to add a
language feature without expanding authority implicitly. Security contact and
response expectations must name a real owner; do not invent a staffed SLA.

The current guide is normative for supported behavior. Historical ledgers must
be visibly historical. Update PN evidence for the actual `pn2` candidate rather
than treating `pn1` acceptance as current. Separate three claims throughout:

1. Type/authority admission implemented by the compiler.
2. Optional, incomplete graph analysis against explicit flow contracts.
3. The limited mathematical result in section 4.

Keep the strict AM/CB profile unavailable. Trusted static/provider JavaScript is
not sandboxed merely because it is bundled. Server authorization remains with
the provider/server. Known CSS, rejection, lifecycle and host-flow gaps receive
current inventory entries and release-note links, not an "all paths covered" badge.

### ALPHA-04: mandatory automated release gates

Check in GitHub Actions CI and a Rust release driver with an explicit list of test cases.
The pipeline has these independently reported jobs:

| Job | Required evidence |
| --- | --- |
| Rust | Locked build, formatting, scoped Clippy, registry check, all applicable non-browser tests; every skipped/optional case classified |
| Browser | Explicit Chromium runs, with expected case counts, covering tutorials, composition/keyed identity, focus/navigation, provider modes, disposal and session changes |
| Formal | Section 4 capability-flow and fetch-model Verus checks, trusted-assumption audit, same-source checker identity, compiler-derived certificates and runtime mapping tests |
| Packaging | Clean-checkout source build; clean unpacked-binary smoke tests on both supported OS targets; dependency/notice manifest |
| Publication audit | License/provenance decisions, archive/history scan dispositions, verified candidate identity |
| Onboarding | Section 5 outsider tasks and recorded outcomes |

Missing browsers, missing formal tools, zero matching test filters, unsupported
fixtures, exhaustion and skipped required cases fail their gate. Jobs run on the
same candidate commit and compatible pinned dependencies. Optional external-backend
harnesses are explicitly excluded from core acceptance, never counted as passed.
Public tests use local synthetic fixtures and require no external checkouts.

Use isolated CI workspaces, bounded runtimes and artifact retention. Fork/MR jobs
receive no release secrets. Signing/publication credentials are limited to the
protected release job. Preserve concise failure evidence without logging private
provider inputs. Dependency vulnerability advisories are reviewed, with an owner
disposition for material findings, rather than treated as proof of security.

## 4. Required limited formal results

### 4.1 Scope and repository governance

Use Verus, with a pinned verifier, matching Rust toolchain, `vstd`, and SMT solver.
Keep verification configuration/evidence under `verification/flow-kernel/` and
the shared Rust checker under `crates/flow-kernel-checked/`. The separate fetch
model/plan validator lives under `crates/fetch-boundary-checked/`, with evidence
under `verification/actor-fetch/`. Compiler, developer
tools, checker and test drivers remain Rust; Verus/SMT execution is a maintainer
dependency only. This is a narrow
planned exception to [AGENTS.md](../AGENTS.md)'s current C1-only/no-proof rule,
requested by the owner for this milestone. Before implementing proofs, update
that instruction and the contract registry explicitly to permit these directories
and theorem targets. All other contracts remain C1 unless separately
authorized and established. This document changes no instruction or assurance
status by itself and runs no proof tooling.

The graph proof boundary is [kernel.rs](../src/flow_contract/kernel.rs), not
`lower.rs`, JavaScript, DOM behavior, SES or a provider. The existing separation
between candidate solving, slice checking, solution checking and witness replay
provides the extraction points. The executable validators, transfer operations
and probe matching must be verified Rust used by the ordinary compiler, not a
proof-only reimplementation. Neither the candidate-producing solver nor the graph
exporter is assumed correct because the validators are verified.

The second boundary is the closed actor-effect/transport model in section 4.6.
Its Verus result is distinguished from the conditional corollary about confined
JavaScript. Do not upgrade a reference-model proof to a runtime proof merely
because the runtime passes tests.

### 4.1.1 Initial graph endpoints: capabilities only

The release's application-level graph claim covers these endpoints only:

- Source: `(actor, capability, admitted result port, field path)` for data
  delivered to that actor by an invocation of the named capability. Initial
  fixtures cover query/mutation results and admitted stream items. Use only
  result ports already resolved by the current contract vocabulary; do not
  silently equate transport headers or host events with capability results.
- Sink: `(actor, capability, argument field path)` or the occurrence of that
  capability's invocation. Invocation occurrence includes control dependency:
  proving only argument independence would miss a source deciding whether a
  constant-valued request is sent.

Use current contract endpoint resolution and seed/probe semantics; these tuples
describe semantic identities, not a new public JSON schema. Preserve actor
identity when a capability is shared by multiple actors. Where a public selector
aggregates actors, the evidence records every selected occurrence, and the claim
covers that aggregate rather than one invented actor-local interpretation.
Record the exact control/occurrence probes as well as argument probes. If an
occurrence cannot be resolved by the existing analysis, that relation is
unsupported until its internal mapping is implemented; unchanged argument bytes
must not be substituted for independence of invocation occurrence.

Only endpoints are narrowed. Retain all modeled intermediate edges, including
local/component state, derived values, branches, shared-state reads/writes,
resource lifecycle, focus/event routing and host effects between those endpoints.
No capability-only projection may discard a path through other node families.
Graph lemmas may remain generic, but initial published application evidence and
headlines concern capability endpoints. User-input, standalone shared-state and
host-effect endpoints are outside this initial formal application scope; their
existing checks/tests remain. Do not relabel user input as a capability result
without a separately implemented and reviewed capability delivery boundary.

### 4.2 Declarative semantics and executable checker

Define a finite directed graph `G = (V, E)`. Each edge has an ordered sequence of
transfer steps. A fact is `(seed_id, field_path, control)`; segments are field,
list-element or variant segments. Specify `Select`, `Wrap`, `Flatten`, `Whole`
and `Control`, the 12-segment widening bound, and probe compatibility explicitly.
Document their correspondence to `kernel::Step`, `transfer`, and `compatible`.
Do not silently replace the field-sensitive analysis with plain reachability.
Use independent Verus `spec` definitions for semantics, `proof` functions for
lemmas, and `exec` functions with verified postconditions for the actual checks.

Define `Reach(G, seeds, v, f)` by finite derivations, independently of solver
traversal (a finite sequence of node/fact states with a seed start and a valid
transfer at every step is a suitable Verus encoding):

- Each admitted seed introduces its initial fact at its node.
- If `Reach(..., u, f)`, edge `e` goes from `u` to `v`, and the ordered transfer
  of `e` maps `f` to `Some(f')`, then `Reach(..., v, f')`.

This includes zero-edge paths and arbitrarily long finite paths through cycles.
It is a relation over the *abstract graph*, not application execution.

A candidate certificate contains a node slice `S` and finite fact sets `F[v]`.
An executable Boolean checker validates well-formed node/seed references, roots,
slice sizes, seed facts and closure. In particular:

- Every requested sink root is in `S`.
- Every edge entering `S` has its predecessor in `S`.
- Each seed in `S` occurs in that node's candidate fact set.
- For every edge into `S`, every candidate predecessor fact whose transfer
  succeeds appears in the successor's candidate fact set after transfer.

The checker is allowed to accept a conservative superset of reachable facts.
Such a certificate cannot alone justify a positive violation: extra facts need
not have a seed-derived path. Positive claims require a separately checked
witness, replayed from an actual seed through actual edges.

### 4.3 Theorem targets (all unproved here)

| ID | Required statement |
| --- | --- |
| FG-01: slice preservation | If the slice checker accepts, every node on any graph path ending at a root lies in the slice. |
| FG-02: certificate coverage | If the well-formedness, slice and solution checkers accept, `Reach(G,seeds,v,f)` with `v` in the slice implies `f` is in `F[v]`. |
| FG-03: sound capability-graph exclusion | Under FG-02's checked premises and the recorded capability endpoint resolution, if no candidate fact for capability source seed `s` at capability argument/invocation sink `t` is compatible with probe `p`, no reachable fact for `s` at `t` is compatible with `p`. |
| FG-04: witness soundness | If witness replay accepts, there is a seed-derived graph path producing the claimed final fact at the claimed sink. |

FG-02 and FG-03 are the mandatory headline result; FG-01 supports them and FG-04
prevents overclaiming positive certificates. Prove the Boolean validators imply
the declarative premises: do not assume a proposition named `ValidCertificate`
whose definition already states the desired conclusion. Define path semantics
and transfer behavior before the implementation correspondence review.

The theorem quantifies over all admitted finite mathematical graphs/certificates,
not just the regression corpus. It need not prove solver minimality, termination
of unbounded solving, shortest witnesses, runtime noninterference, or that all
browser flows have edges. Transfer-model behavior is specified; this milestone
does not prove it sound with respect to concrete record/list/browser semantics.

### 4.4 Connecting the proof to this repository

Extract a small, collection-independent checker from `kernel.rs`. Use supported
safe Rust types and explicit indexing/iteration, with mathematical sequence/set
views in specifications. Do not attempt to verify the whole compiler or assume
that existing `BTreeMap` operations are covered. Preserve useful asymptotic
behavior; proof convenience must not introduce quadratic scans of large fact sets.

The default compiler must call this same verified implementation for slice,
solution and witness validation. There must be no alternate unverified success
path. Keep the solver unverified and treat its entire candidate as untrusted.
Malformed input, incompatible representation or checker-budget exhaustion gives
rejection/incomplete, never a pass. Normal no-contract compilation is unchanged.

At the public checker entry, validate node/seed bounds, shapes, indices and all
other required preconditions in verified executable code. Internal functions may
have stronger `requires` clauses only if their verified callers establish them.
Unverified compiler callers must not be able to obtain success by violating a
hidden precondition. Keep unsafe code, FFI and user-defined trait behavior out of
the verified core; ordinary allocation failure remains an explicit environment
limit, not a proved whole-process availability property.

Use the pinned Verus toolchain's supported proof-erasure/Cargo workflow. Compile
and verify one source implementation with the same executable feature selection.
Forbid `cfg(verus_only)` or similar switches that change executable behavior
between verification and release. No manually maintained erased copy is allowed.
Record source/dependency/feature digests and test both supported native targets.

Add an opt-in, development-only evidence hook at the existing graph/solver
boundary. A Rust release harness captures the actual complete `kernel::Graph`,
resolved seed/probe sets, slice, candidate solution and any replay witness from
one analysis invocation. It does not reconstruct a second graph from source or
omit edge families for convenience. The normal CLI/output formats stay unchanged.

Use an internal versioned `flow-kernel-evidence-v1` format. Include:

- Compiler commit/build identity; theorem-model version; content digests of the
  immutable source/module, policy, contract and relevant admitted binding/assets
  snapshot; current graph/lowering/kernel source digests.
- Node count, all edges with ordered steps, stable node-to-place correspondence,
  exact seed enumeration, each rule's resolved probes, complete slice/facts,
  optional witness, and analysis status/budget outcome.
- Unknown/lost/unresolved/unsupported state and selected target/asset mode.

Canonical serialization and strict bounded decoding are specified and tested.
Hashes bind artifacts for reproducibility; they are not a proof that lowering
or serialization preserved semantics. Evidence contains synthetic data only and
is not an automatic public dump of users' source, filesystem paths or values.

The Rust harness decodes certificates as data and runs the exact verified checker
compiled from the release source. It generates no executable proof code from
source names. Record the check result, exact input identity, executable identity,
applicable theorem and discharged boundary checks. The universal Verus theorem
establishes the checker's postcondition; running it on compiler-derived inputs is
application evidence under the documented build/decoding assumptions, not a fresh
independently replayable proof object. Passing examples alone cannot satisfy the
formal gate if the universal verification or source-identity gate is missing.

Required initial application relations all start at a capability delivery:
a direct result-to-argument flow, a derived/transitive result-to-argument flow,
a result controlling another capability's invocation, a result relayed through
shared state across actors, and sibling-result-field separation. Include stream
item deliveries and two actors granted the same capability. Each has deliberately
changed passing/failing graph cases. Include focus-directed activation and
conditional reference eligibility regressions as compiler/browser evidence;
their graph certificates do not prove their browser lowering complete.

Unsupported/unresolved rules and lost/unknown relevance never receive an
application-level "proved safe" result. Graph-specific theorem output remains
separate from existing flow-rule statuses. No new strict compiler mode, runtime
labeling, automatic provider-neutral flow acceptance or public discovery schema
is introduced by the evidence hook.

### 4.5 Trust, review and acceptance

Pin exact Verus, Rust, `vstd`, macro/library and SMT solver identities; record
flags, solver resource limits, selected items and supported target configurations.
Verus's translation/VC generation, solver, used library specifications and Rust
compilation/ghost erasure belong in the trusted base. Verification is SMT-backed;
do not describe it as independently checked proof terms or proof-kernel replay.

No project-owned `assume`, `admit`, axiom, `external_body`,
`external_fn_specification`, `assume_specification`, unverified foreign function
or ignored function may supply the truth of either claimed formal result. Audit the
transitive dependency surface and selected items, not just lexical matches.
Pinned `vstd`/standard-library specifications used by the core are explicit
baseline assumptions with a reviewed inventory. Avoid adding project-specific
trusted wrappers; if unavoidable, seek an explicit scope revision and narrow the
claim rather than marking their bodies verified. Reject hidden executable/proof
divergence and newly introduced trust escapes. Check available anti-cheating
options, but do not treat a flag as a substitute for this audit.

Build and verify from clean artifacts. All required functions and theorems must
be selected, with zero verification errors, skipped obligations, solver-unknown
results or timeouts. Compare the selected-item report with a reviewed inventory;
an empty successful run is not acceptance. Review `requires`, `ensures`, invariant
strength, termination/decreases and integer/overflow behavior. Reject vacuous
contracts and a checker that rejects everything: valid acceptance cases and
independent small-graph tests are mandatory. Test that false postconditions and
injected trust escapes fail their corresponding gates.

Run verification/build scripts without secrets or publication permissions.
Preserve verifier logs and exact build identities; review relevant upstream
soundness notices before selecting/upgrading the pinned toolchain. Rerunning
Verus is reproducibility evidence, not independent proof-kernel validation.

The official guides describe [trusted assumptions](https://verus-lang.github.io/verus/guide/tcb.html),
[unverified callers' obligations](https://verus-lang.github.io/verus/guide/call-from-unverified-code.html),
and [ghost erasure and configuration pitfalls](https://verus-lang.github.io/verus/guide/erasure.html).
Pin the documentation to the chosen Verus revision during implementation.

Required differential evidence covers all five transfer steps, ordering,
shape mismatch, path widening, value/control facts, slice/solution acceptance,
and witness replay, comparing the integrated checker to an independent bounded
oracle and legacy behavior where applicable. These tests do not replace the
proof that verified executable code satisfies its declarative specification.

The remaining unproved bridge includes source parsing, endpoint resolution,
lowering completeness, conversion/export/decoding, native execution, emitted JS,
browser/SES/provider behavior and release artifact authenticity. Its adapter
mapping must be reviewed/tested and cannot disappear from the trust statement
just because both sides are Rust. The theorem is useful: it isolates the
executable graph checker from missing edges in the graph presented to it.

### 4.6 Actor fetch mediation: separate model and conditional runtime theorem

**Scope.** The initial fetch theorem applies only to the provider-neutral `embed`
profile with SES-confined actors and exclusively `confined_adapter` providers,
for actor-attributable requests after successful mount. Runtime-injected and
bundled confined delivery may both qualify with the same admitted source and
binding identities. Reject a mixed/trusted-provider configuration from the
theorem's applicability check. Other release profiles may remain supported
experimentally but cannot carry this formal fetch claim.

The property is about native Fetch API invocation, including aliases or a
supplied host transport function with equivalent behavior. It is not a theorem
that all network traffic is mediated. Initial document/script loading, host-only
background work, CSS/images/fonts, navigation, WebSockets, EventSource, beacons,
workers and browser extensions are not covered. If actor work can trigger an
otherwise host-labeled fetch, it is actor-attributable and must be mediated;
calling a helper "host-owned" must not hide that path.

**Authority and events.** Define actor identity `a`, capability `c`, admitted
binding `b`, transport port/plan `p`, invocation `i`, and instance generation `g`.
An actor invocation is authorized only when the requested operation belongs to
both its declared and independently approved grants, matches the admitted
binding/port, and satisfies the current lifetime/generation and request-plan
constraints. An authorization association is checked at dispatch time, not
merely when the actor was initially constructed. Define these predicates from
the grant/plan/state data; do not assume an input Boolean named `authorized`.

Use a closed effect-plan vocabulary with pure operations and named capability
invocations. Define actor/adapter reachable authority separately from ordinary
data. Native fetch, browser global objects, dynamic evaluator access and callable
transport references cannot be returned as ordinary typed data. Confined adapters
may hold only the admitted invocation-scoped transport facet; actors hold only
their actor-scoped invocation API. Include aliases, closures and retained handles
in the authority model rather than checking identifier spellings.

The reference machine consumes untrusted call/return/cancel/dispose events and
produces explicit `Denied`, `Incomplete` or `Dispatch(a,c,b,p,i,g,request)` effects.
Its executable Rust decision/validation functions must check the actual grants,
identities, live state and request restrictions. Prove their postconditions
against an independently written authority policy. Do not define the machine's
fetch event as "an authorized fetch" and then merely unfold that definition.
Abstract graph data-flow restrictions do not themselves authorize transport.

| ID | Required statement (all unproved here) |
| --- | --- |
| FM-01: authority preservation | Starting with the specified actor/adapter endowments, admitted model transitions never give an actor ambient native-fetch authority or give an adapter a transport facet outside its approved invocation scope. |
| FM-02: dispatch authorization | Every `Dispatch` emitted by the verified executable model has a live matching actor/capability/binding/plan/invocation/generation association and satisfies the independent dispatch policy; denied, malformed or retired requests emit no dispatch. |
| FM-03: model trace mediation | For every finite admitted model trace, each actor-attributable fetch-dispatch event has a corresponding authorized capability invocation and transport dispatch. Retries and asynchronous continuations retain that association and recheck its required live state; no one-fetch-per-invocation promise is implied. |
| FM-JS: conditional runtime corollary | If the actual confined execution refines the model under assumptions F-A1..F-A6 below, every actor-attributable native fetch in that execution has the FM-03 mediation chain. |

FM-01..03 are Verus proof obligations. FM-JS is an explicitly conditional
corollary: the refinement premise must be stated as a premise, not discharged
using an `assume`/`external_body` that purports to verify the JavaScript runtime.
At the alpha stage that premise has review and correspondence-test evidence,
not a proof. Published wording must retain this qualification.

**Trusted assumptions and unproved bridges:**

| ID | Premise / remaining obligation | Alpha evidence |
| --- | --- | --- |
| F-A1 | The pinned SES implementation and its lockdown/endowment configuration enforce compartment authority; no inherited global/prototype/evaluator escape provides ambient fetch. | Version/digest review and explicit escape/authority negative tests; SES is not re-proved. |
| F-A2 | Source-to-effect-plan conversion, generated actor/adapter code and helper semantics implement the admitted plan without introducing ambient authority. | A production-used Verus-verified closed-plan validator, complete code-path inventory, emitter/AST inspection and differential/browser tests. Conversion, printing and full JS semantics remain unproved. |
| F-A3 | The JS broker and supplied host transport faithfully implement the model's grant, binding, plan, invocation and lifecycle checks, including asynchronous dispatch and response handling. | Function-to-transition mapping, negative tests, recorded actual requests and boundary traces; no verified-JS claim. |
| F-A4 | The host authenticates the complete admitted bundle/configuration, controls independent approval, supplies conforming transport, and does not inject or replace actor/adapter globals or execute hostile page scripts. | Host contract/admission tests and artifact identities. An arbitrary malicious host is excluded. |
| F-A5 | Browser native-fetch behavior, native execution and the Verus/Rust/SMT trust base behave as specified. | Pinned toolchain/browser identities and explicit platform assumptions; these implementations are not proved. |
| F-A6 | All actor-attributable fetch paths in the selected profile are mapped to dispatch, including session/helper calls caused by actor operations; uncatalogued paths make the profile ineligible for the claim. | Complete static fetch/alias inventory for the selected bundle plus independent browser observation; inventory completeness and runtime refinement remain unproved. |

Current code includes native fetch in standalone transport brokers, and permits
trusted providers with ambient authority.
Do not generalize FM-JS to those modes. For the selected embed profile, inventory
whether each such helper is absent, unreachable, or actually used. An actor-
triggered session/helper request must be represented by an approved capability
chain or the configuration must be rejected as out of scope. Truly autonomous
host activity is named and separated in the host contract and test trace; it
cannot be used as a catch-all exemption. This milestone neither proves the host
cannot fetch independently nor converts external bootstrap/session IO into
application capabilities automatically.

**Implementation relevance.** `crates/fetch-boundary-checked/` contains the
verified effect-plan validator and executable reference dispatch model. Ordinary
Rust admission for the selected profile uses the validator; the browser cannot
execute Rust merely because it was verified. The dispatcher model is therefore
not described as the runtime implementation. The emitted JS broker remains an
explicit F-A3 trust boundary unless a later stage proves its refinement or
introduces a verified runtime with its own reviewed execution assumptions.

**Required acceptance cases.** Admit authorized query/mutation/stream fetches
in both confined delivery modes. Reject wrong actor, undeclared/unapproved
capability, wrong binding/plan, forged or retained invocation, cross-instance
reuse, cancellation/disposal before dispatch, and malformed arguments. Model
and test asynchronous retries, reentry and generation replacement. Request traces
must distinguish authorized dispatch, denial, and retirement after dispatch;
cancellation does not undo an already issued fetch. Test direct/aliased/global
fetch acquisition, evaluator/constructor access, and an attempted callable
transport value crossing a data-only return boundary. A trusted-provider
negative control must show that the theorem's scope detector excludes that
configuration, not falsely claim it is confined. Browser tests are evidence for
F-A1..F-A6, not formal proofs of those premises.

### 4.7 Relationship between the two results

Capability-flow checking and fetch mediation are separate gates. A capability
may be authorized to fetch while a selected source-to-sink relation is forbidden;
conversely, lack of a graph dependency grants no network authority. The graph
theorem is about supplied graphs and endpoint resolution; FM-JS is about a
particular confined runtime under explicit assumptions.

Standalone `check` currently accepts flow contracts; provider-neutral admission
does not. Initial graph fixtures use that supported check path, and fetch fixtures
use the confined provider-neutral profile. Do not combine their reports into an
end-to-end proof about one provider-neutral application. Adding such integration
is deferred, as are non-capability endpoints, static/trusted-host fetch proofs,
all-network mediation, proof of graph completeness, and proof of JS refinement.

## 5. Onboarding and developer acceptance

An evaluator not involved in implementation must, using only public instructions:

1. Build a fresh checkout and run Hello World standalone with no external repositories.
2. Change state and styling, extract/import a component, and run the formatter.
3. Implement one local query/mutation provider and exercise runtime injection
   and bundling. No real credential or external service is needed.
4. Add an explicit flow contract, observe a passing and violating standalone
   check, and explain why compiling without that check gives no flow guarantee.
5. Identify how to report a vulnerability and how to reproduce the formal gate
   as a maintainer, without Verus/SMT being a normal application prerequisite.

Record OS/toolchain, exact commands, obstacles and fixes. A maintainer secretly
repairing the environment invalidates the independence of the exercise. Rerun
changed instructions. Provider acceptance includes all four delivery/trust
combinations in automated Chromium evidence, plus cleanup and mixed-binding cases.

## 6. Candidate identity and final acceptance

Create a versioned release manifest containing the candidate commit, source-tree
and archive digests, toolchains, dependency lock identities, supported targets,
CLI/schema/ABI versions, test-case inventory/results, verified function/theorem
names, capability endpoint selections, fetch-profile eligibility, F-A1..F-A6
mapping, trusted assumptions, verifier configuration, evidence digests, known
issues, licenses and review records. Never store
secrets or developer-local absolute paths. Archive hashes belong in an external
manifest; an archive cannot contain its own final digest. Use a deterministic
sorted manifest and document which packaging metadata is reproducible.

If a demonstration checks a contract and then compiles, both operations must use
the same immutable source/module/policy/assets snapshot and compiler binary.
Record both commands and digests. This prevents accidental evidence drift; it
does not add a runtime enforcement guarantee or attach a contract to production
compile outputs. A flow report must never be presented as approving a different
provider-neutral build that does not accept that contract.

Release is blocked by a failed mandatory gate, incomplete proof, unresolved
publication blocker, or unresolved high-severity defect in the supported alpha
scope. Known analysis omissions may be explicitly excluded from assurance, but
cannot be concealed as completed security coverage. Review their impact against
the actual claims and examples, with an owner disposition.

Two consecutive clean-context independent reviews with fixes between rounds are
required for each implementation package in the plan. At candidate freeze, a
final review checks that evidence identifies the final commit. Any later change
invalidates affected evidence; the release driver must refuse mixed-commit gate
results. A tag and public publication require a separately authorized action.

After publication, maintain the changelog, vulnerability channel, migration notes
and a regression test for every corrected defect. Preserve old release artifacts
and tags; mark superseded or withdrawn releases explicitly.
