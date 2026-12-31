# Developing with Wodget

Wodget is a typed UI language built to let agents develop interfaces freely
**inside explicit boundaries for authority and information flow**. Developers
describe presentation, state and interaction in `.wodget` files. An independently
authored policy defines which actors may read data and exercise capabilities. An
optional flow contract states which sources must not reach which sinks.

Wodget's primary target compiles checked programs directly to **WebAssembly**
(`compile-wasm` / `--target=wasm`): by default, multi-actor programs emit
per-actor deterministic binary IR slices (`actor-0.wir`..`actor-N.wir`) executed
inside **isolated per-actor WebAssembly linear memories**, mediated by the
Verus-verified `O(1)` WebAssembly broker (`fetch_broker_wasm.wasm`) and paired
with a thin, tree-shaken ES module DOM shell (`dom-shell.mjs`). The bundle emits
**0 B `app.js`**, **0 B `ses.js`**, optional streaming HTML SSR (`--enable-ssr`
with strict `confirmReplay` hydration receipts), static layout skeletons and
headless actors, and a strict `'wasm-unsafe-eval'` Content Security Policy with
zero JavaScript `'unsafe-eval'`. Both `check` and `compile-wasm` /
`compile-wasm-embed` check a flow contract when you pass `--flow-contract=FILE`.
Explicit `--no-per-actor-isolation` opt-out and classic JavaScript + SES output
(`compile-web`) remain available for compatibility.

The aim is to make rapid agent-driven development compatible with a small,
reviewable effect surface. Changing a table layout, extracting a component, adding
a derived value or composing a chart should not silently give application code a
new network destination, a database credential, or access to another actor's state. [Why Wodget](why.md) compares this with component frameworks.

The compiler enforces **two distinct security layers**:

| Layer | Mode | What it enforces |
| --- | --- | --- |
| Operator policy + per-actor WASM | **Always on (default-deny)** | Every actor starts with zero network, storage, store-read, or DOM-escape authority. Only capabilities and shared stores explicitly granted in `policy.json` exist, enforced at compile time and at runtime across isolated per-actor WASM linear memories and the Verus-verified `fetch_broker_wasm.wasm`. |
| Flow contract (`--flow-contract=FILE`, `--require-flow-contract`) | **Opt-in (`forbid` & `allow_only`)** | Adds intra-actor value and control-flow rules (`forbid source -> sink` in `schema_version: 1`/`2`, or positive confinement `allow_only` `restrictions` in `schema_version: 2` blocking every outward sink not listed, including `allow: []`). Without `--flow-contract`, no flow rule is checked; pass `--require-flow-contract` to reject builds that omit a non-empty contract (`FLOW_CONTRACT_REQUIRED`). |

Four scoped Verus formal families are verified in CI (**854 obligations** across
`FG-01..07`, `FM-01..08`, `AI-02..06`, `FL-01..03`, and `FS-01`); the rest of the
compiler, actor VM, DOM shell and browser runtime are covered by tests and
remain conditional on explicit unproved premises (`W-A1..W-A5`, `F-A1..F-A6`,
`L-A1..L-A3`). See [Authority and information flow](security.md) and
[Formal models and proofs](formal-verification.md).

## Read this guide in order

1. [Setup](setup.md): tools, checkout, build, local server and troubleshooting.
2. [Hello World](hello-world.md): a complete greeting/counter app with one capability,
   its policy and a flow contract, each declaration explained, and a short
   edit/check/run exercise that ends with a change the contract rejects.
3. [Language tour](language-tour.md): the main features and how they fit together.
4. [Shared data and capabilities](tutorial.md): a runnable two-actor application,
   a reusable component, independent policy, a flow contract and edits that
   violate it.
5. [Language and UI model](language.md): detailed values, actors, components, templates,
   actions, resources, modules and lifetime semantics.
6. [Authority, information flow and agent development](security.md): what the
   compiler checks, what a flow contract states, how to keep policy independent,
   and what stays with the host and the server.
7. [SSR, per-actor isolation, and AOT compilation](ssr-and-aot.md): per-actor
   WASM linear-memory isolation, static layout slots, streaming HTML SSR, strict
   hydration confirmation receipts, and the roadmap to full AOT compilation.
8. [Formal models and proof progress](formal-verification.md): verification goals,
   the four Verus formal models (`FG`, `FM`, `AI`, `FL`/`FS`), obligation progress,
   unproved premises, and Stage 6–7 verification plans.
9. [Build, test and integrate](building.md): CLI reference, artifacts,
   provider integration, deployment modes, diagnostics and compiler
   contribution workflow.

These chapters describe implemented behavior unless marked otherwise. Use the
current compiler output and [the release ledger](../releases/README.md) when
determining current profile support.

## The central design

There are three different things to review:

| Artifact | Owner and responsibility |
| --- | --- |
| Wodget source | Application authors and agents describe typed state, views, pure computations, actions and requested capabilities. |
| Operator policy | The application/environment owner approves schemas, actor grants and provider bindings. Source cannot grant itself authority. |
| Trusted compiler and host | Admit the source/policy pair, emit the program, render views and mediate validated effects. Server authorization remains independent. |

```mermaid
flowchart LR
  Agent[Developer or agent] --> Source[Wodget source and modules]
  Owner[Architecture and environment owner] --> Policy[Operator policy]
  Source --> Check[Parse, link, typecheck and check grants]
  Policy --> Check
  Check --> Checked[Checked AST and typed IR]
  Checked --> Wasm[WASM backend]
  Wasm --> Shell[DOM shell]
  Wasm --> ActorVM[WASM actor VM]
  ActorVM --> Broker[Verified WASM fetch broker]
  Broker --> Services[Approved host and provider operations]
```

A flow contract is a fourth, optional document. It selects sources and sinks and
declares `forbid` edges (`schema_version: 1` or `2`) and/or positive
`allow_only` `restrictions` (`schema_version: 2`, confining a source to only the
listed outward sinks—or none when `allow` is `[]`—while still permitting local
state and rendering). Pass `--flow-contract=FILE` to `check`, `compile`,
`compile-web`, `compile-wasm`, `compile-wasm-embed`, or `--target=wasm
providers-compile` to check its rules, and add `--require-flow-contract` in CI
to fail closed (`FLOW_CONTRACT_REQUIRED`) if a contract is missing or empty.

The browser is not handed arbitrary author JavaScript — or, under the primary
WebAssembly target, compiled actor JavaScript (`app.js`) or a JavaScript
sandbox (`ses.js`). Actors run from deterministic `app.wir` bytecode inside a
zero-dependency WebAssembly VM, and mediated network calls pass through the
Verus-verified `fetch_broker_wasm.wasm` broker. An action names an admitted
operation; it does not construct a URL and call `fetch`. A component requests an
effect through its owning actor; it does not become a new authority principal.
The DOM shell (`dom-shell.mjs`) consumes checked view patches; expressions do
not receive DOM nodes or assign raw HTML. See
[the WebAssembly target reference](../wasm-target.md) for the full architecture
and artifact layout.

## A small mental model

| Construct | What it owns or describes |
| --- | --- |
| `app` | The application composition: imports, actors, shared stores and operation declarations. |
| `actor` | An authority boundary with local state, resources, actions and a view. It is not an authenticated user. |
| `data` | A declared shared compartment with closed fields. It is not a remote database table. |
| `capability` | A named effect contract: shared-field write, query, mutation, stream or host view service. |
| `state` / `derive` | Mutable local data / a pure read-only computation. |
| `component` | Reusable presentation and instance-local state, with typed props, events and slots. |
| `resource` | Actor-owned asynchronous query/stream state with explicit scheduling and disposal. |
| `module` | Compile-time organization of reusable definitions. Importing one does not add grants. |

## What you can build now

The core is intended for varied interactive interfaces, not a CRM-specific language.
Records, collections, typed events, keyed views and resource lifetimes support
lists, forms, streams, diagrams, map-like views and charts. Capabilities connect
those interfaces to an approved environment.

Start from these checked samples:

| Sample | What to learn |
| --- | --- |
| [Hello World](../../examples/hello-world/app.wodget) | Local typed state, bindings, actions, conditional views, one capability and a flow contract. |
| [Layout slots workspace](../../examples/layout-slots/README.md) | Static layout skeleton (`<actor-slot>`), multi-surface `view in <slot>` actors, `headless actor`, least-privilege policy and a flow contract. |
| [Notebook and noticeboard](../../examples/developer-guide/app.wodget) | Shared stores, explicit writes, policy, modules and a flow contract. |
| [Portable notes](../../examples/provider-neutral/README.md) | Your own typed provider, runtime injection, bundling and a local Rust service. |
| [Library demo](../../examples/modules/app.wodget) | Imports, exports, lexical scope and independent component instances. |
| [Chat](../../examples/chat.wodget) | Typed messages, streaming and actor-owned interaction. |
| [Map/chart/canvas](../../examples/map.wodget) | SVG, pointer interactions and a trusted host adapter. |
| [CRM](../../examples/crm/app.wodget) | Records, forms, queries, related data, navigation and optimistic writes. |
| [UIX native controls](../../examples/uix-native.wodget) | Default `web-uix-1` native-control profile and feature negotiation. |
| [Typed slots](../../examples/uix-slots.wodget) | Default `web-uix-1` scoped fills, fallback and instance ownership. |

HTML/CSS support is a checked subset. Arbitrary JavaScript, DOM APIs, URLs,
unrestricted HTML/CSS and arbitrary third-party widgets are not implied. A new
browser facility should enter through a typed language feature or a reviewed host
adapter, with an explicit effect and lifecycle contract.

## An effective agent loop

Give an agent the approved policy and a clearly bounded feature request. Let it
edit source, factor modules and build components; require formatting, admission
(with the application's flow contract, when it has one) and behavioral tests.
Treat an authority-related compiler error as an architectural signal. Expanding a
grant or dropping a contract rule to make an error disappear is a policy change,
not an ordinary UI fix.

When a requested feature truly needs a new effect, specify that effect separately:
its input/output schema, authorized actors, target service, failure behavior,
disposal rules and any flow rule that should name it. Approve that contract before letting the
agent build against it. The compiler can then enforce the resulting boundary
while the agent continues iterating within it.
