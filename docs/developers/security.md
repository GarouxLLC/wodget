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

The shared graph checker now has narrowly scoped Verus results for slice
preservation, certificate coverage, graph exclusion and witness replay. Ordinary
compiler analysis calls that same Rust implementation. This does not prove that
lowering includes every browser dependency or that JavaScript refines the graph.
Production-derived evidence, build/dependency identity gates and browser
correspondence tests are tracked separately in
[the formal-work ledger](../../verification/README.md) and
[compiler evidence](../../verification/flow-kernel/compiler-evidence.md).
The executable actor-fetch reference model has Verus results for authority
preservation, dispatch authorization and trace mediation (FM-01..03). Its
corollary for the JavaScript runtime remains conditional on documented,
unproved runtime and host premises. No whole-compiler security or
noninterference result is claimed.

The proposed [actor/capability boundary specification](../actor-capability-boundary-spec.md)
develops two stronger, unproved targets: every boundary operation must be mediated
by an actor, and every actor ingress/egress must use a granted capability port.
It includes native input/rendering, CSS/resources, navigation and bounded system
activity. This is future specification work, not a claim that the current native
UI and shared-read checks already form that unified model.
Its [source inventory](../actor-capability-boundary-inventory.md) identifies the
current gaps; the new profile is proposed, not available today.
These targets mediate app-controlled transfers. They do not prevent a trusted
browser owner from copying or printing data already presented to that audience;
app-issued clipboard, print and navigation remain separately authorized effects.

## Four separate questions

For each action or resource, distinguish:

1. **Authority:** may this actor read this compartment or invoke this capability?
2. **Shape:** do arguments and results match their closed types and value limits?
3. **Information flow:** does a data/control dependency that the flow contract
   forbids reach this effect sink?
4. **Business authorization:** may this authenticated principal perform this
   operation on these server-side records right now?

The language/compiler and host implement checks for the first two within their
model. The compiler checks the third only against a flow contract passed to
`check`, and only for the rules that contract states. Without a contract no flow
rule is checked. The backend server must enforce the fourth. Hiding a button,
assigning an actor name, or passing client-side validation does not answer it.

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

No flow check runs by default: a flow rule is checked only when you pass a flow
contract to `check`, and only the rules that contract states are checked.

`--flow-contract` is read only by `check`, so:

- No flow rule is checked on a provider-neutral build. `providers-check` and
  `providers-compile --experimental` read no contract.
- No flow rule is checked on a source that carries
  `browser host contract trusted_document_observers;`. `check` and `compile`
  reject that source with `UIX_PROFILE`; only neutral admission under
  `web-uix-1` admits it.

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

Its edges each join one source to one sink with the label `forbid`. An edge is a
rule: what the source selects must not reach the sink. The frozen names and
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

`checked` covers the flows the contract forbids; a flow the contract does not
forbid is not checked. The analysis runs on the standalone `check` path. Its
[stated limits](../flow-contract-analysis.md#5-stated-limits) list the
dependencies known not to be followed, and
[the analysis as implemented](../flow-contract-analysis.md) describes what the
graph follows.

Only `check` reads a contract. The compile commands accept none, emit no flow
graph and write `flow-contract.evidence.json` with the status `not_requested`.
End-to-end whole-compiler correspondence theorems are not
implemented guarantees.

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

## What the execution modes mean

| Mode | Actor execution | Relevant limit |
| --- | --- | --- |
| Normal checked web output | Pinned SES compartments with actor-bound APIs | Trusts SES, compiler, host broker/renderer and intact artifacts. |
| Static checked web output | Statically emitted actor functions, with intrinsic hardening and actor-bound APIs | No `Compartment.evaluate` path; it is not arbitrary-JavaScript compartment confinement. |
| Proposed worker-static backend | Dedicated workers and message-mediated effects | Design only; do not rely on it as an implemented mode. |

The static path supports no-eval deployment without dynamic JavaScript evaluation. Static JavaScript in
one realm is not equivalent to separate SES compartments. Dedicated workers would
also retain ambient browser facilities unless separately constrained; they would
not automatically prove capability confinement or noninterference.

HTML is constructed through host DOM operations. Interpolated values become text,
not raw markup. CSS is checked but global, and the shared DOM is not an OS security
boundary. The model does not prove absence of timing, layout, exception, resource
exhaustion or other covert channels. Browser scripts outside the admitted runtime
are part of the deployment threat model.

## Keep agent development and policy approval separate

A practical workflow is:

1. Define actor responsibilities, operation contracts and the flow rules the
   application must keep.
2. Approve a minimal policy independently of the application source. Write the
   flow rules as a flow contract and review it as a document of its own.
3. Give the agent the policy as a fixed constraint, plus the desired behavior and
   representative success/failure cases.
4. Let it edit `.wodget` source and reusable modules, then run formatting and
   admission, passing the flow contract to `check`.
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
