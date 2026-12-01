# Actor mediation and capability-complete boundaries

> **Note, 2026-11-13 (IFC-FLOW4, LAB-043).** The revision note below says the
> public/private label system "remains implemented in the compiler until
> IFC-FLOW4". IFC-FLOW4 has since removed it. Where this document says a
> mechanism is label-based in current code ("label-based today"), or names
> `flow_enforcement`, clearance or a classification as existing, it describes
> code that no longer exists. The
> label removal record gives the outcome for
> each row of the dispositions. This note changes nothing else in the document
> and makes no new claim; the targets remain unproved.

Status: proposed specification v0.2, 2026-11-03. The theorem statements below are
**unproved targets**, not implemented guarantees. This document refines FV-1,
FV-2 and FV-6 in verification-design.md. It contains no
proofs, proof tooling or production acceptance claim. Current work remains C1:
contracts, deterministic Rust models and test evidence. Actual mechanization
requires a separately authorized change to the repository's C1-only scope.

Revision note, 2026-11-10 (IFC-FLOW1): revised to agree with the flow contract
specification ([flow-contract-v1.md](flow-contract-v1.md)). Classification, audience and flow
policy are removed from the definitions of authority, AM, CB and port
contracts. The public/private label system has since been removed from the compiler.
It makes no new claim and the targets remain unproved. "Strict
profile" below names the proposed AM/CB profile, not a label-enforcement
strict mode. "Classify" in the catalog sense (assigning an effect to a boundary
entry) is not a data classification.

The companion [source inventory](actor-capability-boundary-inventory.md) covers
current emission paths and their gaps. The implementation plan
defines the first profile's decisions, ordered delivery steps and acceptance
checks. These complete the inventory/planning deliverables, not implementation.

## 1. The two requirements

1. **Actor mediation (AM):** every application-relevant boundary operation has an
   actor principal that actually authorizes and owns it. Host code, CSS, adapters,
   components and libraries cannot originate independent application authority.
2. **Capability-complete actor boundaries (CB):** every ingress or egress across
   an actor's semantic boundary uses a granted, directionally typed capability
   port. Being inside an actor is insufficient authority to communicate.

These are different requirements. A global analytics hook can violate AM even if
all actors obey CB. An actor directly reading browser storage can satisfy actor
attribution while violating CB. Both must hold; assigning an owner label after an
effect occurs satisfies neither authorization requirement.

Neither requirement is defined in terms of the other, and neither depends on a
data classification. The optional flow contract
([flow-contract-v1.md](flow-contract-v1.md)) is a third, independent check
beside them. It cannot grant or withhold authority. AM and CB establish no
flow property. An empty contract leaves AM and CB exactly as they are.

Local evaluation and reads/writes of the actor's own state need no capability
call. Components, pure functions, module definitions and component output events
within that actor stay local. Shared stores, other actors, the browser's native
state and external services are outside that local state boundary. Crossing those
boundaries requires ports, even when the current syntax calls the operation
`reads`, a binding, a native event or a template expression.

## 2. Scope and threat model

The subject is an admitted package and deployment running in a specified host
profile. It is not arbitrary web content or every memory access performed by a
browser process. Application-relevant data includes payloads, native control
values, URLs, headers, credentials used on the app's behalf, resource selection,
errors/status, lifecycle signals and observable effect presence/order/count.

Ingress includes observations of state as well as delivered bytes: keyboard/input
events, focus, viewport/media preferences, clocks, storage values and session
identity are examples. Presentation, accessibility output, print and navigation
are egress. A rejected or cancelled operation can still have observable events;
already issued requests do not disappear because their callers later cancel.

The initial AM/CB target concerns logical untimed traces, including ordered
render-plan commits and explicit native observations. It does not claim pixel-
level confidentiality, protection from a malicious browser/extension/OS or human,
or absence of CPU/cache/heap/wall-clock covert channels. Pixels, global geometry,
user-mediated reentry and shared resource contention require an observation model
for the separate flow theorem. They cannot be dismissed if that stronger claim
is later made. Unmodeled application-caused IO is an AM/CB coverage failure,
not a timing-channel exclusion.

The presentation handoff is explicit: once an approved presentation port exposes a
value to the trusted browser owner, that owner's independent native copy/cut,
browser-menu print/save, screenshot or retransmission is outside the app execution
trace. This is not a data-loss-prevention theorem. Native copy of an existing
presented selection with no app clipboard handler/payload synthesis falls in that
category. Native cut's resulting deletion and paste/input delivery back into the
app still require native ingress ports. An app clipboard handler, synthesized
clipboard payload, programmatic write/print or app-authored export action remains
in scope; a user gesture does not exempt it. Native links/resources whose targets
the app installs also remain in scope. The profile cannot promise to prevent
clipboard contents or manual whole-page printing by the browser owner.

Execution assumptions must be separate:

- **Checked AOT:** authored JavaScript is absent; source admission, generated
  actor code, linking and the host are trusted until corresponding obligations
  are discharged. Shadowing globals is not an arbitrary-JavaScript sandbox.
- **SES compartment:** hostile actor code may be considered for confinement,
  conditional on the pinned SES/browser assumptions and correctly restricted
  endowments. This does not extend static flow guarantees to hostile replacement
  code, and it does not make adapters or the surrounding host untrusted-safe.

## 3. Principals and the bootstrap boundary

An actor principal has identity `(package revision, actor declaration, generation)`.
The declaration is the policy identity; generation is the runtime ownership
identity. A component/keyed instance does not create a new principal. Capability
instances may additionally bind a view/execution/reference lifetime.

The proposed strict profile includes a **closed set of system actor roles** for
necessary bootstrap/session activity. A role is a security principal and state
machine, not an unrestricted host exception or necessarily a source `.wodget` actor.
Applications cannot create these roles, borrow their grants or relabel effects.

| Proposed role | Bounded authority |
|---|---|
| Package loader | Read independently approved package assets by exact manifest identity; install only admitted code/styles; no destination chosen from actor data |
| Session manager | Fixed authentication/session transport and credential custody; publish only an explicit identity/status projection through recipient grants |
| Host status surface | Render approved status/prompt codes on a specified status surface and return typed user replies; no arbitrary actor payload, external telemetry or inherited network grant |
| Surface/navigation coordinator | Arbitrate registered surface, focus/modal, owned route and lifecycle facts through declared ports; no arbitrary actor-state read, network/device IO or grant delegation |

Each role needs the same AM/CB specification as application actors. A package
loader capability must specify origin, resource/digest, request metadata and
credential policy; a same-origin wildcard is not equivalent. A dynamic font/image
selection caused by an application actor remains that actor's operation even if
the loader provides shared caching. Cache misses, failures and delivery remain
associated with the requesting operation and modeled observations.

The initial trust handoff is an approved package, policy and deployment identity
to the loader principal. Prior browser startup, deployment approval and delivery
authentication are environment assumptions, explicitly outside this execution
trace. Embedded program constants are initial program structure, not a secrecy
promise for secrets baked into shipped code. Host-provided configuration, restored
state and identity after the handoff enter through declared initialization ports.
There is no undeclared "initial data" escape hatch.

## 4. Semantic objects

All records below are conceptual; they are not new parser syntax or executable
certificates. Hashes bind identities only relative to independently trusted
expected values; hashes do not authenticate a self-approved package.

```text
Package = canonical program + requested ports + template/resource plans
Authority = independent actor/port grants (reads / uses) + approved bindings
Bindings = approved implementations and endpoint/resource constraints

PortContract = {
    stable_id, direction: ingress | egress,
    family, schema,
    allowed_effects, destination_and_metadata_constraints,
    trigger_rule, lifetime_rule, resource_bounds
}

Grant = {
    actor_declaration, capability_id, allowed_ports,
    binding_identity, policy_revision, attenuation
}

OperationInstance = {
    actor_generation, grant, binding_identity, trigger,
    permitted_phase, request_or_subscription_generation, ownership
}

BoundaryEvent = {
    phase, actor, capability, port, operation_instance,
    resource_or_destination, payload, observable_metadata
}
```

A capability can have multiple ports: query request/result/error; stream
subscribe/item/status; view present/event; storage read/result/write. Schema
validation alone never establishes authority. A port contract carries no
classification or audience. The optional flow contract's forbidden source-to-sink
edges are a separate check and no part of authority. Grant and operation
identities are host-owned
semantic identities, never authority supplied by an actor-controlled string.

Capabilities stay fixed effect contracts, not arbitrary function values. The
initial design forbids dynamic cross-actor grant delegation. Creating a component
or passing an ordinary handle does not transfer a grant. Future delegation must
specify attenuation explicitly; current application libraries cannot mint it.

## 5. Capability families, including native UI

| Family | Egress ports | Ingress ports and ownership |
|---|---|---|
| Provider operation | Closed query/mutation/stream request; defined cancellation | Validated result/item/error/status for that actor and operation generation |
| Shared store | Fixed-field write | Fixed-field read/result and explicitly approved change notification |
| Native surface | Checked presentation plan, control value, focus/scroll intent | Declared input/key/selection/focus/visibility events on the exact owned surface |
| Resource | Install/use a declared image/font/media resource | Decode/load/error observations, under the same resource generation |
| Navigation | Approved route/external destination, context and request metadata | Initial location/history changes through a separately granted observation port |
| Device/storage | Clipboard, preferences, file transfer, print and approved downloads | Selected file/clipboard read/storage result only where the corresponding profile grants it |
| Environment | Subscription configuration | Clock/randomness/viewport/preference/session signals explicitly admitted by a contract |

No new source API for clipboard-read, randomness or file transfer is claimed
here. Existing native paste and internal protocol entropy are separately included
in the inventory. The family inventory prevents new APIs becoming ambient authority
if added. Pure deterministic formatting over supplied values is not environment
access. Capability result data must not smuggle raw functions, DOM objects,
promises, host tokens for another actor or authority-bearing URLs into plain data.

Duplex capabilities must not conflate their ingress and egress ports; each
direction has its own port contract and grant. Whether a value received on one
port may reach a given sink is not an AM/CB question. It is decided only by the
optional flow contract, where an author has written a rule. A display grant
does not imply app-controlled clipboard, print, accessibility output on another
surface or network permission. Independent browser-owner reuse after
presentation follows
the scope rule in section 2. Presentation carries no classification and no
named audience; the presentation dispositions are recorded in
flow-contract-dispositions.md. The browser
cannot exclude its owner
or hostile extensions from inspecting page data.

## 6. Surface syntax and admission

Authors should retain HTML-style elements, standard admitted CSS and typed
bindings. They should not write a capability invocation for every keystroke or
text node. Native constructs lower to explicit port requirements in checked IR:

```text
actor editor: <input value={draft} on:input={edit(event.value)}>
    requires editor.surface.present(control_value: Text)
    requires editor.surface.input(value: Text, occurrence: Trigger)

actor editor: <p>{draft}</p>
    requires editor.surface.present(text: Text)

actor editor: approved image binding
    requires editor.resources.use(exact allowed resource set)
    requires editor.resources.status(...) if status is exposed
```

The notation above is explanatory lowering, not proposed source grammar. A policy
may approve a closed standard surface profile per actor, avoiding one approval
per node. The expansion is versioned and reviewable. Source inclusion only
requests authority; the compiler cannot manufacture policy approval. Node IDs
scope runtime operations, while stable actor/port identities anchor policy.

The compiler emits a complete requirement inventory even for automatic effects.
Its soundness is an obligation, not established by inspecting its own output.
Bindings are admitted independently against this inventory; an existing profile
cannot silently inherit a broader future UI/device/network profile.

## 7. Transition system and authorization witnesses

For a concrete example, suppose `editor` receives a note, displays it on
its granted surface, and can open a help page. The requirements
and grants distinguish at least:

| Port | Contract sketch |
|---|---|
| `note_query.request` | Actor-owned request for a bounded record ID; fixed provider binding |
| `note_query.result` | Validated note, correlated to that actor's live query generation |
| `surface.present` | Text/control plan for editor's owned surface; no independent resource URLs |
| `surface.input` | Typed note edits and occurrence; exact live owned surface |
| `help.open` | Destination chosen from a fixed approved help-route set; fixed metadata/context policy |

Reading the note through an ambient host store violates CB. A background helper
uploading the note without a prior actor operation violates AM. Displaying the
note in its granted surface can satisfy both. Adding it to the help URL violates
the destination/shape contract; choosing whether to open an otherwise valid help
URL based on the note may satisfy AM/CB. That choice is a control dependency
from the note to the open. Only the optional flow contract can prohibit it, and
only where the author wrote a rule naming that source and sink. Replacing that
link with a conditionally loaded approved image has the
same control dependency. These are distinct cases and tests.

State includes actor stores/generations, grants, operations/subscriptions, owned
surfaces, resource installations, shared-store versions, queues, revocations and
host service state needed to explain observable effects. Concrete DOM nodes are
represented by owned surface identities and a backend correspondence relation.

The transition vocabulary includes:

```text
LocalEvaluate / LocalUpdate
OpenOperation / InstallSurface / InstallResource / Subscribe
IssueEffect / DeliverInput / ObserveNative / CommitPresentation
Reject / Cancel / RetireOwner / Dispose / Complete / Cleanup
```

`OpenOperation` requires a grant, exact binding, checked arguments and a permitted
trigger: a live action, declared initialization, admitted event, or scheduled
subscription. A callback cannot supply its own actor identity or create a trigger
chain. Root triggers come from policy-approved initialization/input/subscription
rules; the finite chain cannot justify itself circularly.

An automatic browser action must derive from a previously authorized installation
or from an authorized loader transition. For example, an image request derives
from the actor's checked resource installation; an input edit derives from its
surface's input authority. A request/result phase consumes or advances its
operation state. Duplicate, stale, forged or wrong-owner deliveries reject before
publication into actor state. Exposed rejection/status events also need ports.

Future actions fail after the governing owner/grant is revoked. Previously issued
network effects may finish externally; cancellation is not remote rollback. The
contract specifies whether a late result is dropped or delivered to another
explicitly authorized live observer. Host cleanup needs an attenuated residual
authorization record, permitting only cancellation/release of the already owned
resource. It cannot initiate unrelated IO or publish arbitrary application data.
Host-private disposal bookkeeping may be an internal transition.

Distinguish an external **offer** from an accepted actor delivery. An adversary
can send malformed bytes or synthesize an event; the theorem does not prevent
that offer from existing. A granted transport may stage bounded untrusted bytes
for validation under its operation contract, but only a validated ingress event
crosses into actor-visible values. Rejected offers cannot mutate actor state or
produce new external effects outside declared rejection/diagnostic ports. Native
editing into a control is already input to the owned surface capability, even
when no application event handler is registered; it is not an unmodeled buffer.

Adapters may process data inside their implementation to fulfill an admitted
operation. Their access to buffers, native state and credentials must be scoped
by that operation/system grant. They cannot inspect unrelated actor or host data
and call it implementation detail. Trusted adapter correctness is an explicit
premise until per-adapter correspondence is established.

Runtime witnesses can be ownership objects, closures or checked descriptors; no
per-value provenance tags or production trace log are required. For a proof model,
operation/authorization history can be logical evidence. Any actual persistent
logging would itself need a granted logging capability and port contract.

## 8. Theorem targets

Common premises: the exact package and bindings are admitted under independent
authority; initialization satisfies declared ownership; the selected execution
profile and trusted substrate satisfy their assumptions. Every quantification
below ranges over all reachable traces, including errors and adversarial inputs,
not merely successful test executions.

### AM: actor mediation of boundary operations

For every application-relevant boundary operation `o`:

```text
exists exactly one initiating actor a:
    Owns(a, o)
    and HasPriorAuthorizedTrigger(a, o)
    and EveryConcreteEffectOf(o) is attributable to that operation
```

The actor must be an admitted application or enumerated system principal, not a
host-selected wildcard. Primitive effect/delivery events have one owner; a shared
transaction or broadcast decomposes into an originating operation and separate
recipient deliveries with their own authorization. Physical request coalescing
must retain each subscriber's independent admission and result ownership.

AM excludes independent application IO from helpers, CSS machinery, adapters,
host diagnostics and runtime callbacks. Ownership must be derived from the actual
execution/install chain, not assigned retrospectively. Local private-store access
also has an actor/frame ownership invariant (FV-2); AM does not require capabilities
for ordinary internal computation.

### CB: capability completeness at actor cuts

For every ingress or egress event `e` crossing actor `a`'s semantic boundary:

```text
exists grant g, port p, operation o:
    Granted(a.declaration, g, policy)
    and Owner(o) = a
    and PortOf(p, g) and CorrectDirection(p, e)
    and Binds(o, g, admitted_implementation)
    and Permits(p, e.payload, e.destination, e.metadata, e.phase)
    and ValidOwnershipAtRequiredPhase(o, e)
```

This includes native input and output, shared reads and writes, initial host data,
and result/error/event delivery. A response requires its own ingress contract;
permission to send a request is not permission to admit arbitrary replies.
Actor-to-actor communication requires authorized sender egress and receiver
ingress. A store notification must not expose a write or its occurrence to an
ungranted reader. No direct foreign-state reads or cross-actor component closures.

AM and CB together yield complete actor/capability mediation at the chosen model
boundary. **They do not prove correct information flow.** A request to a granted
endpoint may satisfy both whatever received values it depends on. AM and CB
establish no flow property. The optional flow contract is a separate check an
author may add; it grants and withholds no authority, and an empty contract
leaves AM and CB as stated. FV-3/FV-4 (in verification-design.md, which this
revision does not edit) must additionally
constrain payload, occurrence, destination, order and all modeled control inputs.

### Concrete coverage and refinement obligation

Every concrete application-caused IO, native observation or presentation effect
must map to an abstract boundary event. Only steps without an in-scope observation
may map to silent stutter. The mapping must be defined independently of the
broker's logging; an image load omitted by the broker is still a concrete event.
The backend cannot erase requests by classifying an entire adapter as one silent
step. FV-6 supplies the intended implementation correspondence obligation.

## 9. CSS, navigation and browser-effect closure

| Mechanism | Proposed strict-profile rule and obligation |
|---|---|
| CSS URL/import/font/resource loading | Reject arbitrary author URLs/imports. Generated references require exact resource authorization. CSS variables, font aliases, shorthand, pseudo-elements and conditional rules cannot bypass that resolution. |
| CSS state/media queries | State comes from owned native surface or explicit environment observation ports. No implicit DOM inspection of foreign actors/host state. Dynamic request/presentation dependencies include selector membership and conditions. |
| Cross-root CSS/layout | App-wide pure style definitions may be shared, but instances/effects belong to owned surfaces. Native focus/modal/top-layer and global layout effects need a surface coordination contract. Cross-actor occlusion/geometry remains a flow/isolation gap until rejected or modeled; actor attribution alone does not solve it. |
| Image/font selection | Restrict exact resource set, origin/path and request metadata. Resource authorization does not decide which data may select a resource or its request presence/identity; that is a flow contract matter (host effect `asset_request`), not AM/CB. Shared caching does not remove the request from the requesting actor's modeled observations. |
| Links/forms/history | Native click, keyboard, modified click, auxiliary click, new context and form submission all derive from checked navigation/submission authority. History read and URL change observation are ingress ports. A UI gesture alone is not authorization. |
| Navigation metadata | Specify full path/query/fragment and resulting destination-document visibility; method/body, referrer, credentials, opener relationship, download disposition and automatic metadata where relevant. Omit or reject uncontrollable behavior that exceeds the contract. |
| Redirects/retries | Every resulting request must fit the capability's allowed continuation rules. Initial-host validation alone is insufficient. If native navigation cannot enforce per-hop constraints, constrain the deployment/target contract or exclude that path from the strict profile; do not promise interception the browser does not provide. |
| HTML/SVG and owned views | Closed attributes/elements; no raw HTML/script/event-handler/URL injection. Resource-bearing SVG, media and future iframe features need explicit contracts before admission. Canvas/chart/map adapters declare all IO and events, including hidden tile/font/telemetry traffic. |
| Clipboard, file, print | Separate ports and grants; print authorizes the actual printed surface set, not merely an empty request record. File selection does not grant arbitrary filesystem access. No implicit clipboard read. |
| Browser background behavior | Inventory preload/prefetch, service workers, refresh, favicon/manifest loading, CSP/error reports and comparable emitted behaviors. Disable unsupported app-controlled mechanisms or assign a bounded approved system capability. Deployment-added behavior is part of the admitted environment. |
| Diagnostics/session/telemetry | No unrestricted fallback fetch or raw error-state export. Actor payloads reaching status/logging use explicit ports; credential renewal and continuity use the bounded session role. |

The table is a closure checklist, not a statement that these mechanisms are all
implemented or all controllable through one browser API. CSP is defense in depth,
not an actor-level capability checker. Browser security semantics, network
destination interpretation and credential behavior need explicit environmental
assumptions or per-feature implementation evidence before inclusion.

## 10. Graph correspondence and delegated transport

Retain `(actor, qualified field)` source and `(actor, capability)` sink identities.
Refine a capability node with named ingress/egress ports and join result/event
sources to the admitted operation. For a provider query:

```text
actor input fields -> (actor, query.request) -> approved provider
approved provider -> (actor, query.result) -> actor resource fields
```

For a shared relay, both edges exist:

```text
actor A fields -> (A, shared.write) -> canonical shared location
canonical shared location -> (B, shared.read/event) -> actor B fields
```

The actor/port graph is the logical authority and data-observation graph, not a
claim that all physical bytes visit actor memory. A file transfer may stream an
opaque owned File directly to storage. Its initiating actor must possess both
source-read and destination-write authority, the transfer extent is bounded by
the granted operation, and progress/results use its ingress ports. It cannot
use a handle to amplify either side's authority.

Do not prove mediation by inserting actor vertices into a drawing. The graph's
edges must be derived from independently specified concrete-effect semantics and
valid operation witnesses. Abstracted transport cannot hide a second destination.

## 11. Current implementation gaps and migration

This specification adds no runtime feature. The present implementation provides
useful checks but does not yet have a unified capability-complete boundary model.

| Existing seam | Work required by this proposal |
|---|---|
| `runtime/authority.rs` actor API; `language/authority.rs` admission | Preserve declared/approved intersection; give shared `read` grants and other boundary operations explicit port identities. Do not force local state methods into effect capabilities. |
| `backends/web/dom.rs` native event extraction, bindings and view dispatch | Specify surface present/input/control ports, occurrence dependencies and trusted native state. Raw event objects stay outside actor values. |
| `backends/web/assets.rs` and style emission | Connect generated resource loads to requesting actor or bounded loader grants; track condition/selection effects rather than only resource URL validity. |
| `backends/web/services.rs`, host adapters and session runtime | Catalog every ingress/egress, print surface, error and asynchronous phase; establish system-role contracts. |
| `backends/web/bootstrap.rs`, `javascript.rs`, `static_execution.rs` | Make loader/initial-data transitions explicit; separate SES and checked-AOT assurance premises. |
| Checked AST/IR and flow graph (label-based today; disposition at IFC-FLOW4: the exhaustive flow report is removed, see flow-contract-dispositions.md) | Emit complete native/system/provider port requirements, link to independent policy, and expose coverage gaps. No independent security checker or proof certificate is claimed today. |
| Browser/deployment | Inventory automatic effects, delivered assets, headers, workers and redirects. Backend correspondence and deployment assumptions remain separate obligations. |

Migration must be opt-in and versioned. Existing checked programs cannot silently
be advertised as satisfying AM/CB or acquire new grants. A compatibility tool may
report/suggest required grants; it cannot approve them. HTML/CSS syntax and actor
component composition remain intact while effect requirements become explicit.

## 12. Delivery structure (C1 first)

The [inventory](actor-capability-boundary-inventory.md) now supplies deliverable 1
as a source-audited design baseline. The ordered plan
expands deliverables 2–5 into BC01–BC12, including maintenance of that inventory,
concrete source seams, acceptance checks and migration restrictions. None of those
implementation steps is completed by publication of these documents.

1. **Boundary inventory:** list each implemented browser/provider/system effect,
   actual source function, owning principal, request/result ports,
   trigger, lifetime and error/cleanup transitions. Reject uncatalogued entries
   for the new profile; avoid a catch-all host capability.
2. **Closed Rust model:** define port/grant/operation/event records and a small
   transition model covering one input surface, presentation, query, shared relay
   and revocation. Define errors and resource bounds; keep IO out of the model.
3. **Policy and requirements artifact:** versioned independently approved native
   surface/resource/system grants; canonical identities and binding compatibility.
   Add omission/forgery mutation tests. Implement an independent checker or specify
   compiler/checker soundness as an explicit future trust obligation.
4. **Effect-complete browser profile:** connect native/automatic effects to the
   model, constrain unsupported paths, and retain ordinary source syntax. Run
   independent Rust-driven Chromium observations against adversarial fixtures.
5. **Correspondence evidence:** compare abstract and concrete traces, including
   failed, cancelled and automatic effects. Instrumentation supplies test evidence,
   not completeness by definition. Then, only under separately authorized scope,
   develop mechanized AM/CB obligations and their FV-0/FV-2/FV-5/FV-6 dependencies.

Required falsification cases include: a CSS-dependent image/font load; a resource
selected through a variable; a modified link activation; redirect escape; a stale
input/result callback; DOM/state reads without a surface port; an ungranted shared
notification; print exposing an unapproved second actor; host error telemetry;
session replacement; a forged actor/handle; and an adapter making extra IO.
Controls must also preserve authorized typing, styles, streaming, maps and large
documents without serializing or reparsing values just to enforce ownership.

The first-profile decisions are recorded in the plan: per-actor surface
grants, four bounded system roles, explicit cross-root coordination edges,
actor-local caching without cross-actor request coalescing, same-document routing
without native new-document links, and rejection of whole-page print. Unmodeled
geometry/control influence must fail admission. External navigation, bounded
multi-actor print and transport coalescing need later explicit contracts; they
are not exceptions to AM/CB. Existing profiles remain unchanged.

The initial restriction also rejects session-renewal redirect callbacks. A
preapproved renewal completion port may return only closed status and release
the attempt's registered login surface, including bounded cleanup after
retirement. It cannot navigate or open new network/device operations. Native
recovery confirmation is
replaced by an owned prompt/reply surface; dirty-state projections and prompt
occurrence need explicit granted ports, not ambient host reads.
