# Flow contract analysis as implemented (IFC-FLOW2 and IFC-FLOW3, LAB-041 and LAB-042)

Status: implemented for the standalone `check` path, 2026-11-10; revised
2026-11-11 after the reviews recorded in section 8; the IFC-FLOW3 work of
2026-11-11 is summarized in section 9, what its reviews found in
section 9.5, what the coverage reviews of 2026-11-14 found in section
9.6, and the owner's decision of 2026-11-15 on asset requests in section
9.7. This document describes
what the compiler does at this stage and where it is known to be imprecise. The frozen names, endpoints and diagnostics are in
[flow-contract-v1](flow-contract-v1.md); the product specification is
the flow-contract design specification. Where this
stage differs from the frozen v1 text, the difference is listed in sections
2.1 and 6.1.

Tests of this stage are test evidence. Nothing here is a proof, a
noninterference claim, a statement that any application is safe, or installed
acceptance. `checked` says that the rules of one contract were checked
against one program by this analysis; it says nothing about flows the
contract does not prohibit.
A `passed` rule says that this analysis found no dependency. Every review
of this stage so far found dependencies of the emitted program that the
analysis did not follow (sections 8, 9.5 and 9.6). Those found were added
or are listed in section 5; that none remain is not established.

Note of 2026-11-13, IFC-FLOW4 (LAB-043): the public/private label system,
`--flow-enforcement` and the `flow` command were removed after this document
was written. Sections 1 to 3 and 9.4 were corrected where they said the label
system was still in place. The analysis itself is described as before. The
"strict" and "disabled" columns of section 9.2 and the comparison with the
exhaustive graph there were measured before the removal and were not measured
again; they are kept as a record.

The [information-flow path inventory](flow-path-inventory.md) maps known source,
sink, propagation, failure and environment families to current coverage, missing
paths and explicit exclusions. It includes the coverage fixes of section 9.6;
its code-reading status is not a new test run or a completeness claim. The
inventory was refreshed against commit `89e81ef`, including section 9.6's second
round, and distinguishes its added paths from remaining CSS, rejection, session,
activation and provider/mount gaps.

## 1. What reads a contract

| Entry point | Reads a contract |
| --- | --- |
| `check::check_profile_with_contract`, `LinkedProgram::check_profile_with_contract` | Yes |
| CLI `check SOURCE POLICY --flow-contract=FILE` | Yes |
| Every other CLI command (`compile`, `compile-web`, `compile-web-static`, `ir`, `providers-check`, `providers-compile`, ...) | No. `--flow-contract` on any of them is an error; a contract is never accepted and then left unchecked |
| Provider-neutral admission (`check_provider_inputs`) | No. Not wired at this stage |

The contract is parsed by `Contract::from_boundary` (LAB-040) before the
program is checked. A caller that supplies no contract, or a contract with
neither prohibition edges nor effective restrictions, gets the status
`not_requested`: no node is resolved, no graph is built and no propagation runs.

No artifact is emitted from a contract check, and the compile commands do not
accept a contract, so no emitted file depends on one.

There is no label behavior: the label system was removed in IFC-FLOW4
(LAB-043). Source and policy carry no label, there is no enforcement mode, and
label-era source or policy is rejected (`LABEL_REMOVED`, `POLICY_VERSION`)
before the contract is resolved or analysed. No flow rule is checked without
a contract.

One ordering exception: the CLI parses the contract document before it
checks the program. A malformed contract is therefore reported first, as
`FLOW_CONTRACT_INVALID` and without reference to the program (v1 §9), even
when the program would have been rejected for another reason. A well-formed
contract never changes which existing check rejects a program.

## 2. Order of checks

1. `sites::collect` runs first, in every compilation with or without a
   contract. It validates each `input="name"` attribute (v1 §3 and section
   2.1), records the element it names, and removes the attribute from the
   source tree. The typed view, every later check and every emitted artifact
   see the program without it. A malformed declaration is `INPUT_SITE` in
   every compilation.
2. Every existing check runs and decides the program for its own reason:
   types and schemas, actor `reads` / `uses`, provider admission, duplicate
   declarations.
3. Only for an admitted program is the contract resolved and analysed. A
   failing rule fails the compilation. Nothing in this step changes what a
   later compile would emit.

Two actors with one name are rejected as `DUPLICATE`, and two components with
one identity as `COMPONENT` (or `MODULE_BINDING` within a module), by the
existing checks in step 2, with or without a contract.

### 2.1 Input-site rules beyond v1 §3

v1 §3 lists three `INPUT_SITE` rules: a static literal matching the name
pattern, one of the three element kinds, and a name unique within its owner.
`sites.rs` enforces those and four more, which the frozen text does not
state:

- An element declares at most one input site. A second `input` attribute on
  one element is `INPUT_SITE`.
- A behavior body cannot declare an input site. The site is named in the
  actor or component view.
- A site is declared on an element written in source. An element with no
  source position is `INPUT_SITE`.
- `<slot>` and a component instance are not one of the three element kinds,
  so `input` on either is `INPUT_SITE`, with one exception: on an instance
  of a component that declares a property named `input`, the attribute is
  that property. It is left in place and is not read as a site.

`input` is therefore a reserved attribute name on native elements, host
views, slots and instances of every component without a property of that
name.

v1 §3 also says that timer, clock, visibility and shortcut inputs are not
input sites because "they are capability results and are selected with
`capability_result`". At this stage that reason does not hold for them.
The `timer_once`, `timer_countdown`, `relative_clock`, `visibility` and
`shortcut` adapters are admitted only as `view` operations, and v1 §2
gives a view no result port: a `capability_result` rule on one is
`FLOW_CONTRACT_UNRESOLVED` (`port_not_on_operation_kind`). What such a view
reports is selectable only by naming the host view as an input site
(`user_input`). An unnamed one cannot be selected at all (limit 31). URL
input (the `history_watch` item) and preferences (the `preference_read`
result) are capability results as v1 §3 says. The frozen text is not
edited (coverage review SRC-4, section 9.6).

## 3. Structure

| File | Role |
| --- | --- |
| `src/flow_contract/sites.rs` | Input-site declarations: validation, identity, removal |
| `src/flow_contract/lower.rs` | One pass over the typed IR to a flow graph of `Place` nodes and edges |
| `src/flow_contract/kernel.rs` | Graph facts, `transfer`, the backward slice `backward` and its independent check `closed`, the worklist `solve_within`, the independent `certifies_within` check and the `witness` replay. No I/O, no compiler IR, no label |
| `src/flow_contract/analysis.rs` | Resolves contract nodes to graph nodes and field paths (`analyse`), decides each resolved rule on the graph (`decide`), builds diagnostics |

A fact is "the value at this path of this node, and everything below it,
depends on this seed", with a flag recording whether any step on the way was
a control dependency. An edge carries a list of steps:

| Step | Effect on a fact |
| --- | --- |
| `select` | Keeps the part of the fact under one component (field, variant, element) |
| `wrap` | Places the fact under one component |
| `flatten` | The result has no structure: a fact about any part of the value becomes a fact about the whole result |
| `whole` | Only a fact about the value as a whole passes. A fact about one component is dropped |
| `control` | Marks the fact as a control dependency |

A rule result is reported only when `closed` accepts the set of nodes the
propagation was confined to (section 3.1), `certifies_within` accepts the
solution `solve_within` produced (the solution holds every seed inside that
set and is closed under every edge into it) and, for a violation, when
`witness` replays the recorded path edge by edge. Anything else is
`FLOW_CONTRACT_INCOMPLETE`.

### 3.1 What is and is not contract-scoped

Spec §5 asks for a backward slice from the selected sinks and for summaries
shared across overlapping rules. As implemented since IFC-FLOW3:

- Provenance is contract-scoped: only the sources the contract's rules name
  are seeded. No origin is computed for a value no rule names.
- Propagation is sink-scoped. For each source, the nodes from which one of
  the sinks its rules name can be reached are computed first (`backward`),
  and the source's facts are propagated only inside that set (the slice).
  `closed` checks the set without regard to how it was computed. A sink
  with no occurrence in the program contributes no node, and a source all
  of whose sinks are such has an empty slice: nothing is propagated.
- A propagation is shared by every rule whose source resolves to the same
  places and paths, whichever node IDs the contract gives them. Its slice
  is taken from the sinks of all those rules together. Values the analysis
  cannot trace (limit 7) are followed once for the whole contract, to every
  sink some rule names, and only when the program has such a value.
- The graph is not sliced. For any contract with at least one edge the
  whole program is lowered to one graph, bounded by the graph and walk
  budgets of section 6. The lowering does not read the contract, so its
  cost is the same for a narrow contract and a broad one (section 9.2).
- There is no per-component or per-action summary: a component is lowered
  once per instance. What is shared is the graph, built once per check, and
  one propagation per source. Nothing is reused between different sources
  or between checks.
- No other graph is an input. The contract analysis is given the program,
  its policy and its bindings (`analysis::Inputs`). The label analysis's
  graph, its 2,000,000-edge ceiling and the test that compared a report
  under strict and disabled enforcement were removed in IFC-FLOW4. One
  older ceiling still stands in front of a contract, as a check of its
  own: every compilation builds the endpoint inventory
  (`analysis::inventory::collect`: endpoints, no edges), which is
  `FLOW_SIZE` above 16,384 endpoints. It rejects the program before the
  contract is read (section 2). The number is not read by the contract
  analysis and changes no contract result; a program over the endpoint
  ceiling cannot be checked against a contract at all. Removing that
  ceiling is a change to provider and shared-location admission and is not
  made here.

### 3.2 Intended verification targets

The split exists so that a later stage can state and check two things
separately. Both are **unproved targets**. No proof exists and no proof
tooling is used in this repository.

- Kernel target: if `closed(graph, roots, slice)` and
  `certifies_within(graph, seeds, slice, solution)` hold, then every fact
  obtained from a seed by applying `transfer` along a path of `graph` that
  ends at a node of `roots` is covered by a fact `solution` holds at that
  node. This concerns `transfer`, `closed`, `certifies_within` and
  `compatible` only; `backward` and the worklist are not trusted.
- Decision target: `decide` reports a rule as passed only when no fact of
  its source is held at its sink, its source's element was found, no fact
  of its source is held at `Lost`, and no fact of `Unknown` is held at its
  sink. `decide` is separate from resolution and from the wording of
  diagnostics so that this can be stated over a graph alone.
- Lowering target: the graph over-approximates the value and control
  dependencies of the emitted program, within the scope of v1 §4. This is
  the larger statement and stays with `lower.rs` and its tests. The reviews
  of this stage found seventeen places where the graph missed a dependency,
  and the author found five more while answering them (section 8). Sixteen
  of the seventeen are fixed; the last stays a stated limit by the owner's
  decision of 2026-11-11 (limit 25). The two reviews of IFC-FLOW3 found
  eight more, and fixing the first four of those turned up seven (section
  9.5); those fifteen are followed now. The four coverage reviews of
  2026-11-14 found fifteen more that are followed now, and one more,
  program-directed focus moved by a `focus` call, was found while fixing
  them and is followed too. They also found five that stay stated limits
  (A-F4 and S7 in limit 40, S2 in limit 8, S6 and S8 in limit 42), one that
  was closed outside the lowering (S3, limit 41), and one rejection they
  named and did not build (SRC-7, limit 25) (section 9.6). A second round
  of four reviewers found twelve more, several in the shapes the first
  round's fixes had just covered (labels, shortcut views, program-directed
  focus) and two found by two reviewers each; those twelve are followed
  now. It also found one that stays a stated limit by the decision of
  2026-11-11 (N1, transport refusals, limit 25), and stated limits that
  were wrong or incomplete. That was the last review round: nobody has
  reviewed its fixes (section 9.6). That is the kind of defect this
  target is about, and it is a reason to expect that others remain.

Every delivery to a capability goes through one function (`Lower::request`),
which re-checks the actor's `uses` grant. A delivery without the grant makes
the analysis `FLOW_CONTRACT_INCOMPLETE`, because the authority check has
already rejected such a program and a disagreement means one of the two is
wrong. That the emitted page performs no effect outside the lowered effect
places is not established here; it remains with the backend's admission and
its tests.

## 4. What the graph follows

In this table "every part of" is a `flatten` step and "as a whole" is a
`whole` step (section 3).

| Construct | Dependency recorded |
| --- | --- |
| State, shared store fields, derived values, action parameters | One place each. Places accumulate: a write never removes an earlier fact |
| Record construction and field read | Field precise (`wrap` / `select`) |
| List construction, `{#each}`, `for`, `map`, `find` | Element precise (`each`). `map` and `find` also carry the list as a whole, and the predicate of `find` is a control dependency of its result. When the elements are options, every part of each element is also a control dependency of the result of `find`: at run time an absent element that is found and no element found are the same absent value, so an element decides whether the result is present (limit 2) |
| `filter`, `take_while`, `drop_while`, `sort_by`, `sort_desc_by`, `distinct_by` | The elements are kept; the predicate or key is a control dependency of the result |
| `any`, `all` | The list as a whole and every part of the predicate |
| Any other transform | Every part of the list and of the body |
| `fold` | The item selects `each` from the list. An accumulator place receives flattened initial and body results; the body reads that place, forming a feedback equation solved to a fixed point. The result also carries the list as a whole and body control. Flattening loses accumulator field/variant precision (details) |
| `join` | Ordinary builtin-call lowering retains every part of the elements and separator |
| `match` expression, option `Some` binding | Variant precise in each arm; the scrutinee as a whole is a control dependency of every arm |
| Operators, unary operators, non-record field reads | Every part of each operand |
| Builtin calls | Every part of every argument (`Step::Flatten`), including all Tier 1–3 type conversion calls (preserving payload, lossy/projection, cross-field JSON encode/decode, secondary-argument, and `Step::Whole` option-presence/validity flows), except `value_or(option, fallback)` (keeps the fields of both; the option as a whole decides which) and `has_value(option)` (the option as a whole) |
| `length` of a list | The list as a whole |
| `if` expression, action `if`, view `{#if}` | The condition is a control dependency of everything written, invoked, called or bound inside |
| Action `match`, action `for`, view `{#each}` | The scrutinee or collection as a whole is a control dependency of everything inside |
| The `key` of `{#each}` and of `{#outlet}` | Control dependency of everything inside the block and of what the controls inside it report: a changed key replaces the row, starts component state inside it again and stops an action it owns. `{#outlet}` is a keyed block over one value |
| An action `for` whose body awaits | The body is lowered a second time under what the first pass awaited, so what one iteration awaits is a control dependency of the next |
| What follows an action `for` | The collection as a whole, and what the body awaited, is a control dependency of every statement after the loop: a loop given more items than its declared `limit` stops the run before the first iteration |
| `emit` | The values reach the parameters of the handler the output is bound to. The handler depends on the control context at the `emit` and on the control context the action ends with: an output is delivered after the run and only if the run succeeded, so what decides the statements after the last await, loop or `emit` of the action decides the handler, wherever in the action the `emit` stands. An `emit` can itself stop the run (`OUTPUT_LIMIT`): the runtime fails it when the run has emitted 64 outputs or the actor holds 256 that are not yet delivered, and the failed run drops every output it emitted. So the control context at each `emit` is a control dependency of every statement after it, of the context the action ends with (and so of its outputs' handlers and its status), as an awaited call is. One place for each actor receives the control context at every `emit` of the actor and is a control dependency of what follows every `emit` of the actor: the outputs every run holds decide whether another run's `emit` fails (limit 45) |
| Gating attributes `disabled`, `hidden`, `inert`, `readonly`, `multiple`, `open`, `popover` | Control dependency of the element's binding, its handlers and everything inside it. Other dynamic attributes decide what the rows below say and nothing else: `value`, `checked` and `option` (a bound control), the text and `value` of an option (a bound control), `for` on a `<label>` (labels), every `drag:` attribute and in `web-legacy` the `data-drag-`, `data-drop-` and `aria-label` attributes of an element in a drag role (drag interaction), `focus-on-mount`, `autofocus` and `focus-fallback` (program-directed focus), `ref` (focus and scrolling), `route:`, `external:` and asset-typed attributes (host effects), and the arguments of `on:observe`. Every dynamic attribute of an element is in the payload of the events of that element and of every element around it (event payload). A dynamic `class` decides the presentation the focus and scroll adapters and the drag engine read, which is not followed (limit 37); `tabindex` decides whether an element can take focus, which is browser focus (limit 11); `spellcheck` decides what a browser's spelling service is given (limit 42); `title` and the other `aria-*` attributes decide nothing at event delivery |
| Event policy expressions (`event:NAME={prevent:...,stop:...}`) | Control dependency of the element's binding, its handlers and everything inside it, and of every handler of every element the element is inside: a stopped event does not reach them, and a prevented key or pointer press is also the click, change or submission that does not follow. A policy is evaluated against the payload of the event it decides on. With a policy go the `{#if}` conditions, the `{#each}` collections (as a whole) and the gating attributes between the enclosing element and the element that declares the policy: they decide whether that element is there to receive the event, whatever the policy expression reads. What every policy reads, with what shows its element, also reaches the place of dialogs and popups where the page has one: a stopped pointer press does not reach the listener with which an open popup closes when the page is pressed outside it. The attributes of an element in a drag role count as a policy of that element (drag interaction) |
| A bound control | Its bound state receives the named site, the control's dynamic `value`, `checked` or `option` (the value a radio stands for), the values offered inside it (such as `<option value={...}>`, and in `web-legacy`, where an `<option>` may have no `value`, the text of such an option, which the browser reports as its value), and as control the `{#if}` conditions and `{#each}` collections that render them, the actor's label place (labels) and the page's focus place (program-directed focus). A control bound to a `doc_text` or `option<doc_text>` also depends on the document ledger: typed text the ledger refuses leaves the control invalid and its state unchanged (document retention) |
| Labels | A click on a `<label>` activates the control its `for` reference names, or with no `for` its first labelable descendant: it toggles a checkbox or radio, focuses or activates a field or button. A `for` whose element is not mounted is removed by the runtime, and the label then activates its first labelable descendant. One place for each actor whose view holds a `<label>` receives, as control, every part of each dynamic `for`, what shows each `<label>` (the conditions, collections, keys, gating attributes and event policies around and on it), what shows each element inside one, every part of what a host view inside one is given and what shows it (a host view can render the label's first labelable descendant), and every part of each `ref:` alias of a component instance. Where a label of the actor carries a `for`, the actor's references place (focus and scrolling) reaches it too, because what mounts and names each referenced element decides whether the `for` stands. It is a control dependency of every bound control, every element event and what every host view of the actor reports (limit 43) |
| Program-directed focus | During a commit the runtime moves focus on its own: to an element with `focus-on-mount` or `autofocus` that the commit mounts, and to the element a `focus-fallback` names when the focused element inside it is removed. A `focus` call moves focus outside a commit, and a submission that does not validate moves it to the first invalid control of the form. After a commit the runtime tells each `focuswithin` element that held focus before and does not hold it after that focus left; one that focus left outside a commit is not told and reports differently later. The person's next key presses and typed text reach the element focus was moved to, and a shortcut view does not report a press that lands in an editable control. One place for the page, where some element carries one of those three attributes, some actor uses a `focus` capability or some view holds a form that can move focus (in `web-uix-1`, whose runtime validates every control and marks invalid drafts, every form; in `web-legacy`, where the browser validates and the profile admits no constraint attribute, a form holding an input whose type checks its text, such as `email`, `url`, `number` or a date or time type), receives as control what shows each element that carries one of the attributes, every part of the dynamic ones, every part of every request to a `focus` capability, and every part of the payload of each form (the named sites, bound values and dynamic attributes, `required` among them, of the controls inside it) with what shows it. It is a control dependency of every `focuswithin`, `keydown`, `keyup`, `textkeydown`, `input` and `change` handler, every bound control and what every shortcut view reports, in every actor. Author `focus` and `blur` handlers are not delivered for focus moved during a commit, by a `focus` call or by validation, and do not receive the place; after a keyboard drop the drag engine returns focus to the source, which in an actor without references does deliver the source's `focus` handler, and that is not followed (limit 44) |
| `invoke`, resource arguments, `when` / `watch`, activation, host view argument and reference | Delivered to the capability's request port, with the current control context |
| `refresh`, `cancel`, resource commands, `invalidate` | The control context reaches the resource's request port, and so its arrivals. A command's key reaches it too, with every part of the key. A `refresh`, a resource command and an `invalidate` flush the actor's resources at once, and a cached result delivered then runs a resource's `ready` handler inside the commanding run; so after each of them the freshness of the fields the action captured is a control dependency of what follows, as after an `await` (a field an action captured). A `cancel` does not flush. `append` on a cursor resource asks for the page after the last one: the `next` field of each result of the resource's operation reaches the request under the cursor's input field, as a value, and the resource's status is a control dependency of the request, because nothing is asked while the resource is pending, failed, complete, capped or without data (limit 35). A command with a key stops the run when the family holds no member under it: every part of the key and of the resource's request is a control dependency of the statements after the command |
| Cancelling an action | The control context reaches the cancelled action's call, and so what reads its status |
| The status of an action | `pending` and `error` of an action receive, as control, what leads to its call and the control context the action ends with: a run that fails leaves an error and one that has not ended leaves the action pending, whichever statement stopped or held it. A loop given more items than its limit, an awaited arrival, the freshness guard, a keyed command that names no member and an `emit` over the output limit are in that context. A rejected value and a render fault are not (limits 25 and 26) |
| A mutation declared `invalidates QUERY` | Each arrival of the mutation, as a whole, is a control dependency of the request of every actor that holds a resource on that query |
| `await` | The result is the awaited port's value; every arrival of the call, as a whole, is a control dependency of the statements after it |
| A field an action captured | The runtime checks at every effect of a run that no field the action captured was written by another run since the run began (a state field it reads or sets, a shared store field it reads), and stops the run (`STALE_ACTION`) when one was. Another run can write between two effects of a run only while the run waits, or while a resource command or an `invalidate` of the run delivers a cached result whose `ready` handler writes. So what such a field holds as a whole, and what decides each write to it or to one of its components, by any action or bound control, is a control dependency of the statements after every await, resource command and `invalidate` of that action, and of its status. No other way for another run to write between two effects of a run was found, and nothing is added after other statements (limit 19) |
| The reference budget of an actor | The runtime counts each reference value an actor creates, and the bytes of its keys, and refuses a new one past 50,000 or 2 MiB (`REFERENCE_LIMIT`); what the actor root created is released only with the actor. One place for each actor receives every part of every key and owner of a keyed reference, or of one a component instance owns, that the actor reads in its view or its actions, and the actor's references place (what mounts and names each referenced element). It is a control dependency of the statements after each such read in an action and of that action's status (limit 48) |
| What leads a run to an `await` | While a run waits, a later dispatch of the same action is dropped, queued or counted against the limit of active runs. So the control context at an await is a control dependency of every statement of the action, statements before the await included, and of what reads the action's `pending`. The awaited call's own arrivals are not part of that context (limit 17) |
| Whether an event occurs | For every element event except `click`, `keydown`, `keyup`, `pointerdown`, `pointermove`, `pointerup`, `pointercancel`, `pointerenter`, `pointerleave`, `focus` and `blur`, and for every event of a host view, the event payload is a control dependency of the handler whether or not the handler reads it: a `change` is reported only when the selection or text differs, a submission is validated before `submit` or `invalid` runs, and a host view reports according to what it was given. The eleven listed events are taken to occur whatever the element holds (limit 5). Every element event also depends on the actor's label place (labels) and on the page's shortcut place (shortcut views); a `focuswithin`, `keydown`, `keyup`, `textkeydown`, `input` or `change` handler on the page's focus place (program-directed focus); and a `pointerup`, `pointermove`, `pointercancel`, `pointerenter` or `pointerleave` handler on the page's pointer place (pointer capture). What every host view reports also depends on the actor's label place and the page's shortcut place |
| Pointer capture | The runtime captures the pointer for an element whose `on:pointerdown` handler it delivers, and the later pointer events of that press then reach that element and not the one under the pointer. One place for the page, where some element has an `on:pointerdown` handler, receives what decides the delivery of each such handler (its control context, gating attributes, policies and drag attributes, and what is inside it) and is a control dependency of every `pointerup`, `pointermove`, `pointercancel`, `pointerenter` and `pointerleave` handler of the page (limit 47) |
| Program-directed scrolling | A `scroll_to` call scrolls, a `focus` call scrolls unless it asks not to, and an element that takes focus when mounted and the first invalid control of a form are scrolled into view. A `visibility` view reports what is in view. One place for the page, where some actor shows a `visibility` view, receives as control every part of every request to a `scroll_to` or `focus` capability, what shows each element with `focus-on-mount` or `autofocus`, and the payload of each form that can move focus (program-directed focus). It is in what every `visibility` view reports. It does not reach `asset_request`: an image that loads lazily is taken to be requested whenever it is shown, as one that loads at once is (section 9.7, limit 46) |
| An `on:observe` handler | Every part of each argument is a control dependency of the handler: an observation is delivered when what its arguments evaluate to differs from what was last delivered. The observations of an actor wait in one queue with a ceiling on its entries, their size and the deliveries of one drain, and an actor that reaches it stops every observer. One place for each actor receives every part of every `on:observe` argument of the actor and what shows each observing element, and is a control dependency of every `on:observe` handler of the actor (limit 45) |
| What a handler held when it dispatched an awaiting action | The runtime compares what the handler's arguments and activation argument read from the view at the event with what they read after each await, and stops the run on a difference. Every part of those values is a control dependency of every statement of the action, kept per action for all the handlers that dispatch it |
| `await settled`, and the handler of an activation | The value is the call as `outcome<T>`: the result port under `Returned` with its fields kept, every other arrival under `Failed` and `Unknown` with no structure, and every arrival as a whole deciding which arm it is |
| A resource | `data` receives the result port. `status`, which also stands for `error`, receives every part of the request and of each error or terminal arrival, and the result port as a whole. A settled snapshot and keyed entries receive both. An error or terminal arrival does not reach `data`. A resource whose argument reads other resources is requested only while each of those is ready and has finished its `ready` handler: the status of each such parent is a control dependency of the request. A `ready` handler runs under the data as a whole and the status, and the status of the handler's action is a control dependency of the resource's status: a handler that fails fails the resource. A resource is requested again whenever the key it was last requested under changes: its argument, its `watch` value, a parent's revision or an invalidation. So every part of the argument is a control dependency of the whole request, as `watch` is, and through the request of the resource's status and of every arrival (limit 38). That covers the refusal of a first cursor page as well: a request whose cursor input field is not null is refused whole and the resource fails, for a family when the field of any member is not null (limit 35). With a `cursor` or a `cache`, and for every stream, every part of each result or item is also a control dependency of `status` and `data`: a page whose `next` and `more` fields disagree or repeat, whose revision differs or whose merged rows pass a declared limit is refused, as is a result too large for its cache, a stream fails once the bytes or the number of the items it delivered pass its budget, and a refused result fails the resource and leaves the data it held (limit 34). The cached resources of one actor share a byte ceiling and one place: every part of what each asks for and holds reaches it as control, and it reaches the status, data and request of each |
| A capability's request | Reaches every inbound port of the same capability for the same actor (spec §4: every arrival of a call depends on its request). A store write reaches the store field |
| A `preference_write` capability | Its request reaches one place per storage identity (the namespace, session, version, key and scope of the binding configuration, and for the `actor` scope, the default, the actor), and that place reaches the result of every `preference_read` capability with the same identity. The stored value arrives under the result's `value`, as present, with its fields kept. The request as a whole decides whether anything is stored, and so does every part of it, as control: a value whose serialized form is over the binding's size bound is rejected before storage changes, so each field decides whether a later read returns this write or the one before it. Every part of what is stored is also a control dependency of the reader's error port, because a read fails when the stored value is over the reader's own bound. Retiring the page (a `session_end` call) deletes every preference key the page wrote or read, so every part of every `session_end` request and of every `preference_read` request reaches `preference_store` as control (limits 40 and 42) |
| A published route | The `route_publish` effect reaches the item port of every `history_watch` capability, whichever actor or native link published. A `history_watch` whose binding names a `fallback` route replaces the page location with that route whenever it reads a location that does not parse: when it is requested, and on each history arrival and published route after that. The route it writes is fixed. Every part of the watch's request, which holds the control context of the resource (its `when`, `watch` and parents), reaches `route_publish` as control. History arrivals and published routes already reach the watch |
| Navigation guards | Before the page opens an external address, writes a history entry, follows a native link or accepts a history arrival, the runtime asks every active `navigation_guard` view of the page in turn, whichever actor shows it, and goes on only if each allows it. Every part of what any guard view is given is a control dependency of `route_publish`, of `external_open` where the program has an `external:` link or uses a capability bound to it, and of every arrival of every history and external-open capability any actor uses. Every part of what reaches those two effects, and of what the other guards are given, is a control dependency of what each guard reports: a guard reports when a navigation is asked for and no guard before it refused. `capability_argument` on the guard capability selects what the view is given |
| Dialogs and popups | Every `<dialog>` is shown modal. While one is open nothing outside the topmost can be interacted with, in any actor of the page; a popup is shown only while its anchor is, and only the popup shown last is asked to close; and a host adapter asks whether a modal dialog covers the view or element it acts on before it reports a shortcut, accepts an editor command or moves focus. One place for the page receives, as control, every part of what shows each `<dialog>`, each element with a dynamic `popover` and each element whose `id` a popup of the same actor names as its `anchor`: the conditions, collections and gating attributes around and on it. It also receives what every event policy of the page reads, and every drag attribute of an element in a role, with what shows the element that declares it: a popup closes when the page is pressed outside it, through a listener on the document that a stopped press does not reach. That place is a control dependency of every bound control, every element event, every drag role, every `route:` and `external:` link, what every host view reports, every source port of every capability bound to a host adapter, and the navigation request a link in a document reader makes. The place says only that some dialog or popup of the page may be shown: which view or element an adapter acts on, and whether that is inside the dialog, is not part of it. A command reaches an editor only from a run that an event or an interaction began (a `ready` handler may set local state only), so what a command leaves in an editor depends on that place through the run, and no edge of its own is added. A program with no `<dialog>` and no dynamic `popover` has no such place (limit 33) |
| Shortcut views | A `shortcut` view listens for key presses on the page and reports one that matches its keys unless the press was prevented or stopped before it arrived: by another shortcut view that matched it while enabled, or by an element whose event policy prevents or stops the event. One place for the page receives, as control, every part of what every shortcut view of any actor is given, and what every event policy of the page reads together with what shows the element that declares it (the drag attributes of an element in a role count as a policy). That place is a control dependency of what every shortcut view reports, together with the page's focus place (a press that lands in an editable control the page focused is not reported). An enabled shortcut view also prevents a press that matches it when the press is on a focused link or button, so the activation the press would have made does not follow: the place is also a control dependency of every element event of the page, of every `route:` and `external:` link, of the navigation requests the links of a document reader make, and of what every host view of the page reports. A program with no shortcut view has no such place (limit 36) |
| Focus and scrolling | The `focus` and `scroll_to` adapters reply by whether the element their target names, and for scrolling the registered scroller around it, is mounted, shown and enabled. One place for each actor receives, as control, what shows each element of the actor that carries a `ref`, each host view that carries one and each component instance that aliases one (the conditions, collections, keys and gating attributes around and on it), every part of each `ref` expression, and every part of each `ref:` alias of a component instance, which the runtime evaluates on every render and which decides the element a reference names. That place reaches every source port of the actor's capabilities bound to either adapter (limit 37) |
| Editors | A place holds what some `document_editor` views of one actor hold: what each was given, what is typed into one that is a named site, and the commands sent to one. It reaches the payload of every event of those views and the result of the `editor_command` and `editor_state` capabilities used on them. Views are told apart by the reference their `ref` names: one place per reference declaration of the actor (every key of a keyed declaration together), one for the views that carry no `ref`, and one that every view of the actor reports, for what the walk cannot place. A command or state request reaches the places its `target` can name, by every branch of a conditional, and the place every view reports when the target is anything else. If any editor view of an actor carries a `ref` that is not, as written, a reference the actor declares, or any component instance in the actor aliases a reference, the actor has that one place only (limit 29). When the views show images, every part of what a place holds also reaches `asset_request`: an editor requests the images of the document it holds, and a command can insert one. The runtime numbers each editor view of the page as it is mounted, with one counter for the page, and every event an editor reports and every `editor_state` and `editor_command` result carries that number. One place for the page receives, as control, what shows every editor view of every actor (the conditions, collections, keys and gating attributes around it) and every part of each actor's request to its `document_editor` capability; it is in the payload of every editor view's events and reaches the result of every `editor_state` and `editor_command` capability, in every actor (limits 10 and 29) |
| Document retention | The runtime keeps one store of documents for the page and counts, for each actor and for the page, the documents and document texts held, their bytes and the holders that keep them (state, resources, requests, runs, outputs, editors, drags); a holder that would pass a ceiling is refused (`DOCUMENT_LIMIT`), so an arriving document fails its call or its resource. Where some type of the program names a `document`, `document_value` or `doc_text`, one place for the page receives, as control, every part of each state field, action parameter, resource's data, request, arrival, editor place, drag interaction member and shared store field whose type can hold one (a record or union the walk cannot resolve is taken to hold one). It reaches every source port of every capability whose result or argument can hold one, and the status of every resource over such a capability, in every actor. It is also a control dependency of the state every control bound to a `doc_text` or `option<doc_text>` writes, and in the payload of the events around such a control (typed text is imported as a document text and can be refused), and in the payload of every `document_editor` view (an editor reports a refused snapshot as a `rejected` event with `reason: "limit"`). One place for the page suffices: its ceiling couples every actor, so a place for each actor would add no dependency (limit 39) |
| A named input site | Its bound state field; the payload of every handler on that element; the payload a named host view delivers |
| Event payload | The named sites in the element and in every element inside it (so a site also reaches the handlers of the elements that enclose it), the bound values and every dynamic attribute value of those elements, the text of an `<option>` that has no `value`, every part of each `ref:` alias given to a component instance inside the element, the conditions and collections that render them, and for a host view what the view was given |
| Component properties, slot arguments and component events | Followed through the instantiated view tree. Filled slot content is lowered with its slot arguments already substituted |
| The instance a component's handler runs in | A handler inside a component instance is given the path of that instance, which is made of the keys of the keyed rows around it. The walk binds it to every part of those keys |
| Drag interaction | The dropped action of a typed interaction is called with what the elements in its roles were given: the `drag:value` of the elements marked `drag:source` and of those marked `drag:target`, each kept with its fields, and with `insert` placement every part of the `drag:key` of either. The acceptance expression, every part of every other `drag:` attribute of an element in a role (the surface included), and what renders such an element are control dependencies of the action. The sources of one interaction in one actor share a place, and so do its targets (limit 12). Where the checker recorded a delivery and the view walk did not find both a source and a target, the action also receives `Unknown` as value and as control; no program was found that does this. The drag engine listens on each surface in the capture phase: a Space or Enter press on a source, and the click that follows a pointer drag, is taken whenever a drag can begin and stopped before it reaches the source or anything around it, and during a keyboard drag the arrow keys, Escape, Space and Enter of every element in the surface are taken. So every part of every `drag:` attribute of an element in a role, typed or `web-legacy` (there the `data-drag-` and `data-drop-` attributes and the `aria-label` that names a role), is treated as an event policy of that element, and those of every element in a role inside a surface as one of the surface: a control dependency of the element's binding, its handlers and everything inside it, of every handler of every element it is inside, of what shortcut views report and of the dialog and popup place |
| Host effects | A capability bound to a selectable adapter reaches that effect; a `history_watch` with a `fallback` reaches `route_publish` (a published route); a `session_end` or `preference_read` request reaches `preference_store` (a `preference_write` capability); `route:` and `external:` attribute values reach `route_publish` and `external_open`; a dynamic asset-typed attribute reaches `asset_request`; a document view that follows links reaches the actor's own navigation capabilities, and one that shows images reaches `asset_request`. A native link that invokes a capability is an ordinary request to that capability |

Rendering is not a sink (spec §1).

## 5. Stated limits

These are properties of this stage, each chosen to be conservative or
recorded as a limit. Where a limit can turn into a missed flow it says so.
This list is what the author of this stage knows; the lowering target in
section 3.2 is unproved, and a construct missing from section 4 may be
missing from the graph.

1. Request to arrival is per actor and per capability. A request by one
   actor is not connected to another actor's arrivals from the same
   capability, and no server-side or cross-request lineage is modelled
   (spec §4). Data that leaves through one capability and returns through
   another is two unrelated endpoints, except for the in-page couplings of
   section 4 that the graph follows: a shared store, a stored preference, a
   published route, the page's navigation guards, an actor's editors and
   the page's count of editor attachments, the page's dialogs, shortcut
   views and document retention ledger, an actor's cached resources,
   references and reference budget, labels, observation queue and
   undelivered outputs, and the page's program-directed focus and
   scrolling, pointer capture and preference deletion on retirement. That
   list is what this stage knows of; it is not established that the emitted
   runtime has no other state in the page that couples two capabilities.
   Two such states are known and not followed: shared host session state and
   external request queuing (limit 40), and the browser's transient user activation,
   which an activation service checks (`activation_required`) and which
   something else in the same gesture can use up (coverage review
   V2-N1(d), read and not probed). **This can read as a missed flow** for
   those, for any coupling in the page not listed here, and for any pair of
   capabilities that share state behind the page. For a preference, only a
   write this program makes in this page is connected: what a
   `preference_read` returns from an earlier write is the read capability's
   result and nothing else, and the author covers it with a rule from that
   result.
2. A fact about one component does not pass a `whole` step. The number of
   elements of a list, whether an option is present, which variant a value
   has, how many times a loop runs and whether an awaited call arrived are
   facts about the value as a whole. A node whose path selects a component
   of that value (an element of the list through `each`, one field of the
   record inside an option, one variant) does not reach them. A path that
   ends at the list itself, such as `tags`, does: for that list it is the
   whole value. **This can read as a missed flow:** a rule from
   `customer.tags[each]` does not fire when the program branches on
   `length(tags)` or loops over more tags than a declared limit. To cover
   those decisions the author selects the whole value: the path that ends
   at the list, the option or the result itself. One exception is
   followed: whether `find` over a list of options finds anything depends
   on the element it finds, because an absent element and no element are
   the same value at run time, so every part of each element is a control
   dependency of that result (section 4). No other construct was found
   where a whole-value fact depends on a component, and none was searched
   for beyond the transforms.
3. Places are flow-insensitive. An overwrite removes no origin (v1 §4), so a
   rule can be violated by a value the program has since replaced.
4. Paths longer than 12 segments are cut to that prefix, which only widens
   what a fact covers.
5. The handler of a `click`, `keydown`, `keyup`, `pointer*`, `focus` or
   `blur` event that ignores its payload carries nothing from the site or
   from what the element holds. A named site with no handler and no binding
   that reads it has no flow. The list of events taken to occur whatever the
   element holds rests on reading the emitted runtime; no browser was run.
   Some of those events are withheld by the program's own state rather than
   by what the element holds, and these are followed: the gating
   attributes and event policies of section 4, the drag engine (which takes
   key presses and clicks depending on the drag attributes), a shortcut
   view (which prevents a matching press), a label (which activates
   another control), focus the program moves (which decides where key
   presses go) and, since the second coverage review, the runtime's pointer
   capture after a delivered `pointerdown` (section 4). Until then this
   limit said that no other withholding was known, and pointer capture was
   one. **This can read as a missed flow** if a browser or the runtime
   withholds one of those events for any other reason that depends on a
   program value; a pointer drag's capture of the pointer on its source is
   one such reason that is not followed (limit 24).
6. A site inside slot content the component never renders is not found by
   the walk. Its rules are `FLOW_CONTRACT_UNSUPPORTED`, not passed. A site in
   a component no actor instantiates has no occurrence: `used: false`, and
   its rules pass with no reachable flow, as v1 §8 states. An instance of a
   generic component is attributed to its declaration by source position, so
   this holds per generic component. If an instance cannot be attributed,
   every generic component counts as instantiated, which can only turn a
   pass into `unsupported`.
7. A value the walk cannot follow is written to `Lost`, and a value it
   cannot explain is read from `Unknown`. A rule whose source reaches `Lost`,
   or whose sink is reached from `Unknown`, is `FLOW_CONTRACT_UNSUPPORTED`,
   unless a flow of its source is found at its sink, which is a violation.
   `Unknown` is read for a local or event value the walk holds no binding
   for, when a recorded dependency names an unbound local or no recorded
   dependency explains the value, and by a dropped action whose roles the
   view walk did not find (section 4). No source program was found that reaches
   either branch (section 9.3). They are exercised only by the unit tests of
   `decide` in `src/flow_contract/analysis.rs`, on graphs built by hand.
   That is test evidence about the decision given such a graph. It is not
   evidence that the lowering writes `Lost` or reads `Unknown` wherever it
   ought to: a construct the walk mishandles without reaching either branch
   is a missed dependency, of the kind section 8 lists.
8. The contract entry point assumes bundled assets are delivered as files,
   so `asset_request` is present for a dynamic asset-typed attribute and
   for a document view that shows images. Inline delivery is not
   selectable through this entry point. Fonts are a use of an asset value
   that is not followed. `compile` and `compile-web-static` preload every font
   asset whatever is shown, so no program value decides a font request there. The
   provider-neutral targets do not: `embed`, `shared_document` and
   `embed_static` all emit through `web::embed`, which leaves fonts to
   the browser's lazy CSS loading, and the browser requests a font only
   when text in that family is laid out, so the conditions, collections and
   classes that render such text decide the font request. None of those
   targets is contract-checked (section 1; coverage review R2-S4 found that
   this limit named `embed` alone). **This would read as a missed flow** if it were: a rule
   from such a condition to `asset_request` would pass and report that the
   effect has no occurrence. Wiring a contract to that target needs either
   an unconditional preload there too or a followed dependency from what
   renders text in a declared font family to `asset_request` (coverage
   review S2, section 9.6). No other use of an asset value was checked
   for an effect.
9. Witness spans are source positions of the edges on one path. An edge
   the lowering generated (a native link's request, a host effect, a relay,
   the freshness guard, an action's status) has no source position and is
   not listed, and consecutive edges at one position are listed once, so
   "step N of M" counts listed positions and not graph edges. At most 32
   are listed from each end; the message says how many are omitted.
10. The `document_parse`, `document_export` and `canvas_points` adapters are
    treated as ordinary capabilities: request to arrivals, with no narrower
    summary. The editor summary of section 4 is the union spec §3 allows a
    trusted editor summary to return: what a view reports may hold anything
    that view was given, had typed into it or was sent as a command, and
    the number the page gave it when it was mounted, which depends on what
    mounted every editor view of the page before it. What a
    command does to a document is not modelled, so an edit never removes an
    origin, and every field of what a view reports carries all of it. This
    only adds dependencies. Limit 29 lists where telling editors apart is
    coarse.
11. Excluded by v1 §4 and not modelled: browser geometry and the focus the
    browser moves on its own or the user moves (spec §4 says "implicit"
    browser focus), native copy, manual printing, timing, a person
    retyping what they see, what the embedding host reads from the mounted
    document, and anything a provider does with a request after it leaves
    the page. Focus the program directs (an element that takes focus when
    it is mounted, a focus fallback, a `focus` call, validation focus) is
    not implicit and is followed into `focuswithin` handlers, key presses,
    typed text and shortcut reports (section 4, limit 44), and scrolling the
    program directs into `visibility` views (limit 46).
    Which element can take focus (`tabindex`, `disabled`) and where the user
    then puts it is browser focus and is not followed further. Not
    followed either: the restoration of a scroll position that a
    `scroll-key` element records in a page-wide map of 64 entries when it is
    mounted again; what mounts it decides where its content is, and so what
    a `visibility` view reports. **This can read as a missed flow.** It
    does not decide an image request, which is taken to happen whenever the
    image is shown (section 9.7, limit 46).
    **CSS motion clarification (option A, 2026-11-22):** static opacity and
    transforms, transitions and keyframe motion share this geometry/occlusion
    exclusion. No whole-page dependency is introduced merely by declaring or
    using an opacity/transform animation. This includes unused keyframes and
    animations selected by hover/focus or dynamic classes. Content-driven size,
    overlap, clipping and stacking can change hit testing and which interaction
    occurs; those indirect paths are not modeled. A passed rule therefore makes
    no claim about them. Existing explicit control paths (template membership,
    visibility/disabled gates, programmatic focus) and the shared layout
    dependency from typed style parameters are retained, not removed by this
    exclusion. See the separate geometry-model task.
12. A drag is not an input site (v1 §3), and what the user does in a drag
    is not a value of the program: which source is dragged, which target it
    is dropped on, where the pointer is and which target the keyboard
    reaches. The graph follows what the program gives the elements in a
    role (section 4). All sources of one interaction in one actor share a
    place and all its targets share another, so a value given to one source
    is taken to be what a drop of any source carries. This only adds
    dependencies.
13. An `invoke` that is not awaited decides nothing after it. The action
    continues without waiting, so the call's arrivals are not a control
    dependency of later statements in that action. They reach the program
    only through what reads the call: an activation handler, a resource or
    a declared invalidation.
14. An action `for` whose body awaits is lowered twice at each nesting
    level, so the work doubles per level of nested awaiting loops while the
    edges it adds are mostly duplicates the graph does not keep. The walk
    budget of section 6 bounds it: the walk stops when it is exceeded and
    the contract is `INCOMPLETE`.
15. Withdrawn at IFC-FLOW3. This limit said that slot arguments are not
    bound when an event payload is built from the controls inside an
    element, and that a value read through one falls to `Unknown`. Tracing
    the lowering showed that filled slot content reaches the walk with its
    slot arguments already substituted, so a control that shows a slot
    argument is read with that argument's value. No program was found that
    behaves as the limit described.
16. A gating attribute is a control dependency of the whole element subtree,
    including handlers the attribute does not in fact disable in a browser
    (`hidden` on a container, `open` on a dialog). This only adds
    dependencies.
17. How long a run waits is not followed. While a run of an action waits, a
    later dispatch of the same action is dropped, queued or counted against
    a limit, so the moment the awaited call settles decides whether a later
    run's statements execute, statements before the await included. The
    graph records what led the run to its await (section 4) and not the
    arrivals of the call it is waiting for. **This can read as a missed
    flow:** in an action that awaits once, a rule from the awaited call's
    result to a call the action makes before the await passes. A test pins
    that result. The second review reported this shape as a missed
    dependency; this stage reads it as the timing that v1 §4 excludes. The
    alternative is to make every awaited call's arrivals a control
    dependency of the whole action. Every arrival depends on its request, so
    that would make each argument field of an awaited call a control
    dependency of the same call and of every other call in the action, and
    a rule on one argument field would no longer be field precise there.
    The owner has not chosen between the two. No contract wording covers
    the case at this stage.
18. In an action with two or more awaits the control context at a later
    await holds the arrivals of the earlier ones and the freshness of the
    captured fields. By the row "What leads a run to an `await`" those
    become control dependencies of every statement of the action, including
    statements before the first await. This only adds dependencies, and it
    can report as `violated` (control) a rule the author expects to pass.
    The `latest` concurrency setting starts the later run regardless and is
    treated like the others, which also only adds.
19. The freshness guard is keyed by field name. The dependency keys the
    checker records do not name a component scope, so every scope's state
    field of that name in the actor is taken, and writes through a path are
    collected per field name. This only adds dependencies.
20. Every event outside the list of limit 5, and every host-view event, is
    taken to occur depending on its whole payload, whether or not the
    element can withhold it and whether or not any control inside declares
    a constraint. This only adds dependencies, and it can report as
    `violated` (control) a rule the author expects to pass.
21. The preference relay compares binding configuration only. The runtime
    storage key also holds the output type, which is not compared. If any
    preference binding has a configuration that cannot be read, every
    preference of the program shares one place. The size bound makes every
    field of a written value a control dependency of the whole read result,
    whatever the bound and the size of the field. A history watch receives
    every published route, from any actor and from every native `route:`
    link. All of these only add dependencies.
22. Every request to an editor whose actor's views show images reaches
    `asset_request`, from each place the request can reach (limit 29); the
    lowering does not tell a command that inserts an image from any other.
    This only adds dependencies.
23. What a handler held at the event is kept per action, not per handler,
    and it is applied to every awaiting action. The runtime drops that
    comparison for an action declared with the `actor` lifetime. This only
    adds dependencies.
24. An event policy reaches every handler of every element around it,
    whatever the event names, and a policy inside an element is evaluated
    against that outer element's payload. This only adds dependencies. A
    policy's effect on an element that neither contains its element nor is
    inside it is followed in three cases: a policy decides what every
    shortcut view of the page reports, wherever its element is (limit 36,
    since the second review of IFC-FLOW3); it decides whether an open popup
    closes when the page is pressed outside it (the dialog and popup place,
    since the coverage reviews of 2026-11-14); and a policy on or around a
    `<label>` decides which control a click on the label activates, through
    the actor's label place (limit 43), because what shows the label holds
    the policies around it. Not followed: a prevented press that would have
    moved focus, which is browser focus and excluded by v1 §4, and any other
    effect of a policy away from its element. Drag attributes act as a policy
    (section 4), and one of their effects away from the element is not
    followed either: a pointer drag captures the pointer on its source, so
    the pointer events of the press go to the source and not to the element
    under the pointer (coverage review V2-N1(e)). **This can read as a
    missed flow.**
25. The runtime types every value an action stores, passes or sends. A text
    over 4096 UTF-8 bytes or a number that is not finite is rejected
    (`VALUE_REJECTED`); the run ends at that statement and its outputs are
    dropped. Handler arguments are typed before the body starts. The graph
    records no dependency for any of this. So the value a `set` stores, a
    handler argument or a request decides whether the rest of the action
    runs without being a control dependency of it. **This can read as a
    missed flow**, and not only as a matter of size: `set
    ticks=1/(if note=="x" then 0 else 1)` divides by zero exactly when the
    condition holds, so any condition can decide the calls that follow, and
    a rule from `note` to a call made later in that action passes. The third
    review reported this as P1 with the reservation that the owner may place
    the typed-value bounds outside the modelled program. The owner decided
    on 2026-11-11 to leave it as a limit ("Leave it as a limit"), so the
    graph does not follow it. Following it would make
    every value an action stores or sends a control dependency of what
    comes after, so a rule from one field of a request would be violated
    through any other field of the same request; limit 21 already makes
    that trade for a preference write. The runtime rejections the graph
    does not follow, by class, as far as the coverage reviews of 2026-11-14
    and this stage read the runtime:
    - typed values: a text over 4096 UTF-8 bytes, a number that is not
      finite, a list of more than 1000 elements, a value deeper than 32 or
      of more than 20,000 nodes, more than 2,000,000 bytes of text in one
      value, and a custom scalar whose text does not parse, for any value
      an action stores, passes or sends, and the same checks on a handler's
      arguments and an output's payload;
    - builtins, which in an action end the run, in a resource argument
      reject the request and in the view are a render fault (limit 26):
      `split` into more than 1000 parts or named-text fragments that violate their scalar refinements, the bounds of `substring` and
      `chunk`, the work budget of 20,000 steps of a projection or a
      comparison, `take_while` and `drop_while` over more than 1000 items,
      `flatten` of more than 1000 items; `fold` and `join` of more than 1000
      items; fold accumulator value limits at each step and its 100,000 nested
      body-evaluation budget; join's result text limits (including explicit named outputs); item_at/drop index/count/result bounds; map_indexed/zip_with input/output bounds and unequal paired lengths; document_outline heading counts/label limits; numeric style-parameter range admission; and `format_number` option/input validation (which shares the existing UIX-13 formatting refusal surface). By contrast, fallible Tier 1–3 type conversions—including both `Date::from_instant` (`option<Date>`) and `Instant::from_date` (`option<Instant>`)—return `option<T>` rather than throwing, so malformed, out-of-window, calendar-overflow, or DST-gap inputs stay inside the modelled flow graph. Unmodelled runtime refusals remain
      outside the graph under limits 25/26 (owner decision retained);
    - transport refusals of a call a statement makes (`await`, `await
      settled`): the wire transport refuses a path parameter whose text is
      empty, `.` or `..`, an empty `nonempty` body patch, an address over
      8192 bytes, and an address and body over the binding's
      `request_bytes`, and provider transports the empty patch and the
      size, all before the request is sent (coverage review N1). So what
      one field of the argument holds decides whether the call is made with
      its other fields, and a rule on another field of the same argument
      passes. **This can read as a missed flow.** For a resource the same
      refusal is followed, because every part of a resource's argument is a
      control dependency of its whole request (limit 38); for a statement
      call it is the trade the owner declined for typed values on
      2026-11-11, and following it as for resources is an owner point
      (section 9.6);
    - the reference budget (`REFERENCE_LIMIT`, limit 48) when an action
      reads a reference that is neither keyed nor owned by a component
      instance, which the runtime creates on its first read; and a reference
      read inside a derived value, which the walk does not place in the
      action that reads the value;
    - outcome re-typing at the boundary: an arrival the transport typed is
      typed again as `outcome<T>` with one more node and one more level, so
      a result of exactly 20,000 nodes or at depth 32 passes the transport
      and becomes `Failed` or `Unknown`, which the lengths of its list
      fields decide (coverage review SRC-7, read and not built); more
      generally an arrival that its own size or shape gets refused after
      transport typing (a document response over its byte budget, its
      non-document part over 2,000,000 bytes) has that decided by its own
      fields, and the arm of a settled call receives its arrivals only as a
      whole;
    - a state write, a run's arguments or an output that the document
      retention ledger refuses (`DOCUMENT_LIMIT`) ends the run; the ledger
      is followed into arrivals and resources (limit 39) and not into the
      run that the write ends.
    The rejections the graph does follow are the preference size bound, a
    loop's declared limit, the freshness guard and, since the first review
    of IFC-FLOW3, the refusal of a cursor page or a cached result (limit
    34), a keyed command that names no member and, since the second, a
    cursor request whose cursor field is not null; since the coverage
    reviews of 2026-11-14, a stream over its byte or item budget (limit 34),
    an `emit` over the output limit (limit 45) and a document arrival the
    retention ledger refuses (limit 39); since the second coverage review, a
    keyed or component-owned reference read past the reference budget
    (limit 48), the stop of a run whose captured field a `ready` handler
    wrote during a resource command (section 4), and typed text the ledger
    refuses for a control bound to a document text (limit 39). Neither list
    is known to be complete: a rejection named in neither is not
    established to be followed. A run that a rejected value ends also leaves its action with
    an error, and that is not followed either.
26. An output is also dropped when the actor's last render failed, and
    after a render fault the runtime can withhold handlers. A render can
    fail on data. The graph does not follow what decides a render fault.
    This rests on reading `src/runtime/outputs.rs` and
    `src/backends/web/recovery.rs`; it was not probed, and which handlers
    are withheld was not traced. **This can read as a missed flow.**
27. Every statement after an action `for` depends on the collection as a
    whole, whether or not the collection can exceed the declared limit, and
    the handler an output is bound to depends on everything the action ends
    with, whether or not those statements can stop the run. On the path to
    an event policy, a gating attribute is taken with every part of its
    value and an `{#each}` with its collection as a whole, whichever rows
    hold the element. All of these only add dependencies.
28. A preference write that browser storage itself refuses
    (`PREFERENCE_UNAVAILABLE`) leaves the earlier value. What other bindings
    stored can decide that; only the binding's own size bound is followed.
    **This can read as a missed flow.**
29. Editors of one actor are told apart only by the reference declaration a
    view's `ref` names (section 4). An `editor_command` or `editor_state`
    capability has one request and one set of arrivals per actor, so a
    capability used on two editors carries a command for one into what is
    returned for the other. Every key of a keyed reference declaration is
    one place, and so are all the views that carry no `ref`. One editor
    view whose `ref` is anything but a reference the actor declares, or one
    component instance that aliases a reference, puts every editor of the
    actor in one place. All of these only add dependencies. Telling editors
    apart does not separate the page's count of attachments: what decides
    the mount of any editor view of the page is in what every editor view
    reports and in every editor reply, whichever editor, actor or reference
    (section 4). So a rule between two editors that are told apart is
    violated by control wherever what one editor reports decides whether
    the other is mounted, as in
    `a_command_reaches_the_editor_it_names_and_no_other`. By the runtime
    read, the count moves only when an editor view is mounted; a changed
    argument updates the view in place. The request to a `document_editor`
    capability reaches the count all the same, because an argument the
    adapter refuses is a render fault after which the person can reload the
    actor and mount its editors again (limit 26). That part only adds
    dependencies and is an owner point (section 9.6).
30. The payload of an event holds, as a value, every dynamic attribute of
    the controls inside the element (section 4), whichever of them a
    browser reports. A control enabled by one value and reporting another
    therefore carries the first into a handler that passes the payload on,
    as a value dependency. In a report-editor application a toolbar
    `<select disabled={formatting.in_table}>` is how the loaded document is
    reported as a value dependency of the command the toolbar emits; the
    document's text is not in that command. This only adds dependencies,
    and it can report as `value` a dependency that is control.
31. What a view capability reports is not a selectable source (v1 §2: a
    view has no result port), and an editor view without a name is not an
    input site (v1 §3). What a person types into such an editor is covered
    by no rule; a rule from the document the editor was given does not
    name it. The author names the view to select it.
32. Navigation guards are followed as one set for the page (section 4),
    whether or not a guard is shown when a navigation is asked for and
    whichever guard is asked first. `route_publish` receives what the
    guards are given wherever a guard exists, whether or not the program
    publishes a route, because a guard is also asked about a history
    arrival. All of this only adds dependencies. Two things are not
    followed. A guard given `dirty` makes the browser show its own prompt
    when the page is closed or reloaded; that prompt is no selectable
    effect and the `navigation_guard` adapter stays outside the contract
    (`flow_contract::host_adapter_effect`), so no rule names it. And in a
    program without a guard, a history navigation asked for while another
    is being decided fails `NAVIGATION_BUSY`; without a guard that lasts
    only while the runtime's own check is pending, and it is read here as
    the timing v1 §4 excludes. **The second can read as a missed flow.**
    With a guard the wait is for an answer the program gives, and the
    dependency is followed. IFC-FLOW2 followed nothing of a guard
    (section 9.1).
33. Dialogs and popups are one place for the page (section 4). What shows
    any dialog, any popup or any anchor of a popup is a control dependency
    of every bound control, event, drag role and native link, of what every
    host view and host adapter reports and of every reader link, in every
    actor: whether or not the element is outside that dialog, whichever
    dialog is topmost, and whether or not the `open` or `popover`
    expression can ever hold. An anchor is matched by its `id` alone, in
    any component instance of the actor. Every source port of every
    capability bound to a host adapter receives the place, the adapters
    that never ask about a dialog included. All of this only adds
    dependencies, and in a program with one dialog it adds many: what
    opens the dialog decides every sink a handler reaches. **A rule can be
    `violated` by control where its author expects a pass.** Focus moved
    when a dialog opens or closes is the browser focus limit 11 excludes.
    The runtime behind this row was read, not run.
34. For a resource with a `cursor` or a `cache`, and for every stream,
    every part of every result or item is a control dependency of the
    resource's status and data (section 4), because the runtime refuses a
    page or a result by what it holds and by how large it is, and fails a
    stream once the bytes or the number of the items it delivered pass its
    budget (2,000,000 bytes and 1000 items for a wire stream, the declared
    limits for a provider stream). So a field the program never reads
    decides everything that reads the resource; for a stream, whatever the
    size of its items and whether or not the budget can be reached. In the CRM example the
    body of a listed note, which no module carries anywhere, is a control
    dependency of seven of the ten sinks asked (section 9.2). **A rule can
    be `violated` by control where its author expects a pass**; which
    fields each refusal reads was not narrowed. The cached resources of one
    actor are one place, so each decides the others whether or not the
    shared ceiling can be reached, and whichever was requested first. When
    a cached result goes stale (`stale_ms`) and is requested again is not
    followed; it is read here as the timing v1 §4 excludes.
35. `append` is given the `next` field of every result the operation
    returned to the actor, not only of the last page and, for a family,
    not only of the member its key names (limit 1). A keyed command's
    failure is followed into the statements after it in the same action
    and into that action's status. The other `READ_DENIED` failures of a
    resource command (a resource the actor does not hold, `append` without
    a cursor, a key on a resource that is not a family) are taken to be
    refused by the checker before a program is emitted; that was not
    verified, and none is followed. The refusal of a first request whose
    cursor field is not null (section 4) was followed per field for a
    single resource and with every part of the argument for a family. Since
    the coverage reviews of 2026-11-14 every part of any resource's argument
    is a control dependency of its whole request (limit 38), which covers
    both: a rule from any value the argument is built from to any field of
    that request is `violated` by control.
36. Shortcut views are one place for the page (section 4). What any
    shortcut view is given, what any event policy reads and what shows the
    element that declares a policy are control dependencies of what every
    shortcut view reports: whether or not two views share a key, whichever
    is asked first, whatever event the policy is for, wherever its element
    is and whichever actor shows either. Since the coverage reviews of
    2026-11-14 the same place is also a control dependency of every element
    event of the page, of every `route:` and `external:` link, of the
    navigation requests the links of a document reader make and, since the
    second review, of what every host view reports, because an enabled
    shortcut prevents a matching press on a focused link or button and so
    the activation it would have made, and a reader or editor renders links
    and buttons. That is coarse: it holds for every handler and every host
    view, whatever its event, whether or not the element can take focus or
    the key can activate it, and whether or not a shortcut's keys can match
    such a press; and that a browser does not activate a link or button on
    a prevented modified press (Ctrl+Enter, Shift+Space) was read in the
    standards and not run. This only adds dependencies. **A rule can be
    `violated` by control where its author expects a pass.**
    A shortcut view does not report a press that lands in an `<input>`,
    `<textarea>`, `<select>` or editable element, or one a focused canvas
    view takes first. Where the program put focus there, that is followed
    through the page's focus place, which every shortcut report depends on
    (limit 44). Where the person put focus there it is the person's act,
    read here with the events of limit 5. Not followed: a shortcut view may
    also be given a key the browser uses for a command (reload, back,
    print, save: `F5`, `Ctrl+R`, `Alt+ArrowLeft`, `Ctrl+P`, `Ctrl+S`), and an
    enabled one then prevents the person's press of it where the browser
    lets a page cancel the command, so a program value decides whether the
    page reloads, goes back, prints or is saved (coverage review R2-S7, read
    and not run). **This can read as a missed flow.** A press an open popup
    takes is followed through the place of limit 33. The runtime behind
    this limit was read, not run.
37. References are one place for each actor (section 4). What mounts,
    shows or gates any element of the actor that carries a `ref`, and
    every part of each `ref` expression, is a control dependency of how
    every `focus` and `scroll_to` call of that actor ends, whichever
    element the call names. This only adds dependencies. **A rule can be
    `violated` by control where its author expects a pass.** Not followed:
    both adapters read the computed presentation of the element and of
    what is around it (whether it is displayed and visible, and for
    scrolling its transforms, writing mode and position), which a dynamic
    `class` can decide, and section 4 gives a dynamic `class` no
    dependency (the drag engine likewise refuses to begin a drag from a
    source that has no layout box, and a browser moves focus away from a
    focused element that a class hides, after which a commit reports a
    `focuswithin` exit; a class can decide both, coverage review V2-N1(b),
    the browser step not run); `focus` replies `focused` only if the browser then reports
    the element as the active one; and both refuse after a rejected render
    (limit 26). **These can read as a missed flow.** Browser focus and
    geometry are excluded by v1 §4 (limit 11); a dynamic `class` is not
    named there. Whether the editor an `editor_command` names is mounted
    is not followed through this place. The editor place of section 4
    receives the control context of each editor view; whether that covers
    the case was read in `lower.rs` and has no test. The runtime behind
    this limit was read, not run.
38. A resource is requested again whenever its argument changes (section
    4), so every part of a resource's argument is a control dependency of
    every part of its request. This is not field precise between the
    fields of one resource argument: a rule from a value that reaches one
    field to `capability_argument` on another field of the same resource is
    `violated` by control, as limits 21 and 35 already have it for a
    preference write and a family. It holds whether or not the value can
    change while the resource is held. A call made by a statement (`invoke`,
    `await`, an activation) is sent once per statement, and its argument
    fields stay field precise, at a cost: the wire transport
    refuse to send such a call because of what one field holds (an empty
    path text, an address over 8192 bytes, limit 25), so one field decides
    whether the others are sent, and that is not followed (coverage review
    N1, which found that this limit said "stay field precise" without the
    cost). This only adds dependencies. **A rule can be `violated` by
    control where its author expects a pass.** The trade of field precision
    for this dependency was taken by the plan for the coverage reviews and
    is an owner point (section 9.6).
39. The document retention ledger is one place for the page (section 4).
    Every part of each value whose type can hold a document is a control
    dependency of every source port of every capability whose result or
    argument can hold one, and of the status of every resource over one,
    in every actor: whether or not the ceilings (64 MiB, 256 documents and
    65,536 holders for an actor, 128 MiB for the page) can be reached,
    which value is retained where, and whether the part is a document at
    all. The ledger counts documents, document texts, their bytes and their
    holders; a field of another type in the same value does not change it,
    and is taken to all the same. A record or union the walk cannot
    resolve is taken to hold a document. This only adds dependencies. **A
    rule can be `violated` by control where its author expects a pass.** In
    the report editor the loaded record's `source`, a document text, is now
    a control dependency of seven of the twelve sinks asked (section 9.2).
    Since the second coverage review the ledger is also a control
    dependency of the state a control bound to a `doc_text` or
    `option<doc_text>` writes, because typed text is imported as a document
    text and a refusal leaves the control invalid and its state unchanged
    (SRC2-1), and it is in the payload of every `document_editor` view,
    because an editor reports a refused snapshot to the program as a
    `rejected` event with `reason: "limit"` (SRC2-2). Until then this limit
    said such a refusal fails inside the adapter, which was wrong. Not
    followed: the run that a state write, a run's arguments or an output
    the ledger refuses ends (limit 25), and the refusal of a drag, which
    fails inside the drag engine (read, not traced). Narrowing the ledger
    to the document-typed parts of each value is an owner point (section
    9.6).
40. Shared host session state and external request queuing are not followed
    (coverage reviews A-F4 and S7). When capabilities share a host session or
    bounded request queue, an authentication error or session retirement on one
    capability can affect whether other capabilities in the same page proceed,
    retry, fail, or clear stored preferences. Only explicit `session_end` and
    `preference_read` requests are currently linked to `preference_store`
    cleanup (section 4); other session-driven retirements and shared-queue
    couplings have no graph place. **This can read as a missed flow.** Modeling
    a shared page-session place that feeds authenticated arrivals, later sinks,
    and `preference_store` remains deferred.
41. Trusted assumption: what a request carries in its `Referer` header. The
    page location holds what reached `route_publish`, and under a browser's
    default referrer policy a same-origin request carries the full
    location. The standalone page carries `<meta name="referrer"
    content="no-referrer">` and every `fetch` of the emitted runtime sets
    `referrerPolicy:'no-referrer'` (a change of 2026-11-14 made outside
    this analysis), so no provider request carries the location there. In
    a mounted target the browser makes the element requests (images,
    fonts) for elements in the embedding host's document, and whether they
    carry the location depends on the `Referrer-Policy` header the host
    serves, and so does whether the navigations a mounted target makes
    carry it: `external_open`'s `location.assign`, and a modified or middle
    click that opens a native or document link. The repository's dev
    server sends `no-referrer`; nothing in
    this analysis or the compiler checks that a host does (coverage reviews
    S3 and R2-S5). Fragment routes stay in the fragment
    of the address, which a `Referer` never carries, so there a published
    route does not leave this way whatever the host serves; the assumption
    matters for provider-neutral mounts that use the real history and for
    hosts that put routes into the path. `tests/compiler.rs`
    (`standalone_and_static_pages_send_no_referrer`) asserts the standalone
    and static pages' referrer policy and every `fetch` option of their
    runtime; nothing tests the mounted targets.
42. Not followed, and outside what the analysis covers (coverage reviews
    S6 and S8). `session_end` retires every actor of the page and
    `external_open` unloads it, so what decides those calls decides whether
    any later sink of any actor happens; in synthetic mode `session_end`
    leaves a flag in session storage that a later page's `session_info`
    reads. Every case found also needs a later act of the person or the
    passage of time, and is read here as the timing v1 §4 excludes. One
    effect of retirement is not timing and is followed: retirement deletes
    every preference key the page wrote or read, which is what a later page
    reads back, so every `session_end` and `preference_read` request reaches
    `preference_store` (section 4, coverage review R2-S1; until then this
    limit read that effect as timing too). The browser also offers the page
    to services it owns, among them a password manager and autofill for
    password fields and static `autocomplete`, an enhanced spelling service
    that may be sent a field's text where `spellcheck` is on (a dynamic
    `spellcheck` lets a program value decide that), page translation, which
    sends page text where the person or a setting asks, and the HTTP cache,
    which keeps wire `GET` addresses that carry arguments. That list is not
    complete (coverage review R2-S7). Those depend on browser and user
    settings and have no selectable effect. **These can read as a missed
    flow.**
43. Labels are one place for each actor (section 4). What shows any
    `<label>` of the actor or any element inside one, every part of each
    dynamic `for`, what a host view inside a label is given, every `ref:`
    alias of a component instance and, where a label carries a `for`, the
    actor's references place, are control dependencies of every bound
    control, every element event and what every host view of the actor
    reports: whichever control a label can activate, whether or not the
    control is labelable, whatever event the handler is for, and for a
    label with a fixed `for` as well. A `for` that names an element that is
    not mounted is removed by the runtime and the label activates its first
    labelable descendant (coverage review V2-F1); a host view inside a label
    can render that descendant, as a reader's reference button does
    (V2-F3). What a
    label without `for` activates (its first labelable descendant) was read
    in the HTML standard and not run. This only adds dependencies. **A rule
    can be `violated` by control where its author expects a pass.** The CRM
    and the report editor hold labels; no verdict their tests assert
    changed with this place (section 9.6).
44. Program-directed focus is one place for the page (section 4). What
    shows any element that takes focus when it is mounted or names a focus
    fallback, every request to a `focus` capability, and the payload of
    every form that can move focus (with what shows it) are a control
    dependency of every `focuswithin`, `keydown`, `keyup`, `textkeydown`,
    `input` and `change` handler, every bound control and every shortcut
    report of the page: whether or not the focus it moves was inside or
    near that element, whichever actor shows either, whether the actor's
    focus is managed or not, and whatever the form's controls can be invalid
    for. It follows program-directed focus into later presses and typed
    text of the person, which reach the element the page focused; that is
    coarse, because which control the person types into next is also the
    person's act. In `web-legacy` a form is taken to move focus only when a
    control in it has an input type that checks its text, because there the
    browser validates and the profile admits no constraint attribute.
    Validation focus was not followed until the second coverage review, and
    this limit gave a wrong reason (that it suppresses author handlers): it
    moves focus without telling the `focuswithin` element it leaves, which
    later reports differently (V2-F6). Not followed: focus the drag engine
    returns to a source after a keyboard drop. Spec §4 excludes "implicit"
    browser focus; this focus is directed by the program, and following it
    is an owner point (section 9.6). The runtime behind this limit was read,
    not run. This only adds dependencies. **A rule can be `violated` by
    control where its author expects a pass.**
45. Two ceilings of an actor are one place each (section 4). Every
    `on:observe` handler of an actor depends on every argument of every
    observer of the actor and on what shows each observing element, whether
    or not the queue's ceilings (65,536 entries, 134,217,728 UTF-16 units,
    65,536 deliveries in one drain) can be reached. Every `emit` is a
    statement that can stop the run, whether or not the run can reach 64
    outputs or the actor 256 undelivered ones, so the control context at it
    decides every statement after it; and what decides every `emit` of the
    actor, in its own actions and in those of the component instances it
    shows, decides what follows every other. This only adds dependencies.
    **A rule can be `violated` by control where its author expects a
    pass.**
46. Program-directed scrolling is one place for the page (section 4). Every
    part of every `scroll_to` and `focus` request, what shows each element
    with `focus-on-mount` or `autofocus` and the payload of each form that
    can move focus reach what every `visibility` view reports: whether or
    not the scroll reaches the view, whether a `focus` call asks not to
    scroll, and whether a mounted element takes focus with scrolling (the
    runtime mostly focuses without). This only adds dependencies. **A rule
    can be `violated` by control where its author expects a pass.** What a
    `visibility` view sees was read in the standards and the runtime and
    not run. Spec §4 excludes "implicit" geometry; this scrolling is
    directed by the program, and following it into `visibility` reports is
    an owner point, as for focus (section 9.6). `scroll-key` restoration is
    not followed (limit 11).
    An image request is not decided by scrolling. By the owner's decision of
    2026-11-15 (section 9.7) the effect is that the actor can request the
    asset at all, and an image with `loading="lazy"` is taken to be
    requested whenever it is shown, as one that loads at once is: what
    chooses the asset and what shows its element reach `asset_request`, and
    where the program or the person scrolls does not. In the browser a lazy
    image is requested only when it comes near the viewport, so scrolling,
    `scroll-key` restoration and a class that hides the image decide whether
    and when the request is made. **A `passed` rule to `asset_request` does
    not say that the asset server cannot learn where the page was
    scrolled.**
47. Pointer capture is one place for the page (section 4). What decides the
    delivery of any `on:pointerdown` handler is a control dependency of
    every `pointerup`, `pointermove`, `pointercancel`, `pointerenter` and
    `pointerleave` handler of the page, whichever element a press captures
    and whether or not the two elements are near each other. This only adds
    dependencies. **A rule can be `violated` by control where its author
    expects a pass.** That a captured pointer's later events go to the
    capturing element was read in the standards and not run.
48. The reference budget is one place for each actor (section 4). What
    mounts and names every referenced element of the actor, and every part
    of the keys and owners of the keyed and component-owned references it
    reads, are a control dependency of the statements after every action
    statement that reads such a reference, and of that action's status,
    whether or not 50,000 entries or 2 MiB of keys can be reached. A read of
    a reference that is neither keyed nor owned is not followed (limit 25).
    This only adds dependencies. **A rule can be `violated` by control where
    its author expects a pass.**

## 6. Results

| Outcome | Report |
| --- | --- |
| No contract, or no prohibition edges and no effective restrictions | `not_requested` |
| Every rule passed | `checked`, with each node's `used` flag |
| Any rule `violated`, `unsupported` or `unresolved` | The compilation fails. The failure carries the first diagnostic and a report with every rule's status and every contract diagnostic; the report has no contract status |
| Graph, walk or propagation budget exceeded, a slice does not check, the solution does not certify, a sink lies outside the slice its source was followed in, a witness does not replay, the lowering delivered without a grant, a rule's endpoints resolved against its direction, a rule names a node the contract does not hold, or an edge, seed or sink names a node outside the graph | `FLOW_CONTRACT_INCOMPLETE`; no report. All but the budgets and the grant are defensive: a parsed contract and this lowering are not expected to produce them |

One propagation is run per distinct resolved source with its own budget,
inside the slice of the sinks its rules name, and a rule reads only the
facts of its own source at its own sink. Another rule from the same source
can widen that slice. It does not change the facts at a node that was
already inside: every node on a path to such a node reaches the same sink.
So in a report a rule's outcome does not depend on any other rule
(`a_rule_is_decided_alike_alone_and_among_others`,
`a_rule_of_a_broad_contract_has_the_verdict_it_has_alone`). That holds only when a
report is produced: exhaustion for the graph, for the walk, for one
source's solution or for the `Unknown` solution is `INCOMPLETE` for the
whole contract, so adding a rule can replace every reported result with
`INCOMPLETE`. A violated rule
reports `value` when a value fact reaches the sink and `control` otherwise.

Diagnostics are ordered by rule ID, then node ID, then code. An unresolved
node is reported once, with its frozen reason and the rules that use it; the
name that failed to resolve is not repeated. A violation names the rule, the
two node IDs and the two endpoints as the contract wrote them, all of which
resolved against source declarations. No diagnostic carries a literal,
expression text or a graph node number.

The default bounds are 400,000 graph edges, 3,200,000 visited expressions,
statements and view nodes in the walk that builds the graph (eight per
graph edge), and 20,000,000 edge applications per propagation. They are
operational bounds: exceeding one is exhaustion and never a pass. The
passes that follow the walk and build the edges of section 4 that come last
(relays, freshness, host effects) are charged to the walk budget, one unit
for each place, request or port they examine, and each returns as soon as
either budget is exhausted. No rule is decided on a graph whose lowering
stopped.

### 6.0 `schema_version: 2` `allow_only` lowering, monotonicity, occurrence separation, and budgets

When at least one effective `allow_only` restriction is present (zero overhead
otherwise):

- **Monotonicity:** Entries within one allow list compose by union; separate
  restrictions compose by conjunction; `forbid` edges remain independently
  enforced and are never overridden. For any well-formed allow sets `A ⊆ B`,
  `Permitted(A) ⊆ Permitted(B)` (equivalently `Forbidden(B) ⊆ Forbidden(A)`).
- **Host-effect provenance:** Direct compiler-owned host effects (`<a external:...>`,
  `<a route:...>`, inline asset fetches, fallback `history_watch`, `session_end`,
  `preference_read`) lower through `Place::DirectEffect(effect) -> Place::Effect(effect)`
  while `Selectable` host adapters (`external_open`, `clipboard_write`,
  `history_push`, `history_replace`, `preference_write`) lower through
  `Place::Request -> Place::Effect(effect)`. Allowing a single `Selectable`
  capability permits that capability while continuing to forbid sibling adapters
  and `DirectEffect(effect)`; allowing the broader `host_effect` permits all
  deliveries of that effect (even if a specific adapter is also listed).
- **Independent occurrence and payload structure:** Each capability delivery
  splits payload values (`Place::RequestPayload`) from invocation control
  (`Place::RequestOccurrence`), including shared actor resource-cache pool
  decisions (`pool -> RequestOccurrence`), with required list-level structural
  facts derived from selected `allow_only` field paths and projected via exact
  `Select... + Step::Whole + Wrap...` edges into `Place::RequestListStructure`
  (failing closed with `FLOW_CONTRACT_INCOMPLETE` if required list projection
  count exceeds `256` or depth exceeds `11`; never silently stopping) and both
  feeding `Place::Request` so existing `forbid` rules and `FL-03` resolution
  remain unchanged. Whole-capability allowance (`field_path: []`) authorizes both
  payload and occurrence; field-level allowance authorizes only that payload
  subtree (never occurrence, even when all fields are allowed) while keeping
  unconditional conditional computation of an allowed field permitted and
  guarding option presence (`Variant("none")`), union discriminants
  (`Variant("$union_tag")`), and list cardinality (`RequestListStructure`).
- **Lazy inventory, canonical plan caching, shared allow lists, and budgets:**
  An immutable `OutwardSinkInventory` is built once per analysis only when
  `allow_only` restrictions exist. Each restriction is normalized into a
  `CanonicalSelection` with a hierarchical `FieldTrie`, cached into shared
  `ExpansionPlan`s with precomputed reusable `probe_roots` (sharing immutable
  `Arc<[String]>` allow lists across effective `RuleReport`s, charging evidence
  `reserve_bytes` before materializing `restriction_expansions`, and deferring
  diagnostic formatting until a violation occurs), and checked against
  deterministic work and retained-probe budgets (`FLOW_CONTRACT_INCOMPLETE` on
  exhaustion). Grouped `from: [...]` rules report `from` in CLI and
  `wodget-wasm` (`Rule.from`), while single-source rules preserve their existing
  format.
- **Assurance boundary and Stage 6 prospective obligations:** Complement
  forbidden probes execute directly through the Verus-verified
  `flow-kernel-checked` (`FG-01..07`) core and `FG-05` evidence replay, with
  `ProgramMetadata` independently binding expected outward-sink places
  (`expected_requests`, `expected_direct_effects`, `expected_effects`,
  `expected_store_targets`, and exact `required_list_paths`) from `ir::Program`
  for bidirectional replay verification; lowering
  and complement expansion remain C1 adapters (`L-A2`, `G-A1..G-A3`), with
  Stage 6 prospective obligations registered in
  `docs/developers/formal-verification.md` (monotonicity, outward-sink
  complement soundness, occurrence separation, and canonical selection
  equivalence).

### 6.1 Differences from v1 §8 and §9 at this stage

- `FLOW_CONTRACT_UNSUPPORTED`: v1 §9 says it carries "the operation or
  construct, its span". The message is "flow contract rule RULE cannot be
  checked: REASON" with one of three fixed reasons (the site's element was
  not found in a view the program shows; the source is written where the
  analysis does not follow it; the sink receives a value the analysis cannot
  trace to its origin). It does not name the operation. It has a span when
  the graph edge has one.
- `FLOW_CONTRACT_VIOLATION`: v1 §9 says it carries "resolved source and sink
  paths, source spans". The message prints the two endpoints as the contract
  wrote them, not a separate resolved form. Witness steps are listed as
  related positions, and only steps that have a source range are listed.
- A contract diagnostic with no source position of its own is reported at
  the program's first position (1:1 of the root file) by the entry points
  of section 1. A violation is located at the edge nearest the end of its
  witness that has a source position, which for a sink reached through a
  generated edge (limit 9) is the last place in source the value passed
  and not the sink itself. Generated edges are not listed as steps. A
  violation whose witness has no positioned edge is reported at 1:1.
- v1 §8 says a rule on an unused endpoint "is reported as having no
  reachable flow". The library report carries the node's `used` flag and the
  rule's `passed` status; the sentence is printed only by the CLI.
- v1 §2 says the resolved provider identity is retained in the resolved
  contract record. No resolved contract record is produced until IFC-REV1;
  the report at this stage holds node ID, kind, an unresolved reason and
  `used`.

## 7. Evidence

`tests/flow_contract_analysis.rs` runs the analysis on a synthetic notes
program. It covers field and argument precision, value and control
dependencies, awaited results, settled awaits and activation handlers as
`outcome<T>`, a loop that awaits, cancellation and refresh of a query,
derived values, component and generic-component sites (shown and never
instantiated), host-view sites, slots and view loops, bound controls with
offered values and gating attributes, a gated handler, a typed drag
interaction (section 9.1), a shared store read by a second actor, declared
invalidation, `external_open` and `clipboard_write` through bound
capabilities, a stream item field with the other ports kept separate, a
stream error and terminal arrival reaching the resource status, every
unresolved reason in the frozen `resolve.*` and `status.*` cases, an
explicit empty contract compared with the omitted one, determinism within
one process, diagnostic order by rule ID, locality of status and dependency
kind, exhaustion, unchanged failure of other checks, `INPUT_SITE`
rejections without a contract (the test of independence from labels and
the enforcement mode was retired with the label system in IFC-FLOW4),
a component property named `input`, unchanged emitted files when sites are
named, and the CLI. Added with the second and the owner's first review
(section 8): the key of `{#each}` and `{#outlet}`, a write and a path write
to a captured field during an await, what leads to an await read through
`pending` and through a second dispatch, the single-await case of limit 17,
the position of a violation through a native `external:` link, a radio's
`option`, `submit` and `invalid` validation with an unvalidated event of
the same form as control case, a preference written and read back with a
different key and a different scope as control cases, a published route
read by a history watch, an editor command reaching the editor's change
event in the repository's document editor example, and walk exhaustion.
Added with the owner's second review: `change` and `input` handlers that
ignore their payload against `click`, `keydown`, `focus` and `blur`
handlers as control cases, on a dynamic value, on a pair of radios and on a
named site; a host view whose handler ignores what it reports; a record
written to a preference with one field read back as a value, its sibling as
control only, and the read's own result field still passing; an editor
command reaching `asset_request` in the document editor example; a report
compared at every edge budget from one upwards until sixteen budgets in a
row produce it, each equal to the unbounded report; what a handler's
argument held, for an awaiting action against one that does not await;
`on:observe` arguments against a constant argument; and an event policy
inside an element, for the same and for a different outer event, against
policies that read nothing selected, and reading the key of a named site.
Added with the third review: a constant event policy inside `{#if}`, in
either branch and without an `{:else}`, behind a `hidden` attribute and
inside `{#each}`, the last with a field the rows are not made from as
control case; a loop's item count against the statement after the loop,
with a sibling field as control case; and an output emitted before such a
loop, against the same action without the loop.
Added at IFC-FLOW3: the tests listed in section 9.1, and
`tests/flow_contract_apps.rs`, which checks contracts against the
repository's CRM and report-editor examples (section 9.2).
Added with the coverage reviews of 2026-11-14: `tests/flow_contract_coverage.rs`,
one test for each dependency those reviews found unfollowed (section 9.6),
each with the rule that is now `violated` and a control case that is
`checked`: a `web-legacy` option without a value; a label's `for` and a
condition inside a label; drag attributes in typed and `web-legacy` roles,
around the source and elsewhere in the surface; a `focus-on-mount` element
and a `focuswithin` handler; a shortcut view against a native link and a
button; two observers of one actor against two actors; a `pointerdown`
policy against a popup; a history watch with and without a fallback; an
editor mounted under a condition in another actor; a stream against a
query; document results against text results; an `emit` in a loop, and
in a second action, against an output's value and an unconditional
`emit`; two fields of a resource argument; `find` over options against
texts. Its last two tests close gaps the reviews named: input sites on a
checkbox, a number, a range, a password field, a multiple select,
`<details on:toggle>` and a named `relative_clock` view, a `session_info`
result and a resource's `settled` member, each against a site and a
result field that reach nothing; and `sort_by`, `distinct_by`,
`take_while`, `any`, `length` of a `filter`, an option `match` expression
and statement, a `for` over a `filter`, an `if` expression, `find`,
`cancel action` and an `invalidate` predicate, each against a site the
program shows and uses for nothing else.
Added with the second round of those reviews, in the same file and with
the same form: a `refresh` whose cached result runs a `ready` handler
inside the commanding run; a keyed reference read against the rows' labels
and against no read; a label whose `for` names an element under a
condition; a component instance's `ref:` alias decided by a site; a host
view inside a label, given a site and beside a condition, each against the
same thing outside the label; a shortcut view against the links of a
document reader and against a `visibility` view's report; `focus-on-mount`
against a `keydown` handler in both profiles and against a shortcut view,
and a `focus` call against a `keydown` handler; a dynamic `required`
against a `focuswithin` handler, and in `web-legacy` an `email` input
against a `text` one; a gated `pointerdown` against a `pointerup` handler
in both profiles; a control bound to `option<doc_text>` against one bound
to `text`; a conditional sign-out and a conditional preference read
against `preference_store`; a scroll target decided by a site against a
`visibility` view; and, since section 9.7, a lazy image and one that loads
at once, each against a scroll target decided by a site (passed) and
against a site deciding whether the image is shown (violated by control).
`tests/compiler.rs`
(`standalone_and_static_pages_send_no_referrer`) asserts the referrer
policy of the standalone and static pages and the options of every `fetch`
in their runtime.
The kernel has unit tests in `src/flow_contract/kernel.rs`, and `decide` in
`src/flow_contract/analysis.rs`.

Implemented and not covered by any test:

- `FLOW_CONTRACT_INCOMPLETE` from a slice that does not check, a solution
  that does not certify, a sink outside its slice, a witness that does not
  replay, a delivery without a grant, endpoints resolved against direction,
  a rule naming an absent node, or an edge outside the graph. Budget
  exhaustion is tested from a program, and a sink that is not a node of the
  graph from a hand-built graph; the kernel's unit tests exercise `closed`
  and `certifies_within` rejecting, not the analysis reporting it.
- Witness truncation at 32 steps and the 12-segment path cut, reached from a
  program.
- The `Lost` and `Unknown` branches (limit 7) reached from a source
  program, and the wording and position of their diagnostics. Only
  `decide` is tested for them, on hand-built graphs.
- Of IFC-FLOW3: a keyed reference declaration over two editors; an editor
  view with no `ref` beside a named one; a component instance that aliases
  a reference; one `editor_state` capability used on two editors; a drag
  role inside a component or a slot, two sources or two targets of one
  interaction, and the fallback for roles the walk did not find; the
  instance path under two nested keyed rows and under `{#outlet}`; limits
  29 to 31 as stated, apart from the editor summary rule of limit 30.
- Of the rows added after the first review of IFC-FLOW3 (section 9.5):
  two dialogs, a dialog inside a component or a slot, and an element
  inside the dialog that is open; a bound control, a drag role and a
  native link under a dialog; a popup's own `popover` expression, two
  popups, and an anchor in another component instance; a cached
  resource's own result against its own status, and each refusal of a
  cursor page taken alone; a keyed `append` against the pages of another
  member; a parent resource two levels up; an action's status after an
  awaited arrival or the freshness guard; limits 33 to 35 as stated.
  The emitted runtime behind these rows was read and not run.
- Of the rows added after the second review of IFC-FLOW3 (section 9.5):
  the first-page refusal for a resource family; three or more shortcut
  views, shortcut views with different keys, and a policy in another
  actor than the shortcut view; a host view that carries a `ref` and a
  component instance that aliases one, as what a focus or scroll call
  depends on; two references of one actor against each other; an
  `editor_command` whose editor is not mounted; limits 36 and 37 as
  stated. The emitted runtime behind these rows was read and not run.
- The path from a `document_parse` or `document_export` request to its
  arrival (limit 10). The second reviewer's probe, a copy of
  `examples/uix-document-values.wodget`, reported the rule `violated`
  through a value dependency; no test of this repository asserts it.
- `map`, `drop_while`, `sort_desc_by` and `all`; a `match` expression over
  a union; list construction; the values an `emit` passes, and an `emit`
  followed by an `await`; `invoke` with an update; references; `{#if}`
  inside a bound control. The rows of section 4 for these rest on reading
  the code. (`find`, `filter`, `take_while`, `sort_by`, `distinct_by`,
  `any`, `length`, the `if` expression, an option `match` and a `checked`
  binding have been tested since 2026-11-14.)
- A resource `watch` condition, a host-view argument as a sink other than
  a navigation guard's, and a resource command's key as part of the
  request. (A resource `when`, a selected value in a resource argument and
  cancelling an action have been tested since 2026-11-14.)
- The gating attributes other than `disabled`, and on the path to an event
  policy other than `hidden`. Of event policies, `keydown`, `textkeydown`
  and, since 2026-11-14, `pointerdown` policies are tested; a policy
  inside a component or a slot is not.
- Any runtime rejection of a value (limit 25), a render fault (limit 26)
  and a storage refusal (limit 28): no test and, for the last two, no
  probe. Limits 25 to 28 as stated.
- Of the rows added after the owner's second review: every non-gesture
  event other than `change`, `input`, `submit`, `invalid`, `observe` and,
  since 2026-11-14, `toggle`, `cancel` and `focuswithin`; the gesture
  events other than `click`, `keydown`, `focus` and `blur`; host-view
  events other than the notes program's timer, shortcut views and, since
  2026-11-14, a relative clock; the single place
  for unreadable preference configuration; the read-error edge of a
  preference; the direct image edge of a document view; an activation
  argument among what a handler held; an `actor`-lifetime action;
  limits 20 to 24 as stated.
- Limits 1 to 3 and 8 to 10 as stated, including the `length(tags)` example
  of limit 2. Of limit 9 only the position of one violation is tested.
- Of the rows added after the second and the owner's first review: a captured
  shared store field (`data:` key) and a component-scoped field in the
  freshness guard; the `queue`, `latest` and `parallel` settings
  specifically; `invalid` on an element that is not a form; preference
  bindings that differ in namespace, session or version, or whose
  configuration is missing; the held place reaching the result of
  `editor_command`; a native `route:` link reaching a history watch;
  limits 18 and 19.
- That an unresolved name is absent from its diagnostic. One test checks
  that three diagnostics repeat none of four program strings; nothing
  checks the general statement in section 6.
- A `refresh` with a key, and cancellation of a stream. (The `invalidate`
  statement has been tested since 2026-11-14.)
- Spec §8's stream cases beyond those above: a terminal callback write, and
  a port's flow found through the call's request with no rule naming the
  port.
- Of the rows added after the coverage reviews of 2026-11-14 (section 9.6):
  a label with a fixed `for`, a label inside a component instance, and a
  label that activates a button; `autofocus`, `focus-fallback`, a `focus`
  call and a `focuswithin` handler in another actor than the focused
  element; the `web-legacy` `aria-label` of a drag role, a role inside a
  component instance, and a shortcut view in another actor than the link
  it decides; observers in two component instances of one actor; the
  attachment count apart from the document ledger (the editor test is
  also satisfied through the ledger, section 9.6) and an editor reply as
  what it reaches; the ledger through an action parameter, an editor
  place, a drag interaction, a shared store field and a resource status,
  and with a record name the walk does not resolve; a provider stream's
  declared budget; a history watch with a fallback under a navigation
  guard; limits 38 to 45 as stated. The emitted runtime behind these rows
  was read and not run.
- Of the rows added after the second round of the coverage reviews: an
  `append`, a keyed `refresh` and an `invalidate` as commands that run a
  `ready` handler (only `refresh` is tested); a reference owned by a
  component instance in the budget; an alias in the payload of the
  elements around an instance (only its effect on a `focus` reply is
  tested); the document ledger in an editor's payload (no program was found
  where nothing else connects it, section 9.6); `autofocus`,
  `focus-fallback`, `textkeydown`, `keyup`, `input` and `change` handlers and
  a bound control as what program-directed focus decides; the scroll of a
  `focus` call and of a form. These parts of the new tests pass, and were
  not shown to fail with their fix switched off because an earlier
  assertion of the same test failed first: the `focus` call part of the
  focus test, the `web-legacy` runs of the focus and pointer tests, the
  preference-read part of the retirement test and the `email` part of the
  validation test (section 9.6). Limits 46 to 48 as stated. The emitted
  runtime behind these rows was read and not run.
- `MODULE_BINDING` for two components with one identity in a module.
- The `INPUT_SITE` messages for a behavior body, an element with no source
  position and a host view without a capability.
- The node-ID and code tiebreaks of the diagnostic order, locality of
  diagnostics (only status and dependency kind are compared), and
  determinism across processes.
- The conservative fallback for a generic instance that cannot be
  attributed (limit 6), and limits 13 to 16.

Until 2026-11-14 this list also named "`route:` and asset attribute values
as such" as untested, and said that `preference_store` and `route_publish`
were reached only in the CRM example. That was wrong (coverage review S5):
`a_preference_write_and_a_native_route_link_reach_their_effects` tests a
native `route:` link into `route_publish` and a preference write into
`preference_store`, and `what_chooses_an_asset_reaches_the_request_for_it`
an asset value into `asset_request`.

## 8. Review record

Two rounds of clean-context review by read-only agents, each a code review
and a document review followed by fixes, two code reviews by the owner, and
a third clean-context code review the owner asked for are recorded in the
LAB-041 section of [contracts](contracts.md). A review is a reading plus
the commands the reviewer ran; it is not a proof. The owner's reviews ran
no tests.

Every row below is a case in which a rule was reported `passed` although
the dependency exists in the modelled program. All were defects of
`lower.rs`. Each has a fix and a test, except the last row of round 3.

Round 1, reproduced with the CLI:

| Missed dependency | Fix | Test |
| --- | --- | --- |
| An activation handler lost the fields of a union or option result, because the result was not placed under `Returned` | The handler payload is the call as `outcome<T>` | `an_activation_handler_receives_the_call_as_an_outcome` |
| What one loop iteration awaited did not reach statements earlier in the body on the next iteration | The body of an awaiting loop is lowered a second time | `what_an_iteration_awaits_decides_the_next_iteration` |
| A bound control ignored the values it offers and its enabling attributes | Offered values and gating attributes reach the bound state | `a_bound_control_carries_what_it_offers_and_what_enables_it` |

Round 2, reproduced with the CLI:

| Missed dependency | Fix | Test |
| --- | --- | --- |
| The `key` of `{#each}` and `{#outlet}` decided nothing inside the row | The key is a control dependency of the block's contents | `the_key_of_a_keyed_block_decides_what_its_rows_do` |
| A write to a captured field during an await stops the run (`STALE_ACTION`); the guard was not modelled | Captured fields reach the statements after each await | `a_write_to_a_captured_field_decides_what_follows_an_await` |
| A run that awaits decides whether a later dispatch of the same action starts; not modelled | What leads to an await reaches every statement of the action and its `pending`. Fixed in part: the awaited call's own arrivals are not included, and the reviewer's probe of that shape still reports `checked` (limit 17) | `what_leads_to_an_await_is_followed_and_how_long_it_lasts_is_not` |

The owner's first review, by reading:

| Missed dependency | Fix | Test |
| --- | --- | --- |
| A radio's `option` value did not reach its bound state | `option` is one of the values a bound control offers | `a_radio_selection_carries_its_option_value` |
| Form validation decides whether `submit` or `invalid` runs; a handler that ignores its payload carried nothing | The payload is a control dependency of both handlers | `form_validation_decides_which_handler_runs` |
| A value stored by `preference_write` and returned by `preference_read` was two unrelated endpoints | The write reaches the reads that share its storage identity | `a_stored_preference_is_followed_into_the_capability_that_reads_it`, `a_preference_scope_decides_which_actors_read_a_write` |
| An editor command did not reach what the editor later reports | One held place per actor (section 4) | `an_editor_command_is_followed_into_what_the_editor_reports` |

The owner's second review, by reading, of the tree with the fixes above. It
states that the cases of the first review are covered:

| Missed dependency | Fix | Test |
| --- | --- | --- |
| A native editing event (`change`, `input`) whose handler ignores its payload carried nothing, although whether it is reported depends on what the control holds | The payload is a control dependency of the handler for every event outside a fixed list of gestures, and for host-view events | `what_an_element_holds_decides_whether_its_events_occur`, `what_a_host_view_is_given_decides_whether_it_reports` |
| An editor command did not reach the editor's image requests | The held place reaches `asset_request` when the actor's views show images | `an_editor_command_is_followed_into_what_the_editor_reports` (rule `r4`) |
| A preference write that fails its size bound leaves the earlier value, so every field of the write decides what a read returns; only the stored field was followed | Every part of the request is a control dependency of the stored value; the stored fields stay values | `every_field_of_a_preference_write_decides_what_a_later_read_returns` |

Found by the author while applying those fixes or writing this record, with
no review finding behind them:

| Missed dependency | Fix | Test |
| --- | --- | --- |
| A route published through `route_publish` did not reach a history watch, the same shape as the preference relay | The effect reaches every history watch item port | `a_published_route_is_followed_into_a_history_watch` |
| A write through a path (`set form.text=...`, `bind:value={form.text}`) to a captured field did not reach the freshness guard, because only a fact about the field as a whole did | What decides a path write is kept per field and reaches the guard | `a_write_through_a_path_to_a_captured_field_decides_what_follows_an_await` |
| The runtime also stops a run after an await when what the dispatching handler's arguments read from the view has changed; not modelled | What a handler held reaches every statement of an awaiting action | `what_a_handler_held_decides_whether_an_awaiting_action_goes_on` |
| An `on:observe` handler is delivered when its arguments change; a handler that ignores them carried nothing | Every part of each argument is a control dependency of the handler | `what_an_observation_is_given_decides_whether_it_is_delivered` |
| An event policy decided nothing for the handlers of the elements around its own, and a policy that reads its event could not be checked (`unsupported`) | A policy is a control dependency of every handler of every enclosing element and is evaluated against the event payload | `what_an_event_policy_reads_decides_the_handlers_around_it` |

Round 3, of the tree with all the fixes above, reproduced with the CLI.
The runtime behavior behind each row was read, not run:

| Missed dependency | Fix | Test |
| --- | --- | --- |
| A constant event policy inside `{#if}` or `{#each}` carried nothing to the handlers around it, although the condition or the rows decide whether the stopping element is there | The conditions, collections and gating attributes on the way to a policy go with it | `what_shows_an_element_decides_whether_its_event_policy_applies` |
| A loop given more items than its declared `limit` stops the run; the collection decided the body only | The collection as a whole decides every statement after the loop | `how_many_items_a_loop_is_given_decides_what_follows_it` |
| An output is dropped when the run that emitted it fails or is cancelled; the handler depended only on what led to the `emit` | The handler also depends on the control context the action ends with | `what_stops_a_run_decides_whether_its_outputs_are_delivered` |
| A value the runtime rejects (text over 4096 bytes, a number that is not finite) ends the run at that statement; no dependency is recorded | Not fixed. Limit 25, by the owner's decision of 2026-11-11 | None |

Round 3 also reported that output delivery depends on the last render
(P2; now limit 26, not followed), that the parenthesis of limit 2 read
against its own last sentence (reworded), and three gaps in the untested
list (added). It names what it did not examine: resources and queries,
navigation guards, streams, dialogs, drag, references, outlets, forms, the
document adapters, the capture code of `render/event.rs`,
`observations.rs`, the second half of `kernel.rs` and most of the LAB-041
record.

Also from those reviews: lowering did not stop when the graph budget was
exhausted, so nested awaiting loops could run for a time exponential in
their depth (the owner's first P2; fixed with the walk budget, test
`a_walk_that_outgrows_its_budget_is_incomplete`); the passes that follow
the walk were not charged to that budget (the owner's second P2; fixed,
test `a_budget_decides_whether_there_is_a_report_and_never_what_it_says`);
the preference relay compared every writer with every reader, and now
goes through one place per storage identity (the same P2); a violation
through a generated edge was reported at 1:1 (round 2; fixed, test
`a_violation_through_a_generated_edge_is_reported_at_a_source_position`);
and the CLI described an edge-less contract as checked (round 2;
reworded).

The owner's second review was of the tree that held the fixes for the first
and the first two rows the author found. Round 3 read the tree that held
everything before it. No reviewer has read what came after round 3: the
three fixes of its table and limits 25 to 28.

## 9. IFC-FLOW3 (LAB-042)

Spec §10 gives this stage as: close editor, component and asynchronous
summaries, selectable host effects and representative rich-app tests;
benchmark sparse and broad contracts and eliminate dependence on exhaustive
allowed-edge artifacts. What was done against each item is below. All of it
is test evidence for the programs named. Labels are not removed by this
stage, no proof was written, and nothing here is installed acceptance.

### 9.1 What changed

| Item | Change | Tests |
| --- | --- | --- |
| Sink slice, shared propagation, work counts | Section 3.1. `Report::work` carries the counts of section 9.2 | `rules_from_one_source_share_a_propagation_confined_to_their_sinks`, `a_rule_is_decided_alike_alone_and_among_others`, kernel unit tests |
| Editor summary | Editors of one actor are told apart by reference (section 4, limits 10 and 29) | `a_command_reaches_the_editor_it_names_and_no_other`, `an_editor_command_is_followed_into_what_the_editor_reports` |
| Component summary | None was added: components stay instantiated (section 3.1). The instance path a component's handler receives is bound to the keys around it, which removed a value the walk left untraced | `a_handler_in_a_component_instance_is_given_the_keys_of_its_rows` |
| Asynchronous summary | No summary was added: asynchronous constructs stay lowered edge by edge. After the first review of this stage the rows of section 4 for resources, resource commands and the status of an action were widened (section 9.5). Limits 13, 17 and 18 stand; limits 34 and 35 were added | The resource and action tests of section 9.5; the report-editor test follows a settled query's result into a later command |
| Drag | A typed interaction is followed through what its roles are given (section 4, limit 12). Before this stage every rule into a sink a dropped action reaches was `unsupported` | `a_drop_carries_what_the_elements_in_its_roles_were_given` |
| Selectable host effects | No effect was added to the five of v1 §2 (`clipboard_write`, `external_open`, `route_publish`, `preference_store`, `asset_request`). The adapters that are not selectable are as `flow_contract::host_adapter_effect` lists them | Every rule of `tests/flow_contract_apps.rs` is asked against all five |
| Navigation guards | What a guard view is given is followed into the navigations it can refuse, and a navigation into what a guard reports (section 4, limit 32) | `what_a_navigation_guard_is_given_decides_whether_the_page_navigates`, `a_guard_and_a_navigation_in_different_actors_decide_each_other` |
| Dialogs and popups | One place for the page (section 4, limit 33). IFC-FLOW2, and this stage until its first review, followed nothing of a dialog beyond the gating attributes of its own subtree | The dialog, popup, host-adapter, editor and reader tests of section 9.5 |
| Shortcut views | One place for the page (section 4, limit 36). Until the second review of this stage a shortcut view depended only on what it was itself given | `what_a_shortcut_view_is_given_decides_whether_another_reports`, `an_event_policy_decides_whether_a_shortcut_view_reports` |
| Focus and scrolling | One place for each actor (section 4, limit 37). Until the second review of this stage the reply of a `focus` or `scroll_to` call depended only on its request and, after the first review, on the dialog place | `what_mounts_a_referenced_element_decides_how_a_focus_call_ends`, `what_mounts_a_scroll_target_decides_how_a_scroll_call_ends` |
| Rule decision | `decide` is separate from resolution and from diagnostics (section 3.2) | Six unit tests in `src/flow_contract/analysis.rs` |
| Frozen cases | The `flow.*`, `locality.*`, `footprint.*` and `exhaustion.*` cases of `fixtures/flow-contract/resolution-cases.json` run | `frozen_flow_cases_hold` |

The navigation-guard row is a flow that IFC-FLOW2, and this stage until its
gate scenarios were listed against the tests (section 9.4), did not follow:
a rule from a value a guard view is given to `route_publish` or
`external_open` passed. The three reviews of IFC-FLOW2 did not examine
navigation guards. The first test above failed before the change with every
rule `passed`. The CRM example shows a guard in seven of its actors, so its
graph and the measurements of section 9.2 were taken again after the
change; no verdict of its tests changed.

The rows for the asynchronous summary, for dialogs and popups, for
shortcut views and for focus and scrolling were written after the reviews
of this stage. Section 9.5 lists the flows
those reviews found unfollowed; the CRM verdicts and the measurements of
section 9.2 changed with their fixes and are given there as they are now.

Two frozen cases are run on a program that differs from their frozen
description. `footprint.relevant_opaque_operation` describes a rule whose
only candidate path runs through an operation the analysis cannot use a
summary of, and `footprint.unrelated_opaque_operation` the same program
with a rule that does not touch it. No source program was found that puts
an untraced value between two endpoints that resolve (section 9.3). The
test uses a component that is handed slot content and never renders it:
a rule from a named site inside that content is `unsupported` (limit 6),
and a rule between two other endpoints of the same program passes. The
frozen expectations hold for that program; the frozen description of the
operation does not describe it. The owner has not been asked to accept or
amend the two descriptions.

### 9.2 Example applications and measurements

`tests/flow_contract_apps.rs` checks contracts against two programs of this
repository, which hold synthetic data and are checked, never run:

| Program | Profile | Graph |
| --- | --- | --- |
| `examples/crm` (modular CRM, 54 operations) | `web-legacy`; it does not compile as `web-uix-1` | 1,890 nodes, 50,701 edges |
| Report-editor sample (`document_editor`, command/state capabilities, toolbar) | `web-uix-1` | 402 nodes, 1,652 edges |

The graph sizes are those after both rounds of fixes of section 9.6, as the
measuring test reported them on 2026-11-14. After the first round they
were 1,859 nodes and 49,897 edges, and 400 nodes and 1,607 edges; before
either, 1,849 nodes and 45,478 edges, and 396 nodes and 1,377 edges.

Neither program names an input site, so every source in those tests is a
capability result.

Results the tests assert. In the CRM, the body of the note `get_note`
returns is a value dependency of `update_note` `changes` and `create_note`
`body`, and a control dependency of `create_task` `body`, `update_company`,
`navigate`, `route_publish` and `preference_store`; the body of a note in
the list `list_notes` returns is carried to no sink asked and is a control
dependency of seven of them (`update_note` `changes`, `create_note` `body`,
`create_task` `body`, `update_company`, `navigate`, `route_publish` and
`preference_store`), because it is counted against the byte limit of the
cursor that lists it (limit 34), where before the first review of this
stage all ten rules from it passed; the `id` beside it in the same row is
a value dependency of `navigate`; and none of the three reaches
`clipboard_write`, `external_open` or `asset_request`. No verdict the CRM
test asserts changed with the fixes of section 9.6. Of the broad
contract below, one rule changed, in the second round: the whole result
of `session_end` now reaches `preference_store` by control, because a
sign-out retires the page, which deletes the preferences it wrote or read
(section 4). In the report
editor, the loaded document is a value dependency of the editor's
`document`, of `asset_request` and (limit 30) of the command's `command`,
and a control dependency of the editor's `revision` and the command's
`request_id`; the incarnation a settled `editor_state` returns is a value
dependency of the incarnation the command is sent with; the command's
reply is a control dependency only; the reply of `open_link` reaches
nothing; and nothing reaches `open_link`, `clipboard_write`,
`external_open`, `route_publish` or `preference_store`. The loaded
record's `source` field, a document text, is carried to no sink. Before
the fixes of section 9.6 it reached nothing; it is now a control
dependency of seven of the twelve sinks asked (the editor's `document` and
`revision`, the command's `command`, `incarnation` and `request_id`, the
`editor_state` request and `asset_request`), because the page's document
retention ledger counts its bytes (limit 39).
No rule in either program was `unsupported`.

Those are statements about what this analysis reports for those rules.
A `passed` rule there has the standing section 3.2 gives it: the lowering
target is unproved.

Measurements, taken 2026-11-11 on one workstation (Intel Core Ultra 7
258V, 31.5 GiB, Windows 11, rustc 1.98.1) with other work running on it.
They compare contract shapes on these two programs on that machine. They
are not hosted latency and nothing about a hosted service follows from
them. No program near either ceiling of section 6 was measured, and no
program larger than the CRM example.

The four contracts for each program, as
`measure_contracts_of_four_shapes_on_the_example_applications` builds them:

| Shape | CRM | Report editor |
| --- | --- | --- |
| empty | One node, no rule | One node, no rule |
| narrow | One rule: listed note body to `create_task` `body`, which is violated by control since the fixes of section 9.5 | One rule: the loaded record's `source` to `open_link`, which the program never invokes |
| overlapping | 10 rules: two fields of `get_note` to five whole arguments | 8 rules: two fields of `load_report` to four whole arguments |
| broad | 2,950 rules: the whole result of each of 50 queries and mutations to every whole argument and all five host effects | 40 rules: likewise, 4 sources |

Work counted by the analysis, which does not depend on the build or the
enforcement mode. "Slice" is the sum over propagations of the nodes each
was confined to, "visited" the nodes that came to hold a fact, "facts" the
facts held, and "applications" the edges applied. The counts were taken
again on 2026-11-14, in a debug build, after both rounds of fixes of
section 9.6; the time and memory tables below were not.

| Program, shape | Rules: passed / violated | Propagations | Slice | Visited | Facts | Applications |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| CRM, empty | 0 | 0 (no graph built) | 0 | 0 | 0 | 0 |
| CRM, narrow | 0 / 1 | 1 | 1,386 | 1,294 | 7,253 | 251,794 |
| CRM, overlapping | 0 / 10 | 2 | 2,772 | 2,588 | 3,734 | 130,730 |
| CRM, broad | 556 / 2,394 | 50 | 70,050 | 60,220 | 187,620 | 6,816,650 |
| Report editor, empty | 0 | 0 (no graph built) | 0 | 0 | 0 | 0 |
| Report editor, narrow | 1 / 0 | 1 | 0 | 0 | 0 | 0 |
| Report editor, overlapping | 2 / 6 | 2 | 180 | 162 | 229 | 2,108 |
| Report editor, broad | 25 / 15 | 4 | 364 | 246 | 360 | 3,300 |

Before the fixes of section 9.6 the report editor's overlapping contract
had 5 rules passed and 3 violated and its broad contract 28 and 12. The
three rules that changed in the overlapping contract are those from the
loaded record's `source` to the editor, the command and `editor_state`,
which the document retention ledger now decides (limit 39); which three
changed in the broad contract was not traced. The second round changed
no report-editor tally. The CRM broad contract had 557 rules passed and
2,393 violated before the second round, and the one that changed is the
`session_end` rule named above (found by running the contract with the
lowering of each round). The first round left the CRM tallies as they
were, with somewhat smaller counts (narrow: slice 1,353, visited 1,261,
facts 7,121, applications 221,638).

In the CRM a sink's slice is most of the graph (1,386 of 1,890 nodes for
one argument), so on that program the slice removes little. Before the
fixes of section 9.5 the narrow rule passed and was cheap, because its
source reached 13 nodes. With the refusals of a cursor page followed
(limit 34) the same rule is violated by control and its one propagation
visits 1,294 nodes, so the CRM's narrow row no longer measures a rule
that passes. The report editor's does: its sink is an operation the
program never invokes, the slice is empty and no fact is propagated. The
broad contract ran 50 propagations for 2,950 rules; 556 of them pass,
the 557 that passed after the fixes of section 9.5 less the `session_end`
rule.

The tables below were measured before IFC-FLOW4. "Disabled" and "strict"
are the removed `flow_enforcement` modes; the compiler now has neither, and
no row was measured again after the removal.

Time of one whole check inside the test process (link and parse excluded,
contract parse included), each after one unmeasured check, milliseconds.
The debug columns are one run, made while the five other tests of the file
ran in the same process; the release columns are the least of three runs
of the measuring test alone.

| Program, shape | Debug, disabled | Debug, strict | Release, disabled | Release, strict |
| --- | ---: | ---: | ---: | ---: |
| CRM, empty | 324.2 | 605.1 | 93.6 | 112.2 |
| CRM, narrow | 922.0 | 1,022.1 | 194.4 | 198.6 |
| CRM, overlapping | 702.1 | 854.4 | 155.2 | 202.0 |
| CRM, broad | 9,753.5 | 9,412.8 | 1,391.0 | 1,603.5 |
| Report editor, empty | 114.5 | 274.6 | 26.6 | 37.6 |
| Report editor, narrow | 138.3 | 201.9 | 31.9 | 38.0 |
| Report editor, overlapping | 104.4 | 164.8 | 31.7 | 40.1 |
| Report editor, broad | 267.5 | 167.2 | 27.2 | 45.3 |

The machine was busy and the runs differ by more than the rows do: over
the three release runs the broad CRM contract took 1,391.0, 1,546.9 and
1,688.1 ms disabled and 1,603.5, 1,914.2 and 2,109.8 ms strict, and the
report-editor rows as a whole are within what a rerun changes. The release
build is `cargo build --release` with the repository's default profile.

The command-line compiler, release build, `check` with its output
discarded: least wall time of three runs of the whole process, and the
greatest peak working set of the three as Windows reports it.

| Program, mode | No contract | Empty | Narrow | Overlapping | Broad |
| --- | ---: | ---: | ---: | ---: | ---: |
| CRM, disabled, ms | 213.3 | 198.3 | 440.5 | 374.3 | 2,185.0 |
| CRM, disabled, MiB | 127.2 | 127.5 | 144.5 | 143.9 | 148.7 |
| CRM, strict, ms | 282.6 | 246.3 | 407.1 | 547.0 | 2,181.9 |
| CRM, strict, MiB | 133.5 | 133.5 | 149.9 | 149.0 | 154.2 |
| Report editor, disabled, ms | 104.3 | 111.2 | 110.0 | 116.1 | 116.5 |
| Report editor, disabled, MiB | 35.8 | 35.9 | 37.1 | 36.7 | 36.9 |
| Report editor, strict, ms | 117.8 | 194.2 | 218.9 | 127.4 | 150.7 |
| Report editor, strict, MiB | 40.3 | 40.5 | 40.4 | 40.1 | 40.3 |

Building the contract graph of the CRM added about 17 MiB to the peak and
the broad contract 4 to 5 MiB more; one propagation's facts are held at a
time. The broad CRM run writes 2,393 violation diagnostics (1.1 MB of
text). With that output redirected to a file through PowerShell's
`Start-Process` the same run took 18.9 s; the time was in the redirection
and not in the compiler. That one figure was taken before the
navigation-guard change of section 9.1 and was not taken again.

The work counts, times and peaks above are of the tree as it is, after
the fixes to the second review's findings (section 9.5). The times are
higher than those this section held before those fixes, taken earlier the
same day. The machine was doing more: the CLI with no contract, which runs
none of this analysis, took 172.8 ms then for the CRM and 213.3 ms now,
and 67.5 ms then for the report editor and 104.3 ms now. The fixes added
one node and 233 edges to the CRM graph and raised the edge applications
counted by 1.4 to 1.6 percent in each shape. How much of the rest of the
difference in time is the analysis was not separated, and the broad CRM
check in the release test, 1,083.6 ms before, is not shown by these runs
to have stayed there.

The older exhaustive graph, for comparison (the `flow` command of that
build, removed in IFC-FLOW4 with the graph):
its artifact for the CRM holds 2,139 nodes and 48,097 allowed edges in 8.0
MB of JSON, and for the report editor 360 nodes and 14,356 edges in 2.3
MB. Its nodes are label endpoints and its edges are every allowed
endpoint-to-endpoint flow, so the counts are not counts of the same thing
as the contract graph's. The cost of building it is the difference between
the strict and disabled columns with no contract: about 70 ms for the CRM
and 14 ms for the report editor in these runs, and about 30 and 8 ms in
the earlier ones. The contract analysis did
not build or read it.

### 9.3 The search for an untraced value

The lowering was instrumented, temporarily, to count the edges it adds from
`Unknown` and to `Lost`, and the CLI was run with a one-rule contract over
every single-file program in `examples/` and the directory examples
`crm`, `crm-app`, `crm-board`, `developer-guide`, `hello-world`,
`modules`, `uix-presentation` and `uix-references`, each under the profile
or profiles it compiles with. Every program reported zero of both. The
`ui-combobox`, `ui-controls`, `ui-listbox`, `ui-menu`, `ui-notices` and
`ui-tabs` directories were not examined: checked from their own directory
they fail `MODULE_PATH` for an import outside the project root. The
instrumentation was removed.

Two shapes that IFC-FLOW2 recorded as untraced were traced to their cause
and are now followed: the path of a component instance (section 4) and a
typed drag interaction. The limit 15 shape did not exist. What this shows
is that these programs do not reach the two branches. It does not show
that no program does, and it says nothing about dependencies the walk
drops without reaching them.

### 9.4 Gate scenarios of the dispositions

Section 1 of `docs/flow-contract-dispositions.md` marks eleven label gates
`removed-becomes-fixture`: the gate goes at IFC-FLOW4 and its scenario is
to exist as a contract test before then. The tests below are in
`tests/flow_contract_analysis.rs` and run on the synthetic notes program.
Each shows that a rule written with the endpoint kind the row names is
`violated` for one program of that shape. None of them shows that the
analysis reports every program the label gate rejected. The gates
themselves were removed in IFC-FLOW4 (LAB-043); no rule takes their place
unless a contract states one.

| Row | Scenario | Endpoint | Test |
| --- | --- | --- | --- |
| F1 | Invoke and await into an operation | `capability_argument` | `a_typed_value_reaching_one_argument_field_violates_only_that_field`, `an_awaited_result_is_a_value_and_its_error_decides_what_follows` |
| F1 | Refresh and cancel of a resource | `capability_argument` | `deciding_a_cancellation_or_a_refresh_reaches_the_request_and_its_arrivals` |
| F1 | Resource argument | `capability_argument` | `each_port_of_a_call_is_found_by_name_and_through_its_request` |
| F1 | Host view and activation deliveries | `capability_argument`, `host_effect` | `host_effects_are_reached_through_the_capabilities_bound_to_them` (activation), `a_guard_and_a_navigation_in_different_actors_decide_each_other` (host view) |
| F1 | Asset load | `host_effect` `asset_request` | `what_chooses_an_asset_reaches_the_request_for_it` |
| F3 | Native link | `host_effect` `external_open`, `route_publish`; `capability_argument` on the link capability | `a_violation_through_a_generated_edge_is_reported_at_a_source_position`, `a_preference_write_and_a_native_route_link_reach_their_effects` |
| F7 | Query invalidation | `capability_argument` on the query | `a_declared_invalidation_is_a_control_dependency_of_the_query_request` |
| F22, F23 | Navigation guard veto and browser navigation | `host_effect` `route_publish`, `external_open` | `what_a_navigation_guard_is_given_decides_whether_the_page_navigates`, `a_guard_and_a_navigation_in_different_actors_decide_each_other` |
| F24 | `external_open` | `host_effect` `external_open` | `host_effects_are_reached_through_the_capabilities_bound_to_them` |
| F25 | Preference write | `host_effect` `preference_store` | `a_preference_write_and_a_native_route_link_reach_their_effects` |
| F26 | What a guard is given | `capability_argument` on the guard capability | `a_guard_and_a_navigation_in_different_actors_decide_each_other` |
| F27 | Clipboard write | `host_effect` `clipboard_write` | `host_effects_are_reached_through_the_capabilities_bound_to_them` |
| F31 | Argument to a provider operation | `capability_argument` | The F1 invoke tests. No test uses a provider-bound operation with an egress port: the contract does not select ports (v1 §6.2) |
| F32 | Relay writer | `capability_argument` on the `store_write` capability, and through the store | `a_store_write_is_followed_into_the_actor_that_reads_the_store` (through the store); `a_branch_on_a_selected_value_is_a_control_dependency` and the other tests whose sink is the argument of `save_draft`, a `store_write` capability |

Of the resource-command call sites of F1, `cancel`, `refresh` and `append`
with and without a key have a test
(`appending_to_a_cursor_sends_what_the_page_before_returned`,
`a_keyed_command_that_names_no_member_stops_the_run`); a `refresh` with a
key has none.

Five places where this stage differs from what the dispositions wrote for
it. The dispositions are frozen text and are not edited.

- `session_end` (E10) is recorded as an outward effect outside the
  contract, with "no application value leaves", and `preference_read` as
  having no outward effect. Both are incomplete: retiring the page, which
  `session_end` does, deletes every preference key the page wrote or read,
  and a later page reads that storage back, so whether the page signs out,
  and whether it read a preference, decides what it leaves in preference
  storage. The positions in `flow_contract::host_adapter_effect` are
  unchanged; the lowering follows both requests into `preference_store`
  (section 4, coverage review R2-S1).

- `history_watch` is recorded as having no outward effect, on the basis
  that it is "a stream with an empty input record". With a `fallback` route
  in its binding it has one: it replaces the page location with that route
  when it reads a location that does not parse, and in a mounted page it
  asks the embedding host to navigate. The position in
  `flow_contract::host_adapter_effect` is unchanged, as the freeze
  requires; the lowering follows the write into `route_publish` (section 4,
  coverage reviews S1 and X-1).
- `session_info` and the preference adapters are recorded as having no
  outward network effect in standalone mode. Whether a capability call happens
  is decided by the request, which `capability_argument` on those capabilities
  selects, so no rule is missed.

- Rows E13 and F26 say `navigation_guard` is outside the contract and has
  no `host_effect`. That is still so: no effect ID names the guard. The
  lowering now follows the guard's veto into `route_publish` and
  `external_open` (section 4), which rows F22 and F23 asked for and which
  the adapter's position alone did not give.
- Rows P15 and P19 and open point 9.6 propose that IFC-FLOW3 add a check
  that emission uses the asset delivery a `checked` contract was analysed
  with. It was not added. No command that emits reads a contract (section
  1), so there is no emission for the check to constrain, and the contract
  entry point analyses file delivery only (limit 8). The check belongs
  with the first entry point that both reads a contract and emits. The
  label-triggered checks P15 and P19 were removed with the label system in
  IFC-FLOW4, so no check now ties emission to the delivery a contract was
  analysed with, and the proposal in 9.6 is still the owner's to accept.

### 9.5 Review record

Two rounds of clean-context review by read-only agents, each followed by
fixes, as the stage requires. A review is a reading plus the commands the
reviewer ran; it is not a proof. Both reviewers ran the release CLI on
synthetic programs of their own and read the emitted runtime; neither ran
an emitted program, a browser or a server. The fuller record is the
LAB-042 section of [contracts](contracts.md).

Every row below is a case in which a rule was reported `passed` although,
by a reading of the emitted runtime, the dependency exists. All were
defects of `lower.rs`.

Round 1, each reproduced with the CLI by the reviewer:

| Missed dependency | Fix | Test |
| --- | --- | --- |
| How a parent resource ends decides whether a resource whose argument reads it is requested | The status of each parent is a control dependency of the request | `how_a_parent_resource_ends_decides_whether_its_child_is_requested` |
| A `ready` handler that fails fails its resource | The status of the handler's action is a control dependency of the resource's status | `a_ready_handler_that_fails_decides_the_resource_and_its_children` |
| `append` on a cursor resource sends the `next` field of the page before (also `passed` on six rules of the CRM example) | That field reaches the request as a value, and the resource's status as control | `appending_to_a_cursor_sends_what_the_page_before_returned` |
| What opens a modal dialog decides the events of everything outside it | One place for the dialogs of the page (section 4) | `an_open_dialog_decides_the_events_outside_it` |

Found while those four were being fixed, by reading the runtime around
them and by one more probe:

| Missed dependency | Fix | Test |
| --- | --- | --- |
| A run that a loop limit, an awaited arrival or the freshness guard stops leaves its action with an error, which a later statement or another action can read | The status of an action receives the control context the action ends with | `what_stops_a_run_decides_the_status_of_its_action` |
| A cursor page or a cached result is refused by what it holds and how large it is | Every part of each result is a control dependency of the resource's status and data (limit 34) | `what_a_cursor_page_holds_decides_the_status_of_its_resource` |
| The cached resources of an actor share a byte ceiling | One place for them | `cached_resources_of_an_actor_decide_each_other` |
| A host adapter asks whether a dialog covers what it acts on | The dialog place reaches what host views report and the source ports of host adapters | `an_open_dialog_decides_what_host_adapters_report` |
| A popup is shown only while its anchor is, and only the popup shown last is asked to close | Popups and anchors feed the same place | `what_shows_an_anchor_decides_the_events_of_its_popup` |
| A keyed command that names no member of its family stops the run | The key and the resource's request are control dependencies of what follows the command | `a_keyed_command_that_names_no_member_stops_the_run` |
| A document reader follows a link only when no dialog covers it | The dialog place reaches the reader's navigation request | `an_open_dialog_decides_the_links_a_reader_follows` |

Nine of those eleven tests were written before any fix and failed with
every rule `passed`. `a_keyed_command_that_names_no_member_stops_the_run`
was written with its fix and is not recorded as having been run without
it. `an_open_dialog_decides_the_links_a_reader_follows` failed before its
edge was added. Two further tests were written for dependencies that
turned out to be followed already and needed no change to the lowering:
`what_shows_a_behavior_scope_decides_the_requests_of_its_behavior` (the
compiler writes the scope's condition into the behavior's members) and
`an_open_dialog_decides_what_a_command_leaves_in_an_editor` (through the
run that sends the command; its first form sent the command from a
`ready` handler, which the compiler refuses, and was rewritten). The CRM verdicts that changed with these
fixes are in section 9.2.

Round 2, a second reviewer with no knowledge of the first, after those
fixes. Verdicts are the release CLI's; the runtime behaviour was read:

| Missed dependency | Fix | Test |
| --- | --- | --- |
| A first request whose cursor field is not null is refused whole (`src/runtime/queries.rs`), so that field decides the other fields of the request | The field is a control dependency of the request (section 4, limit 35) | `a_cursor_field_that_is_not_null_refuses_the_whole_request` |
| Two `shortcut` views on one key: the one that reports prevents the press, so what one is given decides whether the other reports (`src/backends/web/services.rs`) | One place for the shortcut views of the page (section 4, limit 36) | `what_a_shortcut_view_is_given_decides_whether_another_reports` |
| An event policy that prevents or stops a key press keeps a shortcut view from reporting it; the reviewer gave this second priority | The same place receives what every policy reads | `an_event_policy_decides_whether_a_shortcut_view_reports` |
| `focus` and `scroll_to` reply by whether the element their target names is mounted, shown and enabled (`src/runtime/reference_registry.rs`, `src/backends/web/focus_runtime.rs`, `interaction_services.rs`) | One place for each actor's references (section 4, limit 37) | `what_mounts_a_referenced_element_decides_how_a_focus_call_ends`, `what_mounts_a_scroll_target_decides_how_a_scroll_call_ends` |

The reviewer gave the first three rows first priority and noted of the
last that limit 11 excludes browser focus and geometry, so that it could
be judged a limit to restate; whether a condition mounts the target is a
program value, and it is followed. Each of those five tests failed on the
lowering as round 2 read it and passes on the tree as it is, and each
asserts a control case that is `checked`. The reviewer's probes for these rows were run again with the
rebuilt CLI: every rule that had been `passed` is `violated`, and the
control rule of the focus probe still passes. The reviewer had no scroll
probe; the scroll test is this stage's own.

Round 2 also found, and these were changed:

- Four tests asserted a violation with no case that passes, and one
  comment claimed a case its test did not assert. Control cases were added
  to `an_open_dialog_decides_what_host_adapters_report`,
  `what_shows_an_anchor_decides_the_events_of_its_popup` (which now also
  asserts the second popup its comment named),
  `what_shows_a_behavior_scope_decides_the_requests_of_its_behavior` and
  `a_ready_handler_that_fails_decides_the_resource_and_its_children`. The
  added cases passed before and after the fixes of this round.
- The section 4 row for dialogs read as if the element an adapter acts on
  were followed. It now says what the place does not tell apart, and the
  lists of followed refusals in limit 25 and in the LAB-042 registry entry
  were completed.

Round 2 found, and these were not changed: the example-application tests
assert `passed` for some endpoints the program never uses, which shows
only that an unused sink is unreached (the tests say so in a comment), and
`a_rule_of_a_broad_contract_has_the_verdict_it_has_alone` compares four
CRM pairs, not every rule. The reviewer reported no finding in the kernel
or in the part of the analysis it read, and no proof or safety language in
the documents it read.

What neither round examined, by the reviewers' own account. In the
lowering and the runtime: timers and the relative clock, the internals of
the visibility adapter, `on:observe`, the reader and editor adapters and
their links beyond the dialog check, navigation guards, drag, outputs,
slots, render recovery, `focus-on-mount`, `scroll-key`,
`aria-activedescendant`, element references passed as event payloads,
stream accumulation, cache eviction and staleness, action concurrency and
`UIX_BOUNDS`; the scroll adapter, the lowering of a policy's
`invalidates` and the typed check of a resource's argument were read and
not probed, and the freshness keys other than those of data and state
were not checked. In the analysis:
`certifies_within`, `witness`, `reaching`, the later part of `analyse`,
`sites.rs`, most of `vocabulary.rs`, and the contract parser, schema and
records modules. In the tests: the bodies of the freeze tests and the
analysis tests written before IFC-FLOW3's reviews. In the documents:
[contracts](contracts.md), the v1 and freeze documents, the count in
section 3.2 and the measurements of section 9.2. No reviewer had read the
fixes made for round 2, limits 36 and 37, or this record before the
coverage reviews of section 9.6.

Both rounds found rules reported `passed` that should not have been, in
parts of the program the round before had not looked at. Round 1 found
four and its fixes turned up seven more; round 2 found four. That is a
reason to expect that an examination of the areas listed above would find
others. A `passed` rule of this stage means what the head of this
document says it means.

### 9.6 Coverage reviews of 2026-11-14

Four clean-context reviewers, each given one area (the view tree and
page-wide interface behaviour; every way data leaves the page; sources;
expressions, actions and asynchronous runtime behaviour), asked whether the
analysis follows every source, sink and information-flow path of the
programs it checks. They read the tree of IFC-FLOW4 (HEAD `77c95bc` with the
label removal uncommitted), which holds the fixes of section 9.5 and limits
36 and 37 that no reviewer had read before, ran the debug CLI on synthetic programs of their
own and read the emitted runtime. None ran an emitted program, a browser or
a server, and where a finding rests on browser behaviour that behaviour was
read in the web standards. A review is a reading plus the commands the
reviewer ran; it is not a proof. The reports and probe programs are kept
outside the repository. The fixes were made from a work list that took the
decisions below. A second round of four reviewers read those fixes and
searched each area again; it is recorded at the end of this section.

Each row is one finding by the reviewers' identifier (V views, S sinks,
SRC sources, A actions; X-1 is the sources reviewer's report of S1). "Fixed"
means the lowering now follows the dependency, with the test named; the
test asserts the reviewer's shape `violated` and a control case `checked`.

| Finding | What the runtime does | Done | Test |
| --- | --- | --- | --- |
| V-F1 | In `web-legacy` an `<option>` without `value` reports its text as the select's value | Fixed: the text is a value the control offers and is in its payloads (section 4) | `a_legacy_option_without_a_value_offers_its_text` |
| V-F2 | A label's dynamic `for` chooses which control a click activates | Fixed: one label place per actor (section 4, limit 43) | `what_a_label_activates_decides_its_controls` |
| V-F3 | A label without `for` activates its first labelable descendant, which a condition inside it chooses | Fixed: the same place | `what_a_label_activates_decides_its_controls` |
| V-F4 | The drag engine takes key presses and the click after a drag in the capture phase when a drag can begin, which the drag attributes decide | Fixed: drag attributes act as an event policy (section 4); limit 5 corrected | `what_enables_a_drag_decides_the_key_presses_around_it` |
| V-F5 | Focus moved by `focus-on-mount` during a commit makes the runtime report a `focuswithin` exit elsewhere | Fixed: one focus place for the page (section 4, limit 44); owner point 1 | `what_mounts_a_focused_element_decides_where_focus_was_left` |
| V-F6 | An enabled shortcut prevents a matching press on a focused link or button | Fixed: the shortcut place reaches every element event and native link (limit 36); owner point 7 | `an_enabled_shortcut_decides_what_a_key_press_activates` |
| V-F7 | The observation queue of an actor has one ceiling for every observer | Fixed: one queue place per actor (limit 45) | `the_observers_of_an_actor_share_one_queue` |
| V-F8 | (document) Section 4 said other dynamic attributes decide nothing | Corrected: the gating row names what each admitted dynamic attribute decides | None |
| V-N1 | A stopped pointer press does not reach the listener with which a popup closes | Fixed: event policies reach the dialog and popup place (limit 24) | `an_event_policy_decides_whether_a_popup_is_dismissed` |
| S1, X-1 | A `history_watch` with a `fallback` rewrites the location it cannot parse | Fixed: its request reaches `route_publish` (section 4); the frozen basis recorded as wrong (section 9.4); `vocabulary.rs` unchanged; owner point 6 | `a_history_watch_with_a_fallback_publishes_a_route` |
| S2 | The `embed` target leaves fonts to lazy loading, so what renders text decides a font request | Not fixed: the target is not contract-checked; limit 8; owner point 8 | None |
| S3 | The `Referer` of a request carries the published location | Closed outside the lowering for the standalone page and the runtime's requests (a change of 2026-11-14); a mounted target's element requests rely on the host's header, recorded as a trusted assumption (limit 41) | None |
| S4 | (document) `session_info` and preference operations poll an external session in some modes | Recorded: the frozen basis is wrong; the request is selectable (section 9.4); owner point 6 | None |
| S5 | (document) Section 7 listed tested paths as untested | Corrected (section 7) | None |
| S6 | Page retirement and unload decide every later sink | Not followed: limit 42 | None |
| S7 | A resource that failed with `AUTH_REQUIRED` is requested again after renewal | Not followed: limit 40; owner point 5 | None |
| S8 | Browser-owned services: password manager, autofill, spelling service, HTTP cache | Not followed: limit 42 | None |
| SRC-1 | A page-wide counter numbers every editor attachment, and editors report the number | Fixed: one attachment place for the page (section 4, limits 10 and 29); owner point 3 | `what_mounts_an_editor_decides_what_every_editor_reports` |
| SRC-2 | A stream fails past its byte or item budget | Fixed: every part of every item decides the stream's status and data (limit 34) | `what_a_stream_delivers_decides_its_status` |
| SRC-3, A-F5 | A page-wide document ledger refuses a document arrival past its ceilings | Fixed: one ledger place for the page (section 4, limit 39); a refused state write is limit 25; owner point 4 | `the_documents_a_page_holds_decide_how_document_calls_end` |
| SRC-4 | (document) v1 §3 calls timer, clock, visibility and shortcut inputs capability results | Recorded (section 2.1) | None |
| SRC-5 | (document) Limit 1 implied its list of in-page couplings was complete | Limit 1 rewritten | None |
| SRC-6 | Source kinds with no test | Tested | `every_kind_of_input_site_is_followed` |
| SRC-7 | An outcome is typed again with one more node and level than its transport typing | Named in limit 25; not built, not followed | None |
| A-F1 | An `emit` over 64 per run, or with 256 undelivered in the actor, fails the run and drops its outputs | Fixed: an `emit` is a statement that can stop the run; one pending-output place per actor (section 4, limit 45) | `an_emit_can_stop_its_run_and_decides_the_outputs_of_the_actor` |
| A-F2 | `find` over options returns "absent" for an absent element | Fixed: the element decides the result's presence; limit 2 names it | `an_absent_element_decides_whether_find_finds_it` |
| A-F3 | A resource is requested again whenever any field of its argument changes | Fixed: every part of the argument is a control dependency of the whole request; limit 38; owner point 2 | `a_changed_argument_field_decides_the_whole_request` |
| A-F4 | Shared host session state and external request queuing couple authenticated capabilities of the page | Not followed: limit 40 | None |
| A-F6 | (document) Limit 25 named too few unfollowed rejections | Limit 25 enumerates them by class and no longer implies that the rest are followed | None |
| A-F7 | Followed constructs with no test | Tested | `each_expression_form_carries_what_it_reads` |
| None (found while fixing V-F5) | A `focus` call moves focus outside a commit, and a `focuswithin` element it leaves is not told, so it reports differently later | Followed into the same focus place | None (untested) |

Where the fixes go beyond the work list, they only add dependencies: the
observation place also receives what shows each observing element (the
number of observers counts toward the ceiling as their arguments do); the
drag attributes of every element in a role inside a surface act as a
policy of the surface (a keyboard drag takes keys anywhere in the
surface), and in `web-legacy` the `aria-label` of a role counts; the focus
place also receives `autofocus`, `focus-fallback` and `focus` calls; the
document ledger also receives action parameters, requests, editor places,
drag interactions and shared store fields of a document type, and also
reaches the ports of a capability whose argument holds a document; and
drag attributes also reach the shortcut place and the dialog place, as
event policies do.

How the tests were checked. Each new test was run with only its own fix
switched off, by a temporary switch in `lower.rs` that was removed
afterwards: each test failed, and every other test of the file passed. The
editor test is the exception. It fails only with both the attachment place
and the document ledger switched off: the second editor's request holds a
document, so it also reaches the ledger, and through it the first editor's
load and mount. So that test does not show the attachment place alone; the
change of `a_command_reaches_the_editor_it_names_and_no_other` below does.

Verdicts of existing tests that changed, and why. Each cause was found by
switching fixes off one at a time.

- `a_command_reaches_the_editor_it_names_and_no_other`: `link_again` and
  `main_again` passed and are violated by control, through the attachment
  place alone. The first editor is mounted while `current` holds a
  document, its own change events write `current`, and the number the page
  gives the second editor depends on how often the first was mounted.
  `side_exported` passed and is violated by control, through the document
  ledger alone. The assertions and the test's comment were updated; the
  told-apart editors still keep a command's value out of the other editor,
  which the test's dependency kinds show.
- Document editor + toolbar rule regression: the
  loaded record's `source` passed against every sink and is now violated by
  control against seven of them (section 9.2), through the document ledger
  alone; `source` is a `doc_text`, whose bytes the ledger counts. The
  assertion for `opened`, which still reaches nothing, is kept.
- `reader_contract_forbids_a_loaded_document_reaching_the_reader`
  (`tests/uix_document_reader.rs`) and
  `editor_contract_forbids_a_loaded_document_reaching_the_editor`
  (`tests/uix_editor.rs`): the counter-case, whose load handler no longer
  stores the loaded document, passed and is violated by control, through
  the document ledger alone. The rule of the main case is still a value
  dependency, so each test still shows that the value comes through the
  handler's store.
- `content_contract_forbids_typed_and_loaded_source_reaching_the_parse_service`
  (`tests/uix_content.rs`): in the counter-case where the named textarea
  edits the exported text, the typed text passed and is violated by
  control, through the document ledger alone: the exported text is a
  document text the page retains, and the load handler still stores what
  the load call returns into the parse argument. The other two
  counter-cases are as before.
- The measuring test's tallies for the report editor changed (section 9.2).
- No other verdict changed in the targets run: every other test of
  `tests/flow_contract_analysis.rs`, `tests/flow_contract_apps.rs` (the CRM
  test included), `tests/flow_enforcement.rs`,
  `tests/flow_enforcement_services.rs`, `tests/uix_focus_flows.rs`,
  `tests/uix_modal_flows.rs`, the unit tests of
  `src/flow_contract`, and the other targets that check a contract
  (among them `tests/flow_contract_freeze.rs`, `tests/uix_events.rs`,
  `tests/uix_outputs.rs`, `tests/uix_combobox.rs`, `tests/uix_defaults.rs`,
  `tests/uix_recovery.rs`, `tests/uix_slots.rs`, `tests/dialogs.rs`,
  `tests/navigation.rs` and the `p*` example tests).

Owner points:

1. Spec §4 excludes "implicit" browser focus. Focus that the program directs
   (`focus-on-mount`, `autofocus`, `focus-fallback`, a `focus` call) is
   followed into `focuswithin` handlers here (limit 44). Whether the owner
   wants it followed, or excluded by name, is open.
2. Every part of a resource's argument now decides its whole request
   (limit 38), which gives up field precision between the fields of one
   resource argument.
3. The request to a `document_editor` capability reaches the attachment
   place although, by the runtime read, an argument change updates an
   editor in place; it decides the count only through a rejected render
   and a reload the person asks for (limits 26 and 29). It costs the
   told-apart precision of the two-editor test.
4. The document ledger takes every part of each value that can hold a
   document, where the runtime counts only documents, document texts and
   their holders; it takes a record or union it cannot resolve to hold one;
   and it is one place for the page rather than one per actor and one for
   the page, since a place per actor would add no dependency (limit 39).
   Narrowing it to the document-typed parts of each value would be more
   precise and was not done.
5. Shared host session state and external request queuing are not followed (limit 40).
6. Two positions of the frozen dispositions have a wrong basis (section
   9.4): `history_watch` with a fallback, and external session polling of
   `session_info` and the preference adapters. The frozen text and
   `vocabulary.rs` are unchanged.
7. The shortcut place now reaches every element event and every native
   link of the page (limit 36), which is coarse.
8. The `embed` target would need a font preload or a followed dependency
   before a contract could be checked against it (limit 8).

No emitted file changed: the lowering is read only by the contract check,
which emits nothing (section 1). The runtime behind every row above was read
in the emitted code and not run.

#### Second round

Four more clean-context reviewers, one for each area, read the tree with
the fixes above, ran the debug CLI on synthetic programs, read the emitted
runtime, and ran some of the built test binaries; none ran an emitted
program, a browser or a server. They confirmed that every first-round fix
closes the shape it was written for and that none removes a dependency,
and found what follows. **This was the last review round: the fixes below
have not been reviewed by anyone.**

| Finding | What the runtime does | Done | Test |
| --- | --- | --- | --- |
| N1 | The wire transport refuses to send a statement call because of what one argument field holds | Not fixed: limit 25, by the decision of 2026-11-11; limit 38 corrected; owner point 9 | None |
| N2 | An actor's reference budget, released only with the actor, refuses a new reference past 50,000 or 2 MiB of keys | Fixed: one budget place per actor (section 4, limit 48); a read neither keyed nor owned is limit 25 | `a_keyed_reference_read_can_spend_the_reference_budget` |
| N3 | A resource command runs a cached result's `ready` handler inside the commanding run, whose write stops the run | Fixed: freshness after `refresh`, resource commands and `invalidate` (section 4) | `a_resource_command_can_run_a_ready_handler_that_stops_the_run` |
| D1 | (document) Limit 25 named too few rejections | Limit 25 extended | None |
| D2 | An external binding without a session host retires the page on one `AUTH_REQUIRED` arrival | Not followed: limit 40 | None |
| D3 | (document) The freshness row said the guard acts only after an await | Corrected (section 4) | None |
| V2-F1 | A label whose `for` names an unmounted element activates its first labelable descendant | Fixed: the references place reaches the label place (section 4, limit 43) | `a_label_for_an_unmounted_element_activates_its_own_control` |
| V2-F2 | A component instance's `ref:` alias, evaluated on every render, decides which element a reference names | Fixed: aliases reach the references and label places and the payloads around the instance (section 4) | `an_alias_on_a_component_instance_decides_what_a_reference_names` |
| V2-F3 | A host view inside a label decides what the label activates, and its reports depend on the label | Fixed: its request reaches the label place, and the label place reaches every host-view report (section 4) | `a_host_view_inside_a_label_decides_and_reports_what_the_label_activates` |
| V2-F4, R2-S2 | An enabled shortcut prevents a press on a document reader's link | Fixed: the shortcut place reaches the reader's navigation requests and every host-view report (limit 36) | `an_enabled_shortcut_decides_document_links_and_host_view_reports` |
| V2-F5, X2-1 | Program-directed focus decides which element the next key presses and typed text reach, and whether a shortcut view sees them | Fixed: the focus place reaches key events, `input` and `change`, bound controls and shortcut reports, in both profiles (section 4, limit 44); owner point 1 | `program_directed_focus_decides_where_key_presses_go` |
| V2-F6 | Validation focus moves focus without telling the `focuswithin` element it leaves | Fixed: what decides a form's validity reaches the focus place; limit 44's reason corrected | `what_decides_validation_decides_where_focus_goes` |
| V2-F7 | A delivered `pointerdown` captures the pointer, so what decides it decides where a release goes | Fixed: one pointer place for the page (section 4, limit 47); limit 5 corrected | `a_captured_pointer_decides_which_element_a_release_reaches` |
| V2-N1(a) | (document) The focus row said author `focus` handlers never receive moved focus | Corrected: a keyboard drop's return of focus does deliver one, not followed | None |
| V2-N1(b) | A dynamic `class` that hides the focused element moves focus | Not followed: limit 37 | None |
| V2-N1(c), R2-S3 | Program-directed scrolling decides lazy image requests and `visibility` reports | Fixed: one scroll place for the page (section 4, limit 46); `scroll-key` restoration is limit 11; owner point 10. On 2026-11-15 the image part was decided the other way (section 9.7): the scroll place no longer reaches `asset_request` | `program_directed_scrolling_decides_what_a_visibility_view_reports`; until 2026-11-15 `program_directed_scrolling_decides_lazy_images_and_visibility` (section 9.7) |
| V2-N1(d) | Transient user activation is browser state shared by the page | Not followed: limit 1 | None |
| V2-N1(e) | A pointer drag captures the pointer on its source | Not followed: limit 24 | None |
| SRC2-1 | The document ledger refuses typed text into a control bound to a document text | Fixed: the ledger reaches such a control's state and payload (section 4, limit 39) | `the_document_ledger_decides_whether_typed_text_is_stored` |
| SRC2-2 | An editor reports a ledger refusal of its snapshot as an event | Fixed: the ledger is in every editor's payload; limit 39 corrected | None: no program was found where nothing else connects the ledger to an editor's events, so no test fails without this edge |
| R2-S1 | Retiring the page deletes every preference key the page wrote or read | Fixed: every `session_end` and `preference_read` request reaches `preference_store` (section 4); limit 42 corrected; frozen bases recorded as incomplete (section 9.4) | `retiring_the_page_decides_what_it_leaves_in_preference_storage` |
| R2-S4 | (document) Limit 8 named `embed` alone as leaving fonts to lazy loading | Corrected in limit 8 and `docs/flow-path-inventory.md` K09 | None |
| R2-S5 | (document) Limit 41 named only element requests | Corrected: mounted navigations and the legacy fragment routes | None |
| R2-S6 | The referrer change had no test | Tested | `standalone_and_static_pages_send_no_referrer` (`tests/compiler.rs`) |
| R2-S7 | An enabled shortcut can cancel a browser command key; the browser-service list was not complete | Not followed: limits 36 and 42 | None |

Two decisions beyond the work list, both narrower than following
everything and both adding only dependencies relative to the first round:

- In `web-legacy` a form is taken to move validation focus only when one
  of its controls has an input type that checks its text. The legacy
  runtime leaves validation to the browser (it sets `noValidate` only in
  `web-uix-1`), the browser finds a control invalid only through a
  constraint, and the legacy profile admits no constraint attribute. Taking
  every legacy form instead made the studio example's control cases in
  `tests/compiler.rs` and `tests/flow_enforcement.rs` violated by control,
  through a form whose textarea can never be invalid; with the narrowing
  they pass as before. The test asserts both sides.
- A `cancel` is not treated as flushing resources: by the runtime read it
  does not.

Where the fixes go beyond the work list, they only add dependencies: the
form's payload also reaches the scroll place (the runtime focuses the
first invalid control with scrolling); an `<img>` with a dynamic `loading`
attribute counts as lazy (no longer: lazy images do not create the scroll
place since section 9.7); every host view's report, not only those of
views with focusable content, depends on the shortcut place; and the
reference budget also takes reads of references a component instance
owns.

How the tests were checked. Each new test was run with only its own fix
switched off, by temporary switches in `lower.rs` that were removed
afterwards. Each test then failed and every other test of the file
passed, except that SRC2-2 has no test. For the tests with two or more
parts, the switches were split: each part of the label test (the view's
request into the label; the label into the view's report), of the
shortcut test (the reader's links; a host view's report), of the
scrolling test (the lazy image; the `visibility` view) and of the focus
test (key presses after `focus-on-mount`; the shortcut report) failed
with its own switch off. The narrowing for `web-legacy` forms was checked
the same way: with every form taken to move focus, the legacy form
without a constraint is violated. Not shown separately, because an
earlier assertion of the same test failed first: the `focus` call part of
the focus test, the `web-legacy` runs of the focus and pointer tests, the
preference-read part of the retirement test and the `email` part of the
validation test. In the first switch-off run of the label test, its second
part also passed with its own switch off, because the view's handler and
another handler sent to the same sink; the test was changed to give the
view's handler its own sink, and the part then failed with its switch off.
The same happened to the reader part of the shortcut test, where other
buttons of the repository's reader example changed the shown document;
that part was rebuilt on the example's declarations with an actor that
holds only the reader, the shortcut view and the site.

Verdicts of existing tests that changed in the second round, and why,
each found by switching fixes off:

- `content_contract_forbids_typed_and_loaded_source_reaching_the_parse_service`
  (`tests/uix_content.rs`): in the counter-case where the load handler
  stores nothing, the loaded source passed and is violated by control,
  through the document ledger into the textarea bound to the stored source,
  a document text (SRC2-1). The assertion was updated.
- The CRM broad contract of the measuring test: one rule more is violated,
  from the whole result of `session_end` to `preference_store` (R2-S1;
  section 9.2), found by running the contract with the lowering before and
  after the second round.
- No other verdict changed in the targets run: every other test of the
  targets named in the first round, of `tests/compiler.rs` and
  `tests/flow_enforcement.rs` (after the narrowing above), and of the other
  contract-using targets. Four tests of three of those targets fail in
  this tree for reasons that involve no contract (`uix_asset_rendering`,
  `uix_reference_source`, `uix_selection`); they failed the same way in
  the first round and are not changed by this work.

Owner points added by the second round:

9. N1: whether to follow the transport refusals of statement calls as
   resource requests now are (every part of the argument a control
   dependency of the whole request), giving up field precision there too.
10. Program-directed scrolling is followed into lazy image requests and
    `visibility` reports (limit 46), as program-directed focus is; spec §4
    excludes "implicit" geometry. Decided on 2026-11-15 for image requests
    (section 9.7): scrolling no longer reaches `asset_request`. Still open
    for `visibility` reports.
11. Program-directed focus is now followed into the person's later key
    presses and typed text, and into every bound control and `input` and
    `change` handler of the page (limit 44), which is coarse.
12. D2 and the retirements of limit 40: an external binding without a
    session host retires the page on one `AUTH_REQUIRED` arrival, and every
    retirement deletes preferences; only `session_end` and `preference_read`
    requests are followed into `preference_store`.
13. The `web-legacy` validation-focus narrowing above.

No emitted file changed in the second round either:
`provider_catalog::legacy_artifact_baseline`, which pins the emitted
legacy artifacts, passes on the tree as it is.

### 9.7 Owner decision of 2026-11-15: an asset request is its possibility

The owner decided what `asset_request` stands for, in two statements:
"the sink is the possible presence of an asset request at all within the
actor. We should not have to trace whether the user actually scrolls to
reveal an asset. The possible presence is enough to trigger an edge in the
graph", and "We should treat lazy loads as a risk equivalent to default
loads".

What changed in the lowering (`src/flow_contract/lower.rs`):

- What chooses an asset and what shows its element reach `asset_request`
  whether the image loads at once or lazily. This edge was already there
  for both; the change removes only what the second round added for lazy
  images. Conditions, selection, rows and the gating attributes of section
  4 are in what shows an element.
- The second round's edge from the program-directed scroll place to
  `asset_request` (R2-S3, V2-N1(c)) is removed, and an `<img>` with a
  `loading` attribute no longer creates the scroll place. The place
  remains where some actor shows a `visibility` view, and reaches what
  every `visibility` view reports as before.

Verdicts: a rule to `asset_request` from a value that decides only where
the program scrolls now passes where the page has a lazy image; before, it
was violated by control. No other verdict changed in the targets run.

Tests: `program_directed_scrolling_decides_lazy_images_and_visibility` in
`tests/flow_contract_coverage.rs` is replaced by two tests.
`a_lazy_image_is_requested_whenever_it_is_shown` asserts, with and without
`loading="lazy"`, that a scroll target decided by a site passes against
`asset_request`, and that a site deciding whether the image is shown is
violated by control. `program_directed_scrolling_decides_what_a_visibility_view_reports`
keeps the `visibility` part unchanged.

What this leaves out is limit 46: in the browser a lazy image is requested
only when it comes near the viewport, so where the program or the person
scrolls, `scroll-key` restoration and a class that hides the image decide
whether and when the request is made. A `passed` rule to `asset_request`
does not say that the asset server cannot learn where the page was
scrolled. In the [path inventory](flow-path-inventory.md) this settles, for
the request, the parts of K08 and U20 that scrolling and restoration
decide. A class that hides an image (U13, U14) is not an asset gap for the
same reason; it remains one for interactions. A drag preview copies the
source's content (`safeDragClone`, `src/backends/web/drag/presentation.rs`),
so it can show only assets the actor already shows; that is no asset gap
either, and was not traced further. Fonts are not covered by this
decision: a font is requested when text in its family is laid out, and on
the provider-neutral targets that depends on which text is shown (limit 8,
K09, F15).

Run on 2026-11-15, debug build, one Windows workstation: the library's
unit tests and `tests/compiler.rs`, `flow_contract_analysis`,
`flow_contract_apps`, `flow_contract_coverage`, `flow_contract_freeze`,
`flow_enforcement`, `flow_enforcement_services`, `uix_asset_rendering`,
`uix_content`, `uix_focus_flows`, `uix_modal_flows` and
`provider_catalog::legacy_artifact_baseline` pass; `cargo fmt --check` is
clean and Clippy reports only the three findings already present at
`77c95bc`. The change was not reviewed in a clean context. No emitted file
changed. The real-browser cases were not run.

### Opt-in control refusal observations

Input/textarea on:invalid is an explicit typed interaction, rather than an
unreported builtin exception. Its control dependency includes its native input
site, current model, enclosing bound state root and form baseline/draft where
applicable. Payload-bearing focus/blur handlers suppressed while that control
is invalid also consume those dependencies. This conservative C1 lowering does
not model generic resource exhaustion, exception timing or all browser failures;
limits 25 and 26 continue to apply to those excluded paths.

## Dynamic-anchor lowering (C1 extension)

IR 50/51 adds view-only anchors without changing the transfer algebra or checked
kernels. New actor-local target places project document/revision and decoration
key/range/membership. Reference mounting, target expressions, desired-open state,
semantic owner visibility and shared Layers decide popover/loss delivery. The
constant `anchorlost` payload does not read descendant values or native bubbling
policies. F6 target eligibility (including conditional/disabled/tabindex controls),
reader keyboard-stop eligibility, current Focus and Layers feed Focus, Selection
and Keys. Multiple hosts/references within an actor share conservative places.

Pure geometry remains excluded by limits 11/37, including clipping, movement and
occlusion; no keyframe-specific global dependency is restored. Existing whole
request/document-ledger and control propagation can still report paint-dependent
paths through other modelled effects. Popover-count/cycle preflight rejection is a
runtime rejection under limits 25/26. This is C1 test evidence, not a refinement or
noninterference proof. See anchored-popovers.md for validation
and the pending editor-only Selection extension.

Editor-only selection anchors also activate Selection tracking. Their target place
conservatively receives held editor state, commands, attachment/ledger dependencies
and mount conditions, plus shared native Selection as control. Different editor
instances in one actor share that target place, losing precision. Implicit F6 return
and retained-selection restoration participate in the existing Focus/Selection/Keys
effects. Geometry remains excluded; the public editor event/value ABI is unchanged.

### Local CSS graphics and touch policy (2026-11-24)

For programs using touch-action, selector-relevant dynamic attributes and
conditional/sibling membership feed the shared Layout place, as do whole opaque
host inputs (including tag-only selectors). Layout reaches native interactions.
This is conservative across selector values, media, cascade and actors, but does
not add unrelated rendered text. Touch selectors depending on browser state are
rejected. No contract means no flow-rule checking, as before.

SVG fill/stroke/width can change painted-area hit testing. Along with origins,
reference boxes, static transforms and keyframes, these geometric effects remain
excluded by limit 11, just like existing SVG paint attributes. Local gradients
introduce no resource request. See CSS graphics for the bounded
grammar and C1 evidence; no new transfer operation or proof claim is introduced.

### Tier 1–3 type conversions (C1 extension, IR 58/59)

All Tier 1–3 type conversions (`$parse_number`, `$parse_bool`, `$to_number`,
`$exact_number`, `$approx_number`, `$from_number:*`, `$conv_int:*`,
`$int_to_dec:*`, `$widen_dec:*`, `$dec_from_number:*`, `$dec_rescale:*`,
`$int_from_dec:*`, `$parse_int:*`, `$parse_dec:*`, `$parse_dec_rounded:*`,
`$to_fixed`, `format_number`, `$try_text`, `$epoch_ms`, `$from_epoch_ms:*`,
`$date_utc:*`, `$date_zone:*`, `$instant_utc:*`, `$instant_zone:*`,
`$date_parts`, `$date_from_parts:*`, `$parse_radix:*`, `$format_radix`,
`$code_point_at`, `$from_code_point`, `$decode_json`, `$encode_json:*`, and
`trunc`) lower through `ExprKind::Call` in `src/flow_contract/lower.rs` with
`Step::Flatten` across every argument, and never `Step::Wrap(variant("some"))`.

Because `Step::Flatten` clears the path (`path = []`) on the result place, every
argument's data dependencies survive across:

- direct and lossy/projection conversions (such as `approx_number`, `trunc`,
  `to_fixed`, `epoch_ms`, `date_parts`, and `format_radix`),
- cross-field JSON encoding and decoding (`Json::encode` / `decode_json::<T>`),
  where any field of an encoded record or any byte of a decoded JSON scalar
  reaches every field of the output,
- secondary parameters (rounding mode, radix, time zone, fraction digits, code
  point index), and
- `Step::Whole` option-presence and validity checks (`has_value(...)` and
  `match` on `option<T>`), preventing malformed-input presence/absence channels
  from acting as declassification holes.

Fallible Tier 1–3 conversions—including both `Date::from_instant(ts, zone) -> option<Date>`
and `Instant::from_date(d, zone) -> option<Instant>`—return `option<T>` so
parse, range, precision, calendar-overflow (fixed-offset `"utc"` / `[+-]HH:MM`
year `0000`/`10000` outside `0001..=9999`), pinned IANA transition-window
(`1900-01-01..2101-01-01`), DST-gap, size-bound (`try_text`), and JSON-schema
failures remain ordinary values inside the modelled flow graph rather than
unmodelled action aborts. `format_number` option and input validation shares
the existing UIX-13 formatting refusal surface under limits 25 and 26. No new
transfer operation or formal proof/noninterference claim is introduced (C1 test
evidence only).
