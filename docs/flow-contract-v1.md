# Flow contract v1: frozen input, endpoints and diagnostics (IFC-FLOW1)

Status: frozen design, 2026-11-10. IFC-FLOW1 implemented the structural
parser, canonical form, closed vocabularies and JSON Schemas in
`src/flow_contract/`. IFC-FLOW2 (LAB-041) has since implemented input-site
declarations, endpoint resolution and the analysis for the standalone `check`
path only; what it does and where it is imprecise is in
[flow-contract-analysis](flow-contract-analysis.md). IFC-FLOW3 (LAB-042)
scoped that analysis to the contract's rules and runs the frozen `flow.*`,
`locality.*`, `footprint.*` and `exhaustion.*` cases, two of them on a
program that differs from its frozen description (section 9 of that
document). Everything else in this document is **planned, not
implemented**: provider effect-port summaries, discovery, and review
records. The public/private label system has since been removed from the compiler.
Tests are test evidence. Nothing here is a proof, a noninterference claim or
production acceptance.

This document freezes the v1 flow-contract schema, endpoints, and diagnostics.

## 1. Serialized contract

```json
{
  "schema_version": 1,
  "nodes": [
    {"id": "customer_notes", "kind": "source", "label": "CRM customer notes",
     "endpoint": {"kind": "capability_result", "capability": "read_customer",
                  "field_path": ["notes"]}},
    {"id": "external_prompt", "kind": "sink",
     "endpoint": {"kind": "capability_argument", "capability": "summarize",
                  "field_path": ["text"]}}
  ],
  "edges": [
    {"id": "no_customer_notes_to_ai", "from": "customer_notes",
     "to": "external_prompt", "label": "forbid"}
  ]
}
```

The JSON Schema is `fixtures/flow-contract/schemas/contract.schema.json`
(`urn:interface:flow-contract:contract:1`). The schema is published for
tooling; the Rust parser is authoritative and additionally rejects what the
schema does not express: duplicate object keys, a string with an unpaired
surrogate escape, duplicate IDs, dangling or misdirected edges, a
`schema_version` not spelled `1`, the byte and wire budgets below, a label
longer than its bound in UTF-8 bytes (the schema counts characters), and the
tag characters U+E0000 to U+E007F in a label. No schema validator is part of
the repository's tests; section 11 records the one run made outside it.

| Member | Rule |
| --- | --- |
| `schema_version` | Required, the JSON number `1` written exactly so. Any other number (including `1.0`) is `FLOW_CONTRACT_VERSION`; a non-number is `FLOW_CONTRACT_INVALID`. It is examined before every other member and after the wire-level checks (the byte budget, well-formed JSON, duplicate keys, the structural budgets and the root being an object), so a later version is reported as a version mismatch and not by its unfamiliar members. A number JSON itself rejects, such as `01` or `+1`, is `not_json`. |
| `nodes` | Required array, at most 4,096 nodes. |
| `edges` | Required array, at most 16,384 edges. |
| node `id`, edge `id` | Required. `^[A-Za-z][A-Za-z0-9_.-]{0,127}$`. Unique among nodes and, separately, among edges. An edge ID is the rule ID. |
| node `kind` | Required. `source` or `sink`. |
| node `label` | Optional descriptive text, 1 to 512 UTF-8 bytes. Rejected characters (`label_text`): every control character (U+0000 to U+001F, U+007F to U+009F); the line and paragraph separators U+2028 and U+2029; the bidirectional formatting characters U+061C, U+200E, U+200F, U+202A to U+202E, U+2066 to U+2069 and the deprecated U+206A to U+206F; the invisible characters U+200B, U+2060 and U+FEFF; the interlinear annotation characters U+FFF9 to U+FFFB; and the tag characters U+E0000 to U+E007F, which can carry text no viewer shows. U+200C and U+200D are admitted because some scripts need them to spell a word. The text is not normalized. It is display text only and classifies nothing; the list is not a claim that an admitted label cannot be visually confusing. |
| node `endpoint` | Required. One of the four endpoint objects below. |
| edge `from`, `to` | Required node IDs. `from` must name a `source` node and `to` a `sink` node. |
| edge `label` | Required. Exactly `forbid`. |

The empty contract is `{"schema_version":1,"nodes":[],"edges":[]}`; its
canonical bytes (section 1.3) are `{"edges":[],"nodes":[],"schema_version":1}`.
At the compiler boundary an omitted contract is that value. Explicit `null`,
a non-object, a missing member, an unknown member and a duplicate key are
malformed at every level; none of them means "disabled". Duplicate keys are
compared after string unescaping. The complete contract is at most 1,048,576
bytes. Two further wire budgets apply to the document as JSON, before any
member is read: no value has more than 256 containers around it, and no array
holds more than 16,385 items. A valid contract nests six containers at its
deepest and its longest array is bounded by the table above, so the wire
budgets only decide how a malformed document is reported. An array past the
wire budget is `budget` at the document root, whatever member holds it and
whatever `schema_version` says. An array within the wire budget and past its
own bound (`nodes`, `edges`, a field path) is `budget` at that array, also
where another rule would reject the same array. These are parse budgets for
one input document. They are not analysis ceilings, and exceeding one is a
contract diagnostic (`budget`), never a truncated contract.

### 1.1 Endpoints

| `kind` | Members | Node kind | Selects |
| --- | --- | --- | --- |
| `user_input` | `input`, `field_path` | source | Every user-originated value the named input site delivers (section 3). `field_path` must be `[]` in v1. |
| `capability_result` | `capability`, optional `port`, `field_path` | source | One inbound lifecycle port of one capability: `result` when `port` is absent, otherwise `error`, `item` or `terminal`. |
| `capability_argument` | `capability`, `field_path` | sink | The `request` port of one capability. |
| `host_effect` | `effect`, `field_path` | sink | Every delivery into one compiler-owned outward host effect (section 5). `field_path` must be `[]` in v1. |

- `capability` is the source name of a `capability` declaration. Capabilities
  are declared only in the entry application and are unique there, so the bare
  declared name is the module-qualified identity. There is no alias, prefix or
  fuzzy matching. 1 to 1,024 bytes, pattern `^[A-Za-z_][A-Za-z0-9_-]*$`,
  which is the source lexer's identifier rule.
- `port` admits exactly `error`, `item` and `terminal`. An explicit `result`
  is rejected so that one selection has one spelling. `request` and `cleanup`
  are rejected (`port_not_selectable`).
- A `port` member, on any endpoint kind, whose value is a built-in effect
  port ID (`pn.identity`, `pn.completion`, `pn.clock`, `pn.session`), any
  other `pn.`-prefixed name, or an effect family name (`transport`, `clock`,
  `identity`, `session`, `completion`) is rejected with
  `FLOW_CONTRACT_EFFECT_PORT`. On `capability_result` any other string is
  `FLOW_CONTRACT_INVALID` / `unknown_port`, and its message states that
  provider effect ports are not selectable, because a provider-chosen
  transport port ID without the `pn.` prefix cannot be recognized without
  bindings. On the other three endpoint kinds any other `port` is
  `unknown_field`. The same names written as the `effect` of a `host_effect`
  endpoint are also `FLOW_CONTRACT_EFFECT_PORT`, at the `effect` member.
- An endpoint kind that contradicts its node kind (for example a
  `capability_argument` on a `source` node) is `direction`.

### 1.2 Field paths

A field path is an array of at most 32 segments. Each segment is one of:

| Segment | Traverses |
| --- | --- |
| `"name"` (1 to 1,024 bytes) | The named field of a record. Literal; no glob or escape syntax. |
| `{"each": true}` | Every element of a list. `{"each": false}` is malformed. |
| `{"variant": "Name"}` | One variant of a source-declared union. For `option<T>` the one admitted name is `some`. |

A segment of any other shape, `null` included, is `field_path`.

The empty path selects the whole value. A whole-value selection, at the root
or at any prefix, includes every descendant field. Paths traverse records,
lists, source unions and options only. Every other type (text, number, bool,
documents, assets, references and the compiler wrapper types patch, outcome,
form, submission, issue, flags, snapshot and query entry) ends a path:
selecting inside one is `FLOW_CONTRACT_UNRESOLVED` / `path_not_traversable`,
and the author ends the path at that value, which selects all of it.

### 1.3 Canonical form and identity

Canonical bytes are compact JSON (no whitespace) with object members in
ascending key order, `nodes` sorted by `id`, `edges` sorted by `id`. Order is
bytewise on UTF-8 and is the same in every build: the implementation sorts
every object before it writes it and does not rely on the map type the JSON
library was built with. An absent `label` and an absent `port` are omitted;
`field_path` is always written, as `[]` when empty; `schema_version` is the
digits `1`. In a string, `"` and `\` are written `\"` and `\\`; U+0008,
U+0009, U+000A, U+000C and U+000D as `\b`, `\t`, `\n`, `\f` and `\r`; every
other character below U+0020 as `\u00XX` with lowercase hexadecimal digits;
and every other character, `/` and non-ASCII included, as its UTF-8 bytes.
Strings are not Unicode-normalized, so two spellings of one accented letter
are two strings. Field-path order is significant and is preserved. The contract identity is the
lowercase hexadecimal SHA-256 of the canonical bytes. Wodget computes it; a
caller-claimed digest is never trusted. Authored IDs and labels are preserved
exactly. The canonical empty contract has the identity pinned in
`fixtures/flow-contract/positive/empty.digest`.

Every hop that carries a contract (standalone CLI, worker request, or host
transport) must reject duplicate keys and unknown members itself. A hop that
re-serializes through a last-key-wins map is nonconforming. The parser takes
text. A hop that holds bytes decodes them as UTF-8 and rejects invalid
UTF-8; it never substitutes a replacement character.

## 2. Capability endpoints and lifecycle ports

A capability endpoint resolves to exactly one source `capability` declaration,
its operation kind, and, when the declaration is provider-bound, its selected
binding and export. The resolved provider identity is retained in the resolved
contract record so rebinding is visible (review records).

| Operation kind | `request` | `result` | `item` | `error` | `terminal` | `cleanup` |
| --- | --- | --- | --- | --- | --- | --- |
| `query` | sink, input type | source, output type | absent | source, no fields | absent | not selectable |
| `mutation` | sink, input type | source, output type | absent | source, no fields | absent | not selectable |
| `stream` | sink, input type | absent | source, output type | source, no fields | source, no fields | not selectable |
| `view` | sink, input type | absent | absent | absent | absent | absent |
| `store_write` | sink, field type | absent | absent | absent | absent | absent |

- Direction is relative to the actor: `request` is outbound, every other
  selectable port is inbound. No port is both a source and a sink.
- `capability_argument` field paths resolve against the declared input type;
  `capability_result` paths against the declared output type for `result` and
  `item`. `error` and `terminal` carry a compiler-owned outcome and no
  application schema, so their `field_path` must be `[]`.
- A `stream` has no `result` port. `capability_result` without `port` on a
  stream is `FLOW_CONTRACT_UNRESOLVED` / `port_not_on_operation_kind`, as is
  `item` or `terminal` on a query or mutation. Nothing is substituted.
- `view` is a host view operation (`<host capability=...>`). Its argument is
  selectable like any other. What the user types or does in it is a user
  input, selected through an input site, not through `capability_result`.
- `store_write` is `capability NAME writes store.field`. Its argument is
  selectable. The written value is otherwise followed through the store to
  every reader as an ordinary dependency.
- `cleanup` carries no application value and is never selectable.
- Cancellation is a transition, not a port (`src/boundary/model.rs`). It is
  represented as a control dependency: the source-authored conditions under
  which an actor cancels, refreshes or retires a call are control dependencies
  of that call's later `error` and `terminal` arrivals and of the absence of
  its `result` or further `item` arrivals. A rule whose source is the `error`
  or `terminal` port therefore covers a cancellation that decides a write, and
  a selected source that decides a cancellation is followed into the cancelled
  call's arrivals.

One node selects one port of one capability. There is no all-ports selector,
no default beyond `result`, and no rule selects a second port, a related
capability or another rule by implication (spec §1).

### 2.1 What port selection does not bound

Port selection fixes where a rule's provenance starts and where its
prohibition ends. It does not cut the paths between them. Every arrival of a
call depends on that call's request unless the provider contract declares a
narrower summary, so a selected source that reaches a request is carried into
that call's result, items, error and terminal signal and on through their
handlers. Selecting a port as a source adds the data arriving there as a
further origin and never replaces origins already flowing into it.

## 3. User-input sites

Declaration syntax: the optional static attribute `input="name"` on a view
element that can deliver a user-originated value. `name` matches
`^[a-z][a-z0-9_]{0,63}$`. The attribute is inert at run time: it is not
emitted to the DOM and is unrelated to `id`, CSS and accessibility names.

| Element | Values the site covers |
| --- | --- |
| A native control with `bind:PROPERTY={state}` | The bound value. |
| A native element with one or more `on:EVENT` handlers | The typed `event` payload of every handler on that element. |
| `<host capability=OP ...>` | Every event payload that host view delivers. |

An element with both a binding and handlers is one site covering both.

The input ID is `OWNER/name`, and `OWNER` is written with its kind
(owner decision, 2026-11-10):

- in an actor view (including slot content the actor writes), `OWNER` is
  `actor:` followed by the actor's declared name;
- in a component definition (including slot content it writes), `OWNER` is
  `component:` followed by the component's module identity as the module
  linker assigns it (the bare name for an entry-application component,
  `M$PATH::Name` for a library component).

For example `actor:Editor/note_body` and
`component:M$lib/forms.wodget::Field/value`. The kind is part of the ID, so an
actor and a component that share a name are two owners and resolution never
chooses between them. Within one kind an identity names one declaration: a
program in which two actors, or two components, have the same identity is
rejected by the compiler's ordinary checks before any input ID is resolved.

In a contract the whole ID is at most 1,024 bytes and `OWNER` has exactly
these spellings (`contract::valid_input_owner`): `actor:NAME`,
`component:NAME` or `component:M$PATH::NAME`. `NAME` is a source name,
`^[A-Za-z_][A-Za-z0-9_-]*$`, and `PATH` is the linked module path: at most 32
segments joined by `/`, each of one or more characters from `[A-Za-z0-9._-]`
and not ending in `.`, the whole path ending in `.wodget`. That is the linker's
own rule for an import path (`src/language/modules/mod.rs`), except that the
linker also refuses Windows device names as segments and this grammar does
not repeat that list: such an owner is well formed and resolves to nothing.
An actor is not a module symbol and has no `M$PATH::` identity, so
`actor:M$...` is malformed. The kind is lowercase and written once. Anything
else, an owner without a kind included, is `identifier`. The grammar admits
no leading `/`, no `.` or `..` segment and no `:` other than the one after
the kind and the one `::`, so an input ID is never a file path, a relative
path or a URL. It is frozen narrow on purpose: admitting a further owner
spelling later is compatible, and refusing one that was once admitted is not.

Rules, each an `INPUT_SITE` diagnostic at the element:

- the value is a static literal matching the pattern;
- the element is one of the three kinds in the table;
- the name is unique within its owner. With the owner's kind in the ID and
  one declaration per identity within a kind, the full ID is then unique in
  the program.

A site declared in a component covers every static use of that component in
every actor and every runtime instance; a site inside `each` covers every
iteration. Instance-level selection does not exist in v1. Positional
identifiers (`DefinitionId`, `UseId`, `$c{n}_...` names, spans, DOM IDs,
display labels and flow node IDs) are never part of an input ID.

`input` is optional. An unnamed site is not selectable. Discovery and the
actor inventory report unnamed sites, so an author can see what a contract
cannot name. Naming a site changes no behavior and creates no prohibition.

Not input sites in v1, with the reason recorded: drag interactions and
activation gestures (they move or trigger program-owned values, whose origins
are followed as ordinary dependencies; the gesture itself is unmodeled human
behavior, spec §4); URL, preference, timer, clock, visibility and shortcut
inputs (they are capability results and are selected with
`capability_result`).

## 4. Effect and control scope

Frozen from spec §4; restated here only where IFC-FLOW1 fixes a choice.

- Followed: assignments, derived expressions, pure functions, records, lists,
  component props, events and slots, actor and shared state, relays, resources
  and awaited results, and the summaries of trusted host components.
- Control dependencies followed: the source-authored conditions, loops,
  selections and filters that choose a write's arguments or decide whether or
  how many times it occurs; a resource's request arguments, refresh,
  cancellation and arrival for its ready handler; the conditions, collections,
  enabling expressions and option values that render a bound control.
- A shared store write, an application preference relay and a query
  invalidation are in-page relays. They are followed, never treated as a place
  where provenance stops: a value written to a store reaches every reader,
  and an invalidation is a control dependency of each invalidated query's next
  request.
- Excluded, and stated as a limit in results and documentation: rendering,
  browser geometry and focus, native user copy, manual printing by the browser
  owner, timing, a person retyping what they see, what the embedding host
  reads from the mounted document, and server-side or cross-request lineage.
- There is no sanitizer or declassification construct. An overwrite removes
  an origin only where the analysis establishes it.

## 5. Outward host effects

`host_effect` selects one effect by ID. The set is closed and owned by the
compiler (`flow_contract::HostEffect`). One effect ID covers every delivery
into that effect in the program, whichever declaration carries it, so the rule
reads as "the source must not reach this effect". Field precision for one
declaration's argument is written with `capability_argument` instead.

| Effect ID | Deliveries it covers |
| --- | --- |
| `external_open` | The argument of every capability bound to host adapter `external_open`; every native `external:` link value; a document link a reader or editor activates through such a capability. |
| `route_publish` | The argument of every capability bound to `history_push` or `history_replace`; every native `route:` link value; a document link activated through such a capability. |
| `clipboard_write` | The argument of every capability bound to `clipboard_write`. |
| `preference_store` | The argument of every capability bound to `preference_write`, in actor and application scope. |
| `asset_request` | The asset value that chooses which bundled asset is requested, when assets are delivered as files. With inline delivery no request occurs and the effect is absent. |

Every host adapter is mapped to one of these IDs, to a recorded
outside-the-contract disposition, or to "no outward effect" by
`flow_contract::host_adapter_effect`. That function is an exhaustive match
over `providers::host::HostAdapter`, so a new adapter does not compile until
its position is recorded, and the mapping is published in
`fixtures/flow-contract/schemas/vocabulary.json`. The dispositions for effects outside the
contract (`print_page`, `session_end`, `navigation_guard`) and for the two
in-page relays, with the independent check that constrains each, are in the
disposition document. A capability bound to
an adapter outside the effect set is still a capability: its request port is
selectable with `capability_argument`, which selects its argument and the
control dependencies of its occurrence, and nothing else.

An unknown effect ID is `FLOW_CONTRACT_INVALID` / `unknown_effect`: the set
is closed, so this is decided without a program. A known effect the program
never uses is valid and is reported as unused (section 8).

## 6. Provider effect ports

Provider effect ports (`src/providers/neutral/contract.rs`: ID, direction,
family, schema) are not selectable in v1. Discovery lists them as not
selectable.

### 6.1 Mapping between the two layers

Taken from the current compiler. **No code maps an effect family to a
lifecycle port.** They are separate vocabularies:

- A lifecycle delivery is never an effect port. The request is the provider
  function's argument. Result, terminal and failure travel as the completion
  value (`ok`, `end`, `failed`) and items through `emit`
  (`src/providers/neutral/abi.rs`, `src/runtime/provider.rs`).
- Effect ports are ambient observations and effects available to a provider
  during an invocation.

| Family | Fixed ID and schema | Direction | Relation to lifecycle delivery |
| --- | --- | --- | --- |
| `identity` | `pn.identity`, text | ingress | None. An opaque per-invocation identifier. Required of every neutral operation. |
| `completion` | `pn.completion`, bool | ingress | None. It is the provider's observation of cancellation, not result delivery. Required of every neutral operation. |
| `clock` | `pn.clock`, number | ingress | None. |
| `session` | `pn.session`, bool | ingress | None. Session liveness only. |
| `transport` | provider-chosen ID; exactly one egress and one ingress | both | The only contact: when the operation declares the pair, the request leaves and the response arrives through it (`Dispatch::ObservedTransport`). The lifecycle ports remain the request and the completion value. |

### 6.2 Dependency summary of each effect port

- Every egress effect port and every arrival (`result`, `item`, `error`,
  `terminal`) of a call depends on that call's whole request, unless the
  provider contract declares a narrower summary. No narrower summary exists
  in `pn1`; `pn2` may add one without changing this default.
- Every ingress effect port may influence every egress port and every
  arrival of its call. An ingress effect port is not a selected source: it
  adds no origin and removes none.
- An egress effect port is not a sink. What may reach it is prohibited by
  selecting the operation's request fields.
- The actor's decision to cancel reaches `pn.completion`; it is the control
  dependency of section 2 and adds no selectable node.

Consequently effect ports contribute no node to contract analysis. They
appear in discovery and in the actor inventory, and their independent checks
are in the disposition document.

## 7. Opaque operations and footprints

An operation is opaque when the compiler sees a declaration and not a body.
Its footprint is what admission already has: its capability declaration
(operation kind, lifecycle ports and their types), the actors whose `uses`
reach it, its declared effect ports, and the host effects its adapter
performs.

Frozen rule, in this order:

1. Relevance is decided from the footprint alone. A footprint with no value
   summary means "any output of the operation may depend on any input".
2. An operation is on a rule's path only if that reading places it between
   the rule's two endpoints.
3. Only then is a missing summary consulted. A relevant operation whose
   summary the analysis cannot use yields `FLOW_CONTRACT_UNSUPPORTED` for that
   rule and that operation. It never passes silently and is never dropped as
   unrelated.
4. An operation off every rule's path is not examined, with or without a
   summary, and adding a rule elsewhere does not change that.

A footprint is checked once by the component's own admission. Contract
checking validates no footprint. The per-class confirmation, and each class
recorded as lacking a declared footprint, is in the disposition document.

## 8. Validation, locality and statuses

Validation is per endpoint and per rule and linear in the contract. The only
checks that look at more than one element are ID uniqueness and that an edge
joins an existing source node to an existing sink node. Overlapping,
redundant, duplicate and unused nodes and rules are legal. Nothing checks
completeness and no rule is derived from others.

Locality: a rule's outcome is a function of the program and that rule's two
endpoints. Adding, removing or editing another rule never changes it.
Budgets are counts of the document; no budget makes one rule's validity
depend on another rule's content.

| Level | Values |
| --- | --- |
| Contract status in evidence | `not_requested` (no prohibition edges and no effective restrictions; no flow propagation is run) or `checked` (every rule passed). A contract with nodes or allow lists and no rules is `not_requested`. |
| Rule status in the resolved record | `passed`, `violated`, `unsupported`, `unresolved`. |
| Endpoint use | `used: false` marks an endpoint that resolves to a declaration no actor uses or to an input site or effect with no occurrence. Its rule passes and is reported as having no reachable flow. |

A compilation with any `violated`, `unsupported` or `unresolved` rule fails.
`checked` is never reported for a partly analysed contract. `checked` states
that the contract's rules were checked; it is not a statement that the program
is safe.

## 9. Diagnostics

| Code | Meaning | Carries |
| --- | --- | --- |
| `FLOW_CONTRACT_INVALID` | The contract document is malformed. Decided without a program. | A reason from the closed list below and a JSON pointer. |
| `FLOW_CONTRACT_VERSION` | `schema_version` is not supported by this compiler or worker. | The supported versions. |
| `FLOW_CONTRACT_EFFECT_PORT` | An endpoint names a provider effect port. | A JSON pointer to the `port` or `effect` member. |
| `FLOW_CONTRACT_UNRESOLVED` | A well-formed endpoint does not resolve against this program. | Node ID, the rules using it, a reason. |
| `FLOW_CONTRACT_VIOLATION` | A prohibited dependency exists. | Rule ID, resolved source and sink paths, source spans, a witness path, and `value` or `control`. |
| `FLOW_CONTRACT_UNSUPPORTED` | A rule's path crosses something the analysis cannot follow. | Rule ID, the operation or construct, its span. |
| `FLOW_CONTRACT_INCOMPLETE` | Operational exhaustion. The compilation is incomplete. | No partial result. |
| `FLOW_CONTRACT_REQUIRED` | `--require-flow-contract` was set without a non-empty contract. | Fixed diagnostic text. |
| `INPUT_SITE` | An `input` attribute is invalid (section 3). | The element span. |
| `LABEL_REMOVED` | A removed label construct was found (IFC-FLOW4). | The construct and the migration command. |

`FLOW_CONTRACT_INVALID` reasons: `not_json`, `duplicate_key`, `null`,
`shape`, `unknown_field`, `missing_field`, `budget`, `identifier`,
`unknown_kind`, `edge_label`, `label_text`, `duplicate_id`, `unknown_node`,
`direction`, `field_path`, `port_not_selectable`, `unknown_port`,
`unknown_effect`.

`FLOW_CONTRACT_UNRESOLVED` reasons: `unknown_input`, `unknown_capability`,
`port_not_on_operation_kind`, `unknown_field`, `not_a_list`,
`unknown_variant`, `path_not_traversable`.

No diagnostic contains a live value. The structural parser reports one
diagnostic: the first fault in a fixed traversal order (the wire-level
checks, the document root, `schema_version`, the root's members, each node in
array order, then each edge in array order), so the same input gives the same
output. Its message is fixed
text and never repeats a submitted value. The pointer names a submitted member
key only for an unknown member whose key is at most 128 printable ASCII bytes;
otherwise it stops at the containing object. That one case does repeat
submitted text, the key, in the pointer. In one object an unknown member is
reported before a missing one, and of several unknown members the one whose
key is bytewise least. Program-dependent diagnostics
(from IFC-FLOW2) are ordered by rule ID, then node ID, then code. A removed or
renamed source declaration leaves its rule `unresolved`; it is never a silent
no-op.

## 10. Discovery

Discovery is a compiler operation over checked source and selected bindings.
Its schema is `fixtures/flow-contract/schemas/discovery.schema.json`. It
returns, without live records, secrets, credentials or compiler node IDs:

- every named input site with its ID, owner and the actors that reach it, and
  every unnamed site with its owner and source position;
- every capability with its operation kind and, for each lifecycle port,
  whether it is selectable as a source or a sink and its schema identity;
- every provider effect port with its ID, direction and family, marked not
  selectable;
- the selectable host effect IDs, and the effects recorded outside the
  contract with the name of their independent check.

Discovery fabricates no capability and proposes no edge.

## 11. Fixtures

All under `fixtures/flow-contract/`; all data is synthetic.

- `positive/` holds contracts the parser accepts. For each `NAME.json`,
  `NAME.canonical.json` is the exact canonical byte string (no trailing
  newline) and `NAME.digest` its SHA-256. Both were computed outside the Rust
  crate, so the test compares two implementations. `expected.json` lists the
  node and edge counts and whether analysis is requested.
- `negative/` holds single-fault documents: at least one per
  `FLOW_CONTRACT_INVALID` reason except `budget`, plus the version and
  effect-port codes. `expected.json` maps each file to its code, reason and
  pointer. Budget cases and the full list of rejected label characters are
  generated by the test.
- `schemas/` holds the published JSON Schemas and `vocabulary.json` (the
  closed vocabularies as data). An ordinary test run compares them with the
  Rust definitions; only the explicitly ignored `publish_schemas` test writes
  them.
- `records/` holds one synthetic example of each review record
  (review records). They are written by
  hand, not produced by the compiler. A test checks their codes, classes,
  subject members, owners, statements and effect-port names against the
  frozen vocabularies; it does not validate them against the schemas.
- `resolution-cases.json` records the frozen program-dependent expectations
  (unresolved reasons, port and kind table, locality and footprint cases).
  The `resolve.*` and `status.*` cases are executed by
  `tests/flow_contract_analysis.rs` since IFC-FLOW2, and the `flow.*`,
  `locality.*`, `footprint.*` and `exhaustion.*` cases since IFC-FLOW3
  (`frozen_flow_cases_hold`). Every case runs on a variation of that test
  file's notes program, not on the program a case describes, and the two
  `footprint.*` cases run on a program whose opaque operation differs from
  the description
  ([flow-contract-analysis](flow-contract-analysis.md) section 9.1).

No JSON Schema validator runs in the test suite. The schemas are a published
description for tooling; where a schema and the Rust parser disagree, the
parser is authoritative and the schema is the defect.

The repository's tests build `serde_json` with its default sorted map, so
they cannot tell a canonical serializer that sorts from one that relies on
that map. After the stage was committed a reviewer reported that the
serializer relied on it: a consuming application that enables
`serde_json/preserve_order` changes the map for the whole build through Cargo
feature unification. The serializer now sorts every object. One run was made
outside the repository on 2026-11-10 with the compiler built as a dependency
of a scratch crate that enables that feature. Before the change four of the
five positive fixtures produced different canonical bytes and a different
identity; after it all five matched the pinned bytes and digests. The 120
negative fixtures reported their manifest faults both times. That run cannot
be repeated from the repository, so it is an observation and not part of the
test evidence.

One run was made outside the repository on 2026-11-10, during the second
review round, with the Python `jsonschema` package (4.25.1, draft 2020-12).
It is not a repository dependency and the run cannot be repeated from the
repository, so it is a reviewer's observation and not part of the test
evidence. In that run the five schemas were well formed under the draft's
metaschema; every positive fixture and every record example validated; and
the negative fixtures the contract schema accepted were only those whose
fault the schema is stated above not to express (duplicate keys, an unpaired
surrogate escape, duplicate IDs, dangling or misdirected edges, a
`schema_version` written `1.0` or `1e0`, and a tag character in a label).

## 11. `schema_version: 2` additive extensions (`allow_only`, `allow_lists`, grouped `from`, `capability_occurrence`)

`schema_version: 1` canonical bytes and SHA-256 identities are unchanged.
`schema_version: 2` adds:

- **`capability_occurrence` sink endpoint:** `{ "kind": "capability_occurrence", "capability": "<name>" }` (optional `"field_path": []`; canonicalized with `"field_path": []`) selects whether, when, and how many times a capability is invoked independently of its argument payload.
- **Optional top-level `allow_lists`:** `[{ "id": "<id>", "allow": ["<sink_id>", ...] }]` (0..N distinct declared sink IDs, explicit empty `[]` valid; omitted from canonical bytes when empty so existing v2 contracts without `allow_lists` keep identical canonical bytes).
- **`restrictions` (`label: "allow_only"`):**
  - `"from"` accepts either a single declared source node ID string or a non-empty array of distinct declared source node IDs (evaluated independently per source without merging taint provenance).
  - Accepts **either** inline `"allow": [...]` **or** `"allow_ref": "<allow_list_id>"` (specifying both or neither, undefined `allow_ref`, duplicate IDs across `nodes`/`allow_lists`/`edges`/`restrictions`, recursive refs, or unknown fields fail closed).
- **Contract identity vs. semantic normalization:** Contract `identity()` hashes the canonicalized authored document (preserving authored `allow_lists`, `allow_ref`, grouped `from`, and node IDs). During analysis, each restriction's resolved allow set is normalized into a canonical semantic selection (independent of ordering, node aliases, covered descendant fields, and `Selectable` adapters subsumed by `host_effect`) for expansion-plan caching without altering the contract's serialized identity.
