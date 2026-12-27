# A tour of the language

[Guide index](README.md) · Previous: [Hello World](hello-world.md) · [Detailed language model](language.md)

Wodget lets you describe interactive pages with familiar elements and CSS,
typed values and explicit effects. It is intended for tables, forms, chat, maps,
charts and other interfaces. The application language does not expose arbitrary
JavaScript, DOM nodes, network URLs or a general-purpose plugin loader.

The purpose is to let developers and agents change presentation and pure logic
freely within an approved effect contract. A new external destination or read of
another compartment should require a visible policy decision.

The snippets below are **fragments in the stated context**. Complete apps also
need enclosing declarations, referenced types and independent policies. Start from
the linked runnable examples rather than treating each fragment as a standalone file.

## 1. Values are typed

Use `text`, `number`, `bool`, `list<T>` and `option<T>` for common values. Named
records, tagged unions and exact scalar types describe richer data. There is no
author-visible `any` or unchecked text-to-number cast.

For example, these app/module declarations describe a row and a pure helper:

```wodget
record Person { id: text; name: text; }
fn title(person: Person) -> text = "Person: " + person.name;
```

An actor can own a list and an optional selection:

```wodget
state people: list<Person> = [];
state selected: option<Person> = null;
derive names: list<text> = map(people, person => title(person));
derive summary: text = join(names, "\n");
derive total: number = fold(names, 0, (n, name) => n + length(name));
```

`fold` combines a list left to right, returning the initial value for an empty
list. The initial value sets the accumulator type; each step must fit it. Its
two callback names are distinct lexical bindings, cannot shadow lexical values,
and are visible only in the body. An untyped empty-list initial value needs a
typed parameter, state or function result. `join` combines a list of plain or
named text with a plain text separator, keeps the element type and returns empty
text for an empty list. Both accept at most 1,000 items; one outermost fold and
its nested folds share 100,000 body evaluations. Value and work overflow reject,
never truncate.

Records have declared fields and nominal identities. `option<T>` represents absence;
it is different from omitting a field in `patch<T>`. Use named decimal/integer
types for money and large exact values rather than binary floating-point `number`.
Tagged unions require exhaustive matching through named arms or one last `_`
default. `_` is reserved and cannot be a declared variant; every match requires
at least one named arm. `_(e)` binds only when all uncovered variants carry one
identical payload type. A bare default after complete named coverage emits
`MATCH_UNREACHABLE` but still compiles; an empty covered set cannot infer a bound
payload type. These rules also apply to options, snapshots, outcomes and provider
results in both match forms; expression arm result types must agree. See the
[full matching rules](language.md#2-strong-types-and-bounded-values).
Functions are pure and receive values
explicitly; they do not acquire an actor's capabilities implicitly.

### Converting between primitives and named scalars

Provider contracts frequently use named scalars (`Int32`, `Int64`, `Money`,
`NoteBody`, `Day`, `Moment`, `Payload`) alongside native `number`, `text`, and
`bool`. Conversions are explicit, deterministic, and fail closed through
`option<T>` when a value cannot be represented safely:

```wodget
type Int32 = integer { bits: 32; signed: true; };
type Int64 = integer { bits: 64; signed: true; };
type Money = decimal { precision: 18; scale: 2; };
type NoteBody = text { max_utf8_bytes: 16384; };
type Day = date;
type Moment = instant;
type Payload = json;
record Entry { id: Int32; amount: Money; }

// Inside an actor with state i32: Int32, i64: Int64, n: number,
// raw: text, note: NoteBody, ts: Moment, payload: Payload, z: Zone:
derive qty: number = number(i32);                         // infallible (<= 32-bit int)
derive exact_id: option<number> = exact_number(i64);      // exact iff |n| <= 2^53 - 1
derive approx_id: number = approx_number(i64);            // explicit IEEE-754 rounding
derive price: option<Money> = Money::from_number(n, Rounding::literal("half_even"));
derive parsed_qty: option<Int32> = Int32::parse(raw);     // lenient whitespace/sign/zeros
derive parsed_amt: option<Money> = Money::parse(raw);     // rejects excess fraction digits
derive preview: option<text> = try_text(note);            // null if > 4096 UTF-8 bytes
derive ms: number = epoch_ms(ts);                         // Unix epoch milliseconds
derive rebuilt: option<Moment> = Moment::from_epoch_ms(ms);
derive utc_day: Day = Day::from_instant_utc(ts);
derive local_day: option<Day> = Day::from_instant(ts, z); // fixed offsets 0001..=9999; IANA 1900..2101
derive local_ts: option<Moment> = Moment::from_date(utc_day, z);
derive parts: DateParts = date_parts(utc_day);            // { year, month, day, weekday }
derive hex: option<text> = format_radix(i32, 16);         // bases 2, 8, 10, 16
derive cp: option<number> = code_point_at(raw, 0);        // Unicode scalar value
derive decoded: option<Entry> = decode_json::<Entry>(payload);
```

Narrowing or rescaling a decimal (`Money::rescale`), rounding human input
(`Money::parse_rounded`), and converting decimals to integers
(`Int32::from_decimal`) all require an explicit `Rounding` mode (`half_even`,
`half_up`, `down`, or `exact`). Both zone-aware conversions
(`Day::from_instant` and `Moment::from_date`) return `option<T>`: fixed offsets
(`"utc"` and `[+-]HH:MM`) cover the full `0001..=9999` calendar range
(returning `null` on year `0000`/`10000` overflow), while IANA policy zones
operate over the pinned `1900-01-01..2101-01-01` transition window (returning
`null` outside that window or on DST midnight gaps). `decode_json::<T>` and
`Payload::encode` admit only the **JSON-wire subset** (excluding `Zone`,
`CurrencyCode`, `Document`/`DocText`/`DocumentValue`, handles/forms/outcomes,
and top-level `option<T>` on `decode_json`). See
[Explicit type conversions](language.md#explicit-type-conversions-tiers-13) for
every signature and fallback precedence rule.

## 2. Actors own authority; components reuse UI

An **actor** owns state, resources, actions and a view. Its `reads` and `uses`
declarations request access that policy must approve. It is not a user account.
Authentication remains a host/server concern.

A **component** belongs to its enclosing actor. It can have typed props, local
state, output events and slots, but it does not create a new authority principal.
For example, an app or library can declare:

```wodget
component CountButton {
  prop label: text;
  event add: number;
  view {
    <button on:click={add(1)}>{label}</button>
  }
}
```

An actor with `count` state connects the output to an owned action:

```wodget
action increase(amount: number) { set count = count + amount; }
view {
  <CountButton label="Add one" on:add={increase(event)}></CountButton>
}
```

The event carries a typed number, not a browser Event. A component with local state
has one independent state instance per mounted use. Slots let callers provide
content. See the [component library example](../../examples/modules/app.wodget) for
imports, typed events and instance lifetime in a complete program.

### Composing a library component

The modules in [`libraries/ui`](../../libraries/ui) supply headless, controlled
components: tabs, menus, listboxes, notices and more. Controlled means the caller
owns the value. The component receives it as a prop, reports what the user did as
a typed event, and changes nothing by itself. This is the
[tabs demo](../../examples/components/tabs.wodget):

```wodget demo=tabs
<Tabs
  types={text}
  items={items}
  selected={selected}
  label="Record sections"
  orientation={if vertical then TabsOrientation::literal("vertical") else TabsOrientation::literal("horizontal")}
  activation={if automatic then TabsActivation::literal("automatic") else TabsActivation::literal("manual")}
  on:changed={choose(event)}
  on:focus_requested={forward(event)}
>
  <fill name="panel" let:value="tab" let:active="active">
    <p>The {tab.label} panel. Arrow keys move between tabs and skip the disabled one.</p>
  </fill>
</Tabs>
```

`types={text}` chooses the key type of this generic component. `orientation` and
`activation` are ordinary expressions over the demo's own state, so its checkboxes
reconfigure the tabs while you use them. `on:changed` delivers the newly selected
key as `option<text>`, and the `choose` action decides what to do with it. The
`fill` supplies each panel, and `let:value` binds the current tab inside that fill
only.

Tabs never moves focus itself. When the arrow keys change the active tab, it emits
`focus_requested` with an element reference. The demo forwards the event, and the
actor that hosts it calls a `focus_input` capability, which its policy grants
through the browser `focus` adapter. Moving focus is an effect, so it is approved
like any other. These components use the `web-uix-1` profile (section 7).

## 3. Views describe state

Use native elements and typed expressions: `<p>{message}</p>`,
`<input bind:value={query}>`, and `<button on:click={save()}>Save</button>`.
`bind:checked` handles Boolean control state. Bound state must be mutable and
type-compatible; a derived value cannot be a binding target.

Conditional and keyed templates compose. In an actor with `people`, `query` and a
compatible `choose` action:

```wodget
view {
  {#if length(query) >= 2}
    {#each people as person key person.id}
      <button on:click={choose(person)}>{person.name}</button>
    {/each}
  {:else}
    <p>Enter at least two characters.</p>
  {/if}
}
```

Keys identify stable rows across reordering; duplicate keys reject. Removing a
conditional/keyed scope disposes its owned work. Text interpolation creates text,
not raw HTML. Void elements such as `input` end with `>`; close other elements
explicitly. Write CSS in `style { ... }` blocks using the supported selector and
property subset. Browser support for an HTML/CSS feature does not by itself mean
the language admits it.

### Lists that change

Collections are ordinary typed state. Actions add and remove records, and keyed
templates update only the rows that changed. The
[notices demo](../../examples/components/notices.wodget) builds each notice with a
pure function, `entry`, and appends it:

```wodget demo=notices
action add_archived() {
  set sequence = sequence + 1;
  set items = append(items, entry(NoticeKind::literal("info"), "n" + text(sequence), "Record archived", NoticeAction<text> {
    label: "Undo",
    intent: "undo archive"
  }));
}
```

`Notices` renders the list keyed by each notice's identity and reports
`dismissed`, `action_requested` and `dropped` events; the demo removes a
dismissed notice with `filter`. It shows at most `max_visible` notices. Beyond
that it reports the oldest non-error notices through `dropped` rather than hiding
them silently, and keeps error notices waiting. Add a few to see it.

## 4. Capabilities make effects explicit

Local `set` updates need no external capability. A write to a shared store names
an approved capability. At app scope, for example:

```wodget
data board { message: text = "Ready"; }
capability publish writes board.message;
```

An actor requests `uses publish;`, and an action can perform
`invoke publish("Ready to share");`. A different actor requests `reads board;`
to display the result. Both requests still need policy grants. Shared `data` is
host state, not a declaration that creates a database table.

Source and policy carry no flow label. A separate flow contract selects sources
(a named input site or a capability result), sinks (a capability argument or a
host effect) and the edges between them that are forbidden. When you supply one,
the compiler follows data **and control** dependencies from each source: renaming
or transforming a value does not remove the dependency, and a condition on the
source that decides whether a fixed write happens is a control dependency.
Without a contract no flow rule is checked. The [notebook tutorial](tutorial.md)
demonstrates a contract the program passes and edits that violate it.

## 5. Resources manage external data

Queries, mutations and streams have typed contracts. These are app declarations
from the [portable notes example](../../examples/provider-neutral/app.wodget):

```wodget
capability list_notes query(text) -> list<Note>;
capability save_note mutation(SaveInput) -> Note;
capability events stream(text) -> text;
```

Within its authorized actor, a query resource follows its input:

```wodget
resource rows: list<Note> = list_notes(filter);
derive items: list<Note> = value_or(rows.data, []);
action reload() { refresh rows; }
```

Resources expose optional data, loading/error state and typed snapshots. Input
changes retire old generations so stale replies cannot replace current results.
Streams deliver typed items under subscription lifetimes. Reusable query
definitions, bounded caches and cursor pagination build on the same model.

Mutations usually belong in actions. `await settled result = save_note(...)`
produces `Returned`, `Failed`, `Unknown` or `Cancelled`. A returned domain result
may itself contain success, conflict or refusal variants. **Unknown means a
mutation may have happened:** cancellation is not rollback, and an automatic
retry may duplicate it. See [actions and outcomes](language.md#7-actions-make-effects-explicit).

## 6. Modules organize source without granting access

A library file starts with `module { ... }` and exports reusable declarations.
The [tutorial's panel module](../../examples/developer-guide/ui/panel.wodget) exports
a component. Its app imports it using:

```wodget
import { Panel } from "./ui/panel.wodget";
```

Imports are resolved at compile time within the selected source root. Libraries
can contain types, functions, components, behaviors, styles and reusable queries;
they do not install an actor or grant a capability just by being imported.
Imported nominal types retain their defining identity across aliases/re-exports.

## 7. Choose the profile and provider path deliberately

The default `web-uix-1` profile enables the implemented UIX feature family,
including actor/component-scoped CSS, typed ARIA attributes, explicit generic
composition, and richer controls/content, as well as Hello World and the
shared-data tutorial. Pass `--target-profile=web-legacy` as an explicit
backwards-compatibility opt-out for legacy sources. Consult
[the release ledger](../releases/README.md) before using a particular advanced
feature. Neither profile is the proposed strict AM/CB profile.

For independently supplied services, the primary WebAssembly target
(`--target=wasm providers-compile`) supports dual injected capabilities without
loading SES (`ses.js`): digest-pinned, import-checked WebAssembly capabilities
(`Trust::ConfinedWasm`) and host-trusted JavaScript capabilities
(`Trust::TrustedHost`), both mediated by the Verus-verified
`fetch_broker_wasm.wasm` broker (see [the WebAssembly target reference](../wasm-target.md)).
For legacy JavaScript + SES hosts, the experimental provider-neutral path (ABI
`pn2`) continues to support **runtime injection** and **compile-time bundling**.
In both paths, operation schemas and independent policy are checked before any
implementation is installed. Delivery is separate from trust: bundled or
injected JavaScript code is not automatically confined, and trusted runtime code
remains part of the host's trusted implementation.

Start with the [portable provider example](../../examples/provider-neutral/README.md),
then the [build contract](../provider-neutral-building.md). It runs with a local
Rust service. A real server still enforces authorization.

## 8. Build richer interactions from library components

These patterns combine the pieces above. Every snippet is an excerpt of a demo in
[`examples/components`](../../examples/components), and the site runs that demo
below it.

**Filter as the user types.** The combobox reports each edit as `query_changed`.
The caller stores the query and passes a filtered list back in. `prefix_options`
is a pure library function, so filtering needs no effect. `loading` and `error`
are plain props, so the caller can show progress or failure from any state it
owns:

```wodget demo=combobox
<Combobox
  types={text}
  items={prefix_options::<text>(items, query)}
  selected={selected}
  query={query}
  label="Fruit"
  loading={loading}
  error={if failing then "Search failed. Try again." else null}
  allow_free_text={true}
  on:query_changed={edit(event)}
  on:chosen={choose(event)}
  on:cleared={clear()}
  on:free_text_committed={commit(event)}
></Combobox>
```

Typing never selects an option; choosing one does, and with `allow_free_text` the
caller also receives text that matches no option.

**Validate with a pure function.** A form field shows whatever error its caller
passes. The [form demo](../../examples/components/form-field.wodget) computes the
error from its own state with a module function and passes
`error={name_error(touched, name)}`:

```wodget demo=form-field
fn name_error(touched: bool, name: text) -> option<text> = if touched && length(trim(name)) == 0 then "Enter a name" else null;
```

Validation stays a typed computation over state. Nothing reads the DOM, and the
error appears only after the field has been touched or Save is pressed.

**Accept typed requests, not raw events.** With multiple selection on, holding
Shift with the arrow keys asks the listbox to extend the range. It sends a
`RangeRequest` record instead of changing the selection, and the
[listbox demo](../../examples/components/listbox.wodget) applies it only when its
revision is current. A request issued before the list changed cannot alter the
new list:

```wodget demo=listbox
action extend(request: RangeRequest<text>) {
  if (request.revision == revision) {
    set selected = selection_range::<text>(enabled_keys::<text>(rows), request.anchor, request.key);
    set anchor = request.anchor;
  }
}
```

**Grow a keyed list from events.** The
[comment demo](../../examples/components/comment-composer.wodget) appends each
submitted comment as a record with a stable `id`, then clears the draft by
bumping the composer's `reset` generation:

```wodget demo=comment-composer
action submit(value: text) {
  set posted = append(posted, Posted {
    id: length(posted),
    body: value
  });
  set draft = "";
  set reset = reset + 1;
}
```

The [component library](../../examples/components) has a demo for every
component in `libraries/ui`, each with the code that drives it.

## Where to go next

| Goal | Read or run |
|---|---|
| Learn grants and flow contracts | [Notebook and noticeboard tutorial](tutorial.md) |
| Find syntax and lifecycle details | [Language model](language.md) |
| Connect your own capability implementation | [Portable notes provider](../../examples/provider-neutral/README.md) |
| Build forms and record workflows | [CRM source](../../examples/crm/app.wodget) |
| Explore streaming and visual interaction | [Chat](../../examples/chat.wodget), [map/chart](../../examples/map.wodget) |
| Try every reusable component | [Component demos](../../examples/components) |
| Format, test or inspect generated artifacts | [Build workflow](building.md) |
| Review authority and host assumptions | [Security model](security.md) |

## Reusing data and document interactions

For a larger text export, declare a named text type and write
`join::<ExportText>(lines, "\n")`. Use `item_at`, `drop`, `map_indexed`, and
`zip_with` for ordinary collection composition. These are general data operations,
not document-review keywords. The document-reader extension supplies
owned ranges and decorations; your actor decides whether a decoration is a search
result, comment, or suggested edit and owns any saving/copying capability.

Stored annotations can be checked with
`document_range_valid(document, revision, range)` before passing decorations to
the reader. Selection quotes come from document content, not CSS or rendered
fallback text. Reusable CommentComposer supports an explicit numeric `reset`
generation for discarding invalid drafts.

### Anchoring related controls

A popover can follow an author reference (`anchor={button_ref}`) or a semantic
reader target (`anchor={range_anchor(reader_ref, selected_range)}` or
`anchor={key_anchor(reader_ref, selected_key)}`). Keep its open flag and ordinary
range/key in actor state; forward the resulting view-only `anchor` through a
component prop. Handle `on:anchorlost` to reconcile semantic retirement. Offscreen
clipping is silent and resumes automatically. F6/Shift+F6 provides host-local
keyboard navigation. See `examples/document-interaction.wodget`; no DOM identity or rectangle is exposed to source code.

Editor selection anchors use the retained committed model selection and same-actor
editor reference. F6 enters controls without discarding that selection; Shift+F6
restores it after editor focus returns. Async input updates suspend positioning,
reset/replacement retires the opening, and IME transient DOM is not interpreted as
model data. This internal bridge is negotiated by UIX-07.editor.anchors (IR 50/51);
it exposes no rectangles, DOM nodes or native Selection to source code.