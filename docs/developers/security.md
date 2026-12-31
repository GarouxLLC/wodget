# Authority, information flow and agent development

[Guide index](README.md) · [Build and integration](building.md)

## Why control side effects?

An agent can produce large amounts of UI code quickly. Reviewing every line for
ambient authority does not scale well: a layout change in ordinary application
JavaScript can also introduce a network request, storage access or a new library
with its own effects. Wodget separates the fast-changing application surface
from an explicit, independently approved effect surface.

The intended development freedom is broad *within the admitted contract*. An
agent may reorganize components, introduce pure helpers, change layouts or compose
existing queries. The compiler must still reject an ungranted operation or a type
mismatch, and `check` must reject a data/control flow that the supplied flow
contract forbids. When authority must expand, that expansion becomes a visible
architecture/policy decision.

A permissive policy can authorize an undesirable effect.
A compiler or host bug can violate the intended contract. Server authorization,
artifact integrity and operational controls remain necessary.

Four scoped Verus formal families (**854 verified obligations** in CI) cover
the core decision and mediation kernels:

- **Flow graph kernel (`crates/flow-kernel-checked/`, `FG-01..07`):** slice
  preservation, certificate coverage, graph exclusion, witness replay, and
  evidence tamper detection; ordinary compiler analysis calls this same Rust
  implementation.
- **Fetch boundary & SSR mediation (`crates/fetch-boundary-checked/`,
  `FM-01..08`):** authority preservation, dispatch authorization, trace
  mediation, wire-frame round-trip, neutral response evaluation, and SSR replay
  mediation; `effect_plan::check_plan` runs in the compiler, and `Machine::step`
  compiles unmodified into `fetch_broker_wasm.wasm`.
- **Actor-broker isolation (`crates/actor-broker-checked/`, `AI-02..06`):**
  per-actor store relay admission, `O(log G)` read-grant lookup, invalidation
  scoping, and relay-graph coverage.
- **Flow lowering reference model (`crates/flow-lower-checked/`, `FL-01..03`,
  `FS-01`):** real-schema endpoint resolution (called in production analysis)
  plus reference expression/statement lowering soundness.

The actor VM (`crates/actor-wasm-runtime/`), declarative gateway capability
runtime (`crates/gateway-capability-wasm/`), compiler backends, host adapters,
and `dom-shell.mjs` are C1 test evidence only — not formally proved. Runtime
guarantees remain conditional on explicit, unproved premises: **`W-A1..W-A5`**
for WebAssembly bundles (`pn3.embed.wasm.confined.v1`, see
[the WebAssembly target reference](../wasm-target.md)), **`F-A1..F-A6`** for
legacy JavaScript + SES bundles, and **`L-A1..L-A3`** for flow lowering. See
[Formal models and proofs](formal-verification.md) and
[the formal-work ledger](../../verification/README.md) for full details. No
whole-compiler, IR-lowering, JavaScript-refinement, noninterference or
production-security claim follows from these proofs. Server-side authorization
always remains required on any real backend.

The proposed [actor/capability boundary specification](../actor-capability-boundary-spec.md)
develops two stronger, unproved targets: every boundary operation must be mediated
by an actor, and every actor ingress/egress must use a granted capability port.
It includes native input/rendering, CSS/resources, navigation and bounded system
activity. This is future specification work, not a claim that the current native
UI and shared-read checks already form that unified model.
Its [source inventory](../actor-capability-boundary-inventory.md) identifies the
current gaps; the new profile is proposed, not available today.
These targets mediate app-controlled transfers. Rendering an actor's own data in
its own DOM slot is intentionally **not** a flow-contract sink: Wodget prevents
untrusted UI code from exfiltrating data to capabilities, shared stores, or
other actors, not from showing an authenticated user data they are already
authorized to view on screen. At the same time, **cross-actor DOM isolation**
prevents another actor in the same app from reading or mutating that actor's
DOM nodes, layout slots, focus targets, or popovers, and app-issued
`clipboard_write`, `print_page`, and `external_open` remain separately
authorized capabilities.

## Four separate questions

For each action or resource, distinguish:

1. **Authority (always on, default-deny):** may this actor read this store or
   invoke this capability? Every actor starts with zero authority; `policy.json`
   is an allow-list enforced at compile time and at runtime across isolated
   per-actor WASM memories and `fetch_broker_wasm.wasm`.
2. **Shape (always on):** do arguments and results match their closed types and
   value limits?
3. **Information flow (opt-in, `forbid` and `allow_only` rules):** does a
   data/control dependency violate a `forbid` edge (`schema_version: 1`/`2`) or
   reach any outward sink outside an `allow_only` restriction
   (`schema_version: 2`)? Checked when `--flow-contract=FILE` is passed to
   `check`, `compile`, `compile-web`, `compile-wasm`, `compile-wasm-embed`, or
   `--target=wasm providers-compile`, and enforced as required when
   `--require-flow-contract` is set (`FLOW_CONTRACT_REQUIRED`).
4. **Business authorization (server-side):** may this authenticated principal
   perform this operation on these server-side records right now?

### Trusted base and capability trust modes

Keep the trusted computing base (TCB) small by preferring broker-mediated
capabilities over host JavaScript escape hatches:

| Capability trust mode | Runtime mediation | Impact on TCB |
| --- | --- | --- |
| Declarative `neutral` / `confined_wasm` | Runs through `fetch_broker_wasm.wasm` and/or an isolated WASM module with zero ambient JS authority | Smallest TCB; host shell enforces digest pins and broker admission |
| `trusted_host` JavaScript capability | Host-supplied JS module invoked by `dom-shell.mjs` | Explicitly widens the TCB — treat as trusted host code and audit separately |

Wodget is a young language whose automated CI currently runs on Linux
(`ubuntu-24.04`) and Chromium; browser-side capability and flow checks work
alongside server-side authorization and standard operational controls.

## Actors are authority principals inside the app

An actor owns local state, derived computations, resources, actions and a view.
Its source declares `reads` and `uses`; policy independently bounds those lists.
The actor cannot directly read another actor's local fields or call its methods.
Cross-actor communication uses admitted shared stores and operations.

An actor is not a thread, a user account, a role or a row-level access policy.
Component instances remain under an actor. Imported definitions, slot content and
reusable behaviors do not mint authority. Splitting one actor into many source
modules would not itself create isolation; the declared actor boundary is what
matters to the effect model.

Policy assigns no clearance. An actor's `reads` and `uses` grants are the whole
of its authority: an actor cannot gain a read simply by declaring it. Which of
the values an actor holds may reach which of its capabilities is not a grant
question. It is stated as a rule in a flow contract.

## Capabilities are fixed effect contracts

A capability names an admitted effect, not an arbitrary callable object passed
through application data. Supported effect families include:

| Kind | Example | Boundary |
| --- | --- | --- |
| Shared write | `capability save_note writes notebook.note;` | One fixed local-host store field. |
| Query | `capability read query(Request) -> Page;` | Approved typed request and result. |
| Mutation | `capability save mutation(Edit) -> Result;` | Approved typed operation with explicit outcome handling. |
| Stream | `capability messages stream(Request) -> Message;` | Owned stream subscription and validated items. |
| View service | `capability draw view(Scene) -> Pointer;` | Approved trusted host adapter with an owned lifecycle. |

Source names operation contracts. Policy fixes approved bindings, input/output
types and deployment details. The host owns transport, credentials,
request identity and cancellation. Actors do not receive raw `fetch`, a URL,
`AbortController`, a DOM node or a raw provider promise.

Prefer capabilities that expose a small domain operation with closed fields.
A nominally typed `execute(query: text)` that lets a caller choose arbitrary SQL
would move authority into the string's meaning and defeat the intended boundary.

## Flow rules are stated in a flow contract

No flow check runs by default: a flow rule is checked only when you pass
`--flow-contract=FILE` to `check`, `compile`, `compile-web`, `compile-wasm`,
`compile-wasm-embed`, or `--target=wasm providers-compile`, and only the rules
that contract states are checked. Pass `--require-flow-contract` on any of those
commands to fail closed with `FLOW_CONTRACT_REQUIRED` whenever `--flow-contract`
is omitted or declares zero rules.

Other commands reject `--flow-contract` and `--require-flow-contract` rather
than silently ignoring them, so:

- No flow rule is checked on `providers-check`, legacy `providers-compile
  --experimental`, or `compile-web-static` runs.
- On `check`, `compile-wasm`, and `compile`, a source that carries
  `browser host contract trusted_document_observers;` is rejected with
  `UIX_PROFILE`; only neutral admission under `web-uix-1` admits it (use
  `--target=wasm providers-compile --flow-contract=FILE` to enforce a flow
  contract on neutral WASM builds).

The host contract declaration states a requirement on the embedding host. It
says nothing about what the document displays and does not authenticate the
host. See [the build chapter](building.md#host-contract-declaration).

A flow contract is a separate JSON document. Its nodes select endpoints:

| Node | Endpoint kind | Selects |
| --- | --- | --- |
| Source | `user_input` | What the user enters at a named input site. A control names its site with `input="name"`; the tutorial's is `actor:editor/draft`. |
| Source | `capability_result` | What a capability returns to the actor that uses it. |
| Sink | `capability_argument` | What an actor passes to a capability. |
| Sink | `host_effect` | A compiler-owned outward host effect, such as `route_publish`, `external_open` or `asset_request`. |

In `schema_version: 1`, `edges` each join one source to one sink with the label
`forbid`: what the source selects must not reach that sink.

In `schema_version: 2`, a contract may combine `edges` (`forbid`) with positive
confinement rules in `restrictions` (`label: "allow_only"`): each restriction
names one `from` source node (or a non-empty array of distinct source node IDs,
evaluated independently without merging taint provenance) and either an inline
`allow` list or an `allow_ref` referencing a declared top-level `allow_lists`
entry of `0..N` permitted sink node IDs (including `allow: []` to block every
outward sink while still permitting local state and rendering). Whole-capability
allowances (`capability_argument` with `field_path: []`) authorize both payload
and occurrence; field-level allowances authorize only that payload subtree and
keep invocation occurrence (`capability_occurrence`), option presence, union
discriminant, and list cardinality forbidden unless explicitly authorized.
Allow-list semantics are strictly monotonic (`A ⊆ B` implies `Permitted(A) ⊆
Permitted(B)`): allowing a specific `Selectable` host adapter permits that
capability while still forbidding sibling adapters and direct DOM host effects
(e.g. `<a external:...>`), whereas allowing the broader `host_effect` permits
all deliveries of that effect. The compiler normalizes and caches each
`allow_only` selection over a lazy outward-sink inventory with checked work and
probe budgets, lowering it deterministically against the program's closed
outward-sink universe—every `store_write` port, every non-host and
outward-effect capability request port per `vocabulary::host_adapter_effect`
(excluding `NoOutwardEffect` host adapters such as `focus`, `scroll_to`,
`canvas_*`, `force_graph`, `tile_map`, `timer_*`, `shortcut`, `visibility`,
`session_info`, `relative_clock`, `preference_read`, `history_watch`,
`document_*`, and `editor_*`), field-level complements within structured
capability input types, and every compiler-owned `HostEffect`—and feeds the
complement forbidden-sink probes directly through the same Verus-verified
`flow-kernel-checked` (`FG-01..07`) checker and `FG-05` witness/exclusion
replay. Adding a new outbound capability or store write to a policy therefore
fails closed under `allow_only` without editing the contract. Any unresolved
source or allowed sink fails closed as `unresolved`. The frozen v1 names and
shapes are in [flow-contract-v1](../flow-contract-v1.md).

Selecting a value as a source does not encrypt it or hide it from the trusted
page host or from the person looking at a view that shows it. Rendering is not a
sink. A text input is still untrusted input for business validation whether or
not a contract names it. A contract does not replace server ACLs.

## What a contract check follows

Conceptually, the tutorial contains:

```mermaid
flowchart LR
  D[editor: draft input site] --> Save[editor: save_note]
  Save --> N[notebook.note]
  A[editor: announcement] --> Post[editor: post_message]
  Post --> B[board.message]
  B --> Read[reader: board.message]
```

The tutorial's contract forbids the edge from the draft input site to the
argument of `post_message`. The published program passes that rule. An edit that
sends the draft to `post_message` is rejected with `FLOW_CONTRACT_VIOLATION`,
which names the rule, both endpoints, the kind of dependency and the source
positions of the flow. The analysis follows dependencies through derives, pure
functions, component expansion, action arguments, resource inputs and shared
state relays. Moving code into a helper does not erase where its values came from.

Data dependencies are not the whole story. A condition on the source that
controls whether an effect happens also reaches that sink, as a control
dependency. The analysis follows modeled control sources, including action
branches, view conditions, gating attributes such as `disabled`, dialog
visibility and resource gates. Both branches contribute static dependencies even
when only one executes at runtime.

`check` reports one status for the contract:

| Status | Meaning |
| --- | --- |
| `not_requested` | No contract was supplied, or the contract has no edges. No flow rule was checked. |
| `checked` | Every rule of the contract was checked against this source and policy, and none failed. |

A rule that is violated, or that the analysis cannot resolve or does not support,
fails the check. Exceeding an analysis budget is `FLOW_CONTRACT_INCOMPLETE`,
never a pass.

`checked` covers the rules the contract states (`forbid` edges and `allow_only`
restrictions); without an `allow_only` restriction on a source, flows not named
by a `forbid` edge are not checked. The analysis runs on `check`, `compile`,
`compile-web`, `compile-wasm`, `compile-wasm-embed`, and `--target=wasm
providers-compile` when `--flow-contract=FILE` is supplied. Its
[stated limits](../flow-contract-analysis.md#5-stated-limits) list the
dependencies known not to be followed, and
[the analysis as implemented](../flow-contract-analysis.md) describes what the
graph follows.

When you run `compile-wasm`, `compile-wasm-embed`, `--target=wasm
providers-compile`, or `compile` / `compile-web` with `--flow-contract=FILE`,
compilation fails closed on any violation and records the checked contract
identity and `checked` status in `flow-contract.evidence.json` (and
`manifest.json` on WASM targets). Without `--flow-contract`, no flow check runs
and `flow-contract.evidence.json` records `not_requested`; pass
`--require-flow-contract` to reject builds that omit a non-empty contract.
End-to-end whole-compiler correspondence theorems are not implemented guarantees.

## The flow check is static; freshness is runtime

A flow contract is checked on source and policy, before emission. Runtime
values are passed normally; they do not carry a taint label or a complete dynamic
provenance history. Nothing records which server request actually produced a
particular value during yesterday's session.

Runtime owners, request generations, action tokens and form versions solve a
different problem: preventing detached or stale work from publishing results.
They do not replace a flow-contract check. Runtime schema validation and the
capability broker likewise remain necessary at host/provider boundaries even
after source admission.

## WebAssembly security boundary and execution modes

Wodget's primary compilation target (`compile-wasm` / `compile-wasm-embed` /
`--target=wasm`) separates actor execution, network mediation, and DOM rendering
into three distinct planes with **0 B `app.js`** and **0 B `ses.js`**:

1. **Per-Actor WebAssembly Actor VMs (`actor_wasm_runtime_core.wasm` / `actor_wasm_runtime.wasm` + `actor-0.wir`..`actor-N.wir`)**:
   Actors execute from deterministic `WIR1` bytecode inside isolated WASM linear
   memory with zero `fetch`, DOM, `window`, or `eval` imports (only four no-op
   WASI preview1 shims). By default, multi-actor builds instantiate **one
   dedicated WASM linear memory per actor** loaded only with its own WIR slice
   (no aggregate `app.wir`), with cross-actor shared-store writes and
   invalidations routed atomically through the broker (`AI-05` / `AI-06`).
   Passing `--no-per-actor-isolation` explicitly opts out to the legacy single-VM
   `app.wir` mode. Separate WebAssembly linear memories also isolate the
   **Unified Broker WASM** and each **Confined Capability WASM** invocation.
2. **Verus-Verified Unified WASM Broker (`fetch_broker_wasm.wasm`)**:
   A separate WASM linear-memory instance compiling the unmodified Verus-verified
   kernels from `crates/fetch-boundary-checked/` (`FM-01..05`) and
   `crates/actor-broker-checked/` (`FM-06..08`, `AI-02..06`). It enforces
   independent declared vs. operator-approved per-actor grants, one-shot
   invocation custody, generational lifetime cancellation and disposal, distinct
   approved origin IDs, request/stream/header budgets, neutral response
   evaluation, atomic batched `B06`/`B07` relays, static slot ownership, and
   `broker_check_data` data-only return verification. See
   [Formal models and proofs](formal-verification.md) and
   [SSR, per-actor isolation, and AOT](ssr-and-aot.md) for details.
3. **Thin Tree-Shaken DOM Shell (`dom-shell.mjs`) and Dual Injected Capabilities**:
   Emits only the host adapters the program uses, with zero compiled actor JS,
   zero `ses.js`, zero `eval`/`Function`/`innerHTML`, and a strict standalone
   CSP (`script-src 'self' 'wasm-unsafe-eval'`, with zero JavaScript
   `'unsafe-eval'`). Hosts mounting `dom-shell.mjs` can inject two capability
   kinds in the same app without SES:
   - **Confined WebAssembly capabilities (`Trust::ConfinedWasm`, `kind: "wasm"`)**:
     Preloaded and authenticated during `mount()` before actor startup,
     SHA-256 digest-pinned (`source_digest`), import-table checked via
     `WebAssembly.Module.imports` against `allowed_imports` (rejecting ambient
     imports such as `env.fetch`), and instantiated in a fresh WASM linear-memory
     instance per invocation behind `fetch_broker_wasm.wasm`. Bundles using only
     `confined_wasm` (or no external neutral providers) and fetch-free adapters
     classify as `applicable_conditional` under `pn3.embed.wasm.confined.v1`,
     conditional on the explicit unproved premises `W-A1..W-A5`.
   - **Trusted-host JavaScript capabilities (`Trust::TrustedHost`, `kind: "js"`)**:
     Receive deeply frozen data-only arguments and a one-shot brokered
     `ctx.transport.fetch` with `broker_check_data` return checks, but execute as
     host-trusted JavaScript (not confined by SES; classified `ineligible` with
     `trusted_provider` under `pn3.embed.wasm.confined.v1`).

| Mode | Actor execution | Relevant limit |
| --- | --- | --- |
| **WebAssembly standalone (`compile-wasm`)** | Zero-dependency WASM actor VM (`app.wir`) + Verus-verified `fetch_broker_wasm.wasm` + tree-shaken `dom-shell.mjs`; `0 B app.js`, `0 B ses.js`, `'wasm-unsafe-eval'` CSP (no JS `'unsafe-eval'`) | Conditional on unproved `W-A1..W-A5` premises (WASM engine isolation, unproved IR lowering and actor VM, unproved `dom-shell.mjs`, intact host/bundle, and unmodeled browser side channels). |
| **WebAssembly embeddable (`compile-wasm-embed`)** | Same WASM isolation without `index.html`, mounted by a host via `mount(rootEl, hostEnv)` with dual `confined_wasm` and `trusted_host` capability injection | Conditional on `W-A1..W-A5` when exclusively `confined_wasm` with fetch-free adapters; `trusted_host` JS capabilities remain host-trusted. |
| **Legacy JavaScript + SES (`compile-web` / `compile`)** | Pinned SES compartments (`ses.js`) with actor-bound APIs; requires `'unsafe-eval'` CSP | Legacy compatibility target. Conditional on unproved `F-A1..F-A6` premises; trusts SES, compiler, host broker/renderer and intact artifacts. |
| **Legacy static JavaScript (`compile-web-static`)** | Statically emitted actor functions in one JS realm, with intrinsic hardening and actor-bound APIs | No `Compartment.evaluate` path; not equivalent to WASM linear-memory isolation or separate SES compartments. |
| Proposed worker-static backend | Dedicated workers and message-mediated effects | Design only; do not rely on it as an implemented mode. |

See [the WebAssembly target reference](../wasm-target.md) for the complete
`W-A1..W-A5` premise table, `pn3.embed.wasm.confined.v1` classification rules,
and C1 boundary-hardening evidence.

HTML is constructed through host DOM operations. Interpolated values become text,
not raw markup. CSS is checked but global, and the shared DOM is not an OS security
boundary. Neither the WebAssembly target nor the legacy JavaScript + SES target
proves absence of timing, layout, exception, resource exhaustion or other covert
channels. Browser scripts outside the admitted runtime are part of the
deployment threat model.

## Keep agent development and policy approval separate

A practical workflow is:

1. Define actor responsibilities, operation contracts and the flow rules the
   application must keep.
2. Approve a minimal policy independently of the application source. Write the
   flow rules as a flow contract and review it as a document of its own.
3. Give the agent the policy as a fixed constraint, plus the desired behavior and
   representative success/failure cases.
4. Let it edit `.wodget` source and reusable modules, then run formatting and
   admission, passing the flow contract to `check` (and to `compile-wasm` /
   `compile-wasm-embed` when producing the bundle).
5. Exercise the emitted application in a real browser, including stale results,
   invalid inputs, disposal, refusal and unknown mutation outcomes.
6. Review source and the result of each contract rule. If authority or a
   contract rule changes, review that change explicitly rather than accepting it
   as a compiler workaround.
7. Build and deploy intact artifacts with the reviewed host, adapters and server
   authorization. Do not add unrestricted JavaScript to bypass the language.

For example, an agent task can say:

> Build a searchable company picker using the approved read capability. Keep the
> policy unchanged. Use typed query resources and keyed rows. Show partial/error
> states, retain selection appropriately, and test selection after reordered and
> cancelled reads. Stop treating the change as UI-only if it needs a new effect.

Do not generate production policy automatically from untrusted source. The CRM
scaffold derives synthetic demo contracts for reproducible local tests; that is
not a production policy approval mechanism.

## What still needs ordinary security engineering

The server must validate authenticated principals, object permissions and mutation
preconditions. A local `update` or an optimistic drag is not a remote transaction.
Cancelling a request does not undo a committed mutation. A receipt ID alone is
not an idempotency key. A page of records is not a stable cross-request snapshot
unless the server contract explicitly provides one.

Protect credentials in the trusted environment rather than putting them in source
literals. Review what reaches URLs and browser storage, origin/CSP/session/CSRF configuration,
adapter integrity, logs and artifact distribution. Run a hosted compiler with
resource/process isolation; see [compiler service limits](../compile-service-limits.md).

These responsibilities do not undermine the language's purpose. They define the
trusted boundary within which the compiler can make agent-authored code easier
to reason about and reject specific unsafe effects before they execute.
